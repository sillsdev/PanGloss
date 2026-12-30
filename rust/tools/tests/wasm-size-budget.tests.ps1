<#
  .DESCRIPTION
  Covers: rust/tools/wasm-size-budget.js (#1420), the 20% write margin, the 0.5% minimum-headroom ratchet and the snapshot-compiler guard (#1905).
#>
. "$PSScriptRoot\_test-harness.ps1"

$budgetScript = Join-Path $PSScriptRoot '..\wasm-size-budget.js'
$packageScript = Join-Path $PSScriptRoot '..\wasm-package.sh'

function New-DummyWasm {
    param([int]$Length = 4096)
    $dir = New-TestTempDir -Prefix 'wasm-budget'
    $wasmPath = Join-Path $dir 'dummy.wasm'
    $bytes = [byte[]]::new($Length)
    [System.Random]::new(42).NextBytes($bytes)
    [System.IO.File]::WriteAllBytes($wasmPath, $bytes)
    return [PSCustomObject]@{
        Dir    = $dir
        Wasm   = $wasmPath
        Budget = (Join-Path $dir 'budget.json')
    }
}

function Invoke-Budget {
    param(
        [Parameter(Mandatory)][string]$Mode,
        [Parameter(Mandatory)][string]$WasmPath,
        [Parameter(Mandatory)][string]$BudgetPath,
        [string]$GitHubActions = ''
    )
    $psi = [System.Diagnostics.ProcessStartInfo]::new('node')
    foreach ($a in @($budgetScript, $Mode, $WasmPath)) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $psi.Environment['WASM_SIZE_BUDGET_FILE'] = $BudgetPath
    if ($GitHubActions) {
        $psi.Environment['GITHUB_ACTIONS'] = $GitHubActions
    } else {
        $null = $psi.Environment.Remove('GITHUB_ACTIONS')
    }
    $proc = [System.Diagnostics.Process]::Start($psi)
    $errTask = $proc.StandardError.ReadToEndAsync()
    $stdout = $proc.StandardOutput.ReadToEnd()
    $stderr = $errTask.GetAwaiter().GetResult()
    $proc.WaitForExit()
    return [PSCustomObject]@{
        Exit = $proc.ExitCode
        Out  = $stdout
        Err  = $stderr
        All  = $stdout + $stderr
    }
}

function Write-BudgetJson {
    param([string]$Path, [int]$BrotliBytes, [int]$MeasuredBrotliBytes, [int]$MeasuredRawBytes = 4096)
    $json = @{
        brotliBytes         = $BrotliBytes
        measuredBrotliBytes = $MeasuredBrotliBytes
        measuredRawBytes    = $MeasuredRawBytes
    } | ConvertTo-Json
    [System.IO.File]::WriteAllText($Path, "$json`n")
}

Test-Case 'guard passes a named build without the compiler and fails one with it or without names' {
    $fx = New-DummyWasm
    $loader = '_RNvNtC_10pg_grammar4load4load'
    $compiler = '_RNvNtNtC_10pg_grammar7compile8pipeline15compile_project'
    $movedLexicon = '_RNvNtNtC_10pg_grammar7compile7lexicon7compile'
    $movedEntry = '_RNvNtNtC_10pg_grammar7compile5entry15compile_project'
    $movedSnapshot = '_RNvNtC_7pg_load4load16compile_snapshot'
    $cases = @(
        @{ Text = $loader; Exit = 0; Says = 'does not link the snapshot compiler' },
        @{ Text = "$loader $compiler"; Exit = 1; Says = 'links the snapshot compiler' },
        @{ Text = "$loader $movedLexicon"; Exit = 1; Says = 'pg_grammar::compile::lexicon' },
        @{ Text = "$loader $movedEntry"; Exit = 1; Says = 'pg_grammar::compile::entry::compile_project' },
        @{ Text = "$loader $movedSnapshot"; Exit = 1; Says = 'pg_load::load::compile_snapshot' },
        @{ Text = 'stripped'; Exit = 1; Says = 'has no function names' }
    )
    foreach ($case in $cases) {
        [System.IO.File]::WriteAllText($fx.Wasm, $case.Text)
        $r = Invoke-Budget -Mode 'guard' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
        Assert-Equal $case.Exit $r.Exit $r.All
        Assert-True ($r.All.Contains($case.Says)) "expected '$($case.Says)': $($r.All)"
    }
}

Test-Case 'write stores measured sizes and sets brotliBytes to ceil(brotli * 1.20)' {
    $fx = New-DummyWasm
    $r = Invoke-Budget -Mode 'write' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 0 $r.Exit $r.All
    $b = Get-Content -LiteralPath $fx.Budget -Raw | ConvertFrom-Json
    Assert-Equal 4096 $b.measuredRawBytes
    Assert-True ($b.measuredBrotliBytes -gt 1000) "expected realistic brotli size, got $($b.measuredBrotliBytes)"
    $expectedBudget = [int][math]::Ceiling($b.measuredBrotliBytes * 1.20)
    Assert-Equal $expectedBudget $b.brotliBytes
}

Test-Case 'check passes with headroom and logs remaining headroom bytes' {
    $fx = New-DummyWasm
    $null = Invoke-Budget -Mode 'write' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    $written = Get-Content -LiteralPath $fx.Budget -Raw | ConvertFrom-Json
    $r = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 0 $r.Exit $r.All
    $headroom = $written.brotliBytes - $written.measuredBrotliBytes
    Assert-True ($r.Out.Contains("($headroom bytes headroom)")) "expected headroom in ok line: $($r.Out)"
}

Test-Case 'check fails when brotli exceeds brotliBytes' {
    $fx = New-DummyWasm
    $null = Invoke-Budget -Mode 'write' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    $brotli = (Get-Content -LiteralPath $fx.Budget -Raw | ConvertFrom-Json).measuredBrotliBytes
    Write-BudgetJson -Path $fx.Budget -BrotliBytes ($brotli - 1) -MeasuredBrotliBytes ($brotli - 10)
    $r = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 1 $r.Exit $r.All
    Assert-True ($r.Err.Contains('exceeds the budget')) "expected exceeds-budget failure: $($r.Err)"
    Assert-True ($r.Err.Contains('node tools/wasm-size-budget.js write')) "expected write hint: $($r.Err)"
}

Test-Case 'check warns without failing when growing leaves less than 0.5% headroom and omits the 0.5% warning at exactly 0.5%' {
    $fx = New-DummyWasm
    $null = Invoke-Budget -Mode 'write' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    $brotli = (Get-Content -LiteralPath $fx.Budget -Raw | ConvertFrom-Json).measuredBrotliBytes
    $measured = $brotli - 1
    $minHeadroom = [int][math]::Ceiling($measured * 0.005)
    Assert-True ($minHeadroom -ge 2) "need minHeadroom >= 2 to test boundary, got $minHeadroom"

    Write-BudgetJson -Path $fx.Budget -BrotliBytes ($brotli + $minHeadroom - 1) -MeasuredBrotliBytes $measured
    $warnLocal = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 0 $warnLocal.Exit $warnLocal.All
    Assert-True ($warnLocal.Err.Contains('WARNING:') -and $warnLocal.Err.Contains("recommended minimum $minHeadroom bytes") -and $warnLocal.Err.Contains('node tools/wasm-size-budget.js write')) "expected local warning and write instruction: $($warnLocal.All)"
    $warnCi = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget -GitHubActions 'true'
    Assert-Equal 0 $warnCi.Exit $warnCi.All
    Assert-True ($warnCi.Out.Contains('::warning::') -and $warnCi.Out.Contains("recommended minimum $minHeadroom bytes")) "expected CI warning: $($warnCi.All)"

    Write-BudgetJson -Path $fx.Budget -BrotliBytes ($brotli + $minHeadroom) -MeasuredBrotliBytes $measured
    $pass = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 0 $pass.Exit $pass.All
    Assert-False ($pass.All.Contains('recommended minimum')) "unexpected 0.5% warning at exact boundary: $($pass.All)"
    Assert-True ($pass.Out.Contains("($minHeadroom bytes headroom)")) "expected exact headroom in ok line: $($pass.Out)"
}

Test-Case 'check passes when non-growing even if remaining headroom is under 0.5%' {
    $fx = New-DummyWasm
    $null = Invoke-Budget -Mode 'write' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    $brotli = (Get-Content -LiteralPath $fx.Budget -Raw | ConvertFrom-Json).measuredBrotliBytes

    Write-BudgetJson -Path $fx.Budget -BrotliBytes ($brotli + 1) -MeasuredBrotliBytes $brotli
    $eq = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 0 $eq.Exit $eq.All
    Assert-True ($eq.Out.Contains('(1 bytes headroom)')) "expected 1 bytes headroom: $($eq.Out)"

    Write-BudgetJson -Path $fx.Budget -BrotliBytes $brotli -MeasuredBrotliBytes ($brotli + 5)
    $shrank = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 0 $shrank.Exit $shrank.All
    Assert-True ($shrank.Out.Contains('(0 bytes headroom)')) "expected 0 bytes headroom: $($shrank.Out)"
}

Test-Case 'check warns without failing when headroom < 25 KiB or growth > 10 KiB' {
    $fx = New-DummyWasm -Length 24576
    $null = Invoke-Budget -Mode 'write' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    $brotli = (Get-Content -LiteralPath $fx.Budget -Raw | ConvertFrom-Json).measuredBrotliBytes

    # Healthy headroom and no excess growth -> no warning.
    Write-BudgetJson -Path $fx.Budget -BrotliBytes ($brotli + 25600) -MeasuredBrotliBytes $brotli
    $clean = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 0 $clean.Exit $clean.All
    Assert-False ($clean.All.Contains('WARNING:') -or $clean.All.Contains('::warning::')) "unexpected warning: $($clean.All)"

    # Low headroom (< 25600 bytes) warns locally and uses ::warning:: in GitHub Actions, exiting 0.
    Write-BudgetJson -Path $fx.Budget -BrotliBytes ($brotli + 25599) -MeasuredBrotliBytes $brotli
    $lowLocal = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 0 $lowLocal.Exit $lowLocal.All
    Assert-True ($lowLocal.Err.Contains('WARNING:') -and $lowLocal.Err.Contains('25600')) "expected local headroom warning: $($lowLocal.All)"
    $lowCi = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget -GitHubActions 'true'
    Assert-Equal 0 $lowCi.Exit $lowCi.All
    Assert-True ($lowCi.Out.Contains('::warning::') -and $lowCi.Out.Contains('25600')) "expected CI headroom warning: $($lowCi.All)"

    # Growth > 10240 bytes above baseline warns even when headroom >= 25600 bytes, exiting 0.
    Write-BudgetJson -Path $fx.Budget -BrotliBytes ($brotli + 30000) -MeasuredBrotliBytes ($brotli - 10241)
    $growLocal = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 0 $growLocal.Exit $growLocal.All
    Assert-True ($growLocal.Err.Contains('WARNING:') -and $growLocal.Err.Contains('10240')) "expected local growth warning: $($growLocal.All)"
    $growCi = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget -GitHubActions 'true'
    Assert-Equal 0 $growCi.Exit $growCi.All
    Assert-True ($growCi.Out.Contains('::warning::') -and $growCi.Out.Contains('10240')) "expected CI growth warning: $($growCi.All)"
}

function Invoke-PackageScriptWithStubs {
    param(
        [Parameter(Mandatory)][string]$HomeDir,
        [Parameter(Mandatory)][string]$StubBinDir,
        [Parameter(Mandatory)][string]$RawWasm,
        [Parameter(Mandatory)][string]$OutDir
    )
    $psi = [System.Diagnostics.ProcessStartInfo]::new('bash')
    foreach ($a in @($packageScript, $OutDir)) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $psi.Environment['HOME'] = $HomeDir
    $psi.Environment['PATH'] = "$StubBinDir`:/usr/bin:/bin"
    $psi.Environment['PANGLOSS_WASM_RAW'] = $RawWasm
    $proc = [System.Diagnostics.Process]::Start($psi)
    $errTask = $proc.StandardError.ReadToEndAsync()
    $stdout = $proc.StandardOutput.ReadToEnd()
    $stderr = $errTask.GetAwaiter().GetResult()
    $proc.WaitForExit()
    return [PSCustomObject]@{
        Exit = $proc.ExitCode
        Out  = $stdout
        Err  = $stderr
        All  = $stdout + $stderr
    }
}

Test-Case 'wasm-package.sh falls back to ~/.local/binaryen wasm-opt when absent from PATH and fails loudly otherwise (#1421)' {
    if ($IsWindows) { return }
    $dir = New-TestTempDir -Prefix 'wasm-pkg-opt'
    try {
        $stubBin = Join-Path $dir 'bin'
        $fakeHome = Join-Path $dir 'home'
        $outDir = Join-Path $dir 'out'
        $rawWasm = Join-Path $dir 'raw.wasm'
        $null = New-Item -ItemType Directory -Force -Path $stubBin, $fakeHome
        [System.IO.File]::WriteAllText($rawWasm, 'dummy-wasm')

        $bindgenStub = Join-Path $stubBin 'wasm-bindgen'
        [System.IO.File]::WriteAllText($bindgenStub, @"
#!/usr/bin/env bash
set -euo pipefail
out=""
while [[ `$# -gt 0 ]]; do
  if [[ "`$1" == "--out-dir" ]]; then out="`$2"; shift 2; else shift; fi
done
mkdir -p "`$out"
cp "$rawWasm" "`$out/pg_wasm_bg.wasm"
"@)
        & chmod +x $bindgenStub

        $missing = Invoke-PackageScriptWithStubs -HomeDir $fakeHome -StubBinDir $stubBin -RawWasm $rawWasm -OutDir $outDir
        Assert-True ($missing.Exit -ne 0) 'missing wasm-opt must fail'
        Assert-True ($missing.Err.Contains('npm install --prefix ~/.local/binaryen binaryen@132.0.0')) "expected install hint: $($missing.Err)"

        $binaryenBin = Join-Path (Join-Path (Join-Path (Join-Path $fakeHome '.local') 'binaryen') 'node_modules') 'binaryen/bin'
        $null = New-Item -ItemType Directory -Force -Path $binaryenBin
        $optStub = Join-Path $binaryenBin 'wasm-opt'
        $marker = Join-Path $dir 'used-fallback-opt'

        [System.IO.File]::WriteAllText($optStub, @"
#!/usr/bin/env bash
if [[ "`${1:-}" == "--version" ]]; then echo "wasm-opt version 131 (version_131)"; exit 0; fi
exit 1
"@)
        & chmod +x $optStub
        $wrongVer = Invoke-PackageScriptWithStubs -HomeDir $fakeHome -StubBinDir $stubBin -RawWasm $rawWasm -OutDir $outDir
        Assert-True ($wrongVer.Exit -ne 0) 'wrong wasm-opt version must fail'
        Assert-True ($wrongVer.Err.Contains('binaryen 132 required')) "expected version error: $($wrongVer.Err)"

        [System.IO.File]::WriteAllText($optStub, @"
#!/usr/bin/env bash
set -euo pipefail
if [[ "`${1:-}" == "--version" ]]; then echo "wasm-opt version 132 (version_132)"; exit 0; fi
out=""
while [[ `$# -gt 0 ]]; do
  if [[ "`$1" == "-o" ]]; then out="`$2"; shift 2; else shift; fi
done
touch "$marker"
printf 'opt-wasm' > "`$out"
"@)
        & chmod +x $optStub
        $ok = Invoke-PackageScriptWithStubs -HomeDir $fakeHome -StubBinDir $stubBin -RawWasm $rawWasm -OutDir $outDir
        Assert-Equal 0 $ok.Exit "fallback wasm-opt should succeed: $($ok.All)"
        Assert-True (Test-Path -LiteralPath $marker) 'fallback wasm-opt must have been invoked'
        Assert-True (Test-Path -LiteralPath (Join-Path $outDir 'web/pg_wasm_bg.wasm')) 'web wasm must exist'
        Assert-True (Test-Path -LiteralPath (Join-Path $outDir 'node/pg_wasm_bg.wasm')) 'node wasm must exist'
    } finally {
        Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'check-wasm-api.js accepts an explicit package dir and fails on a changed signature (#1353)' {
    $temp = New-TestTempDir -Prefix 'pg-wasm-api-check'
    try {
        $checkScript = Join-Path $PSScriptRoot '..\check-wasm-api.js'
        Assert-True (Test-Path -LiteralPath $checkScript) 'check-wasm-api.js exists'
        $pgMethods = @(
            'call(request_json: string, on_partial?: Function | null): string;',
            'callWithCancel(request_json: string, cancel_view?: Int32Array | null, on_partial?: Function | null): string;',
            'ready(): string;',
            'withDocumentStatsLimits(max_bytes: number, max_docs: number): PanGlossGrammar;',
            'withSources(sources_json: string): PanGlossGrammar;'
        )
        $sessionMethods = @(
            'call(request_json: string, on_partial?: Function | null): string;',
            'callWithCancel(request_json: string, cancel_view?: Int32Array | null, on_partial?: Function | null): string;',
            'ready(): string;'
        )
        $builderMethods = @(
            'addDictionary(language: string, aff: string, dic: string, pgdict_json: string, word_list?: string | null): PanGlossSessionBuilder;',
            'addGrammarXml(xml: string, language_override?: string | null): PanGlossSessionBuilder;',
            'addPack(bytes: Uint8Array, language_override?: string | null): PanGlossSessionBuilder;',
            'build(): PanGlossSession;',
            'withDocumentStatsLimits(max_bytes: number, max_docs: number): PanGlossSessionBuilder;',
            'withSources(sources_json: string): PanGlossSessionBuilder;',
            'withTextPolicy(text_policy_toml: string): PanGlossSessionBuilder;',
            'withWordMemCapMib(mib: number): PanGlossSessionBuilder;',
            'withoutWorkLimits(): PanGlossSessionBuilder;'
        )
        $dts = "export class PanGlossGrammar {`n" + ($pgMethods -join "`n") + "`n}`nexport class PanGlossSession {`n" + ($sessionMethods -join "`n") + "`n}`nexport class PanGlossSessionBuilder {`n" + ($builderMethods -join "`n") + "`n}`n"
        $pgJsNames = @('call', 'callWithCancel', 'ready', 'withDocumentStatsLimits', 'withSources')
        $js = "class PanGlossGrammar {`n" + (($pgJsNames | ForEach-Object { "    $_() {}" }) -join "`n") + "`n}`nclass PanGlossSession {`n" + ((@('call', 'callWithCancel', 'ready') | ForEach-Object { "    $_() {}" }) -join "`n") + "`n}`nclass PanGlossSessionBuilder {`n" + ((@('addDictionary', 'addGrammarXml', 'addPack', 'build', 'withDocumentStatsLimits', 'withSources', 'withTextPolicy', 'withWordMemCapMib', 'withoutWorkLimits') | ForEach-Object { "    $_() {}" }) -join "`n") + "`n}`n"
        $future = [DateTime]::UtcNow.AddMinutes(5)
        foreach ($pair in @(@('pg_wasm.d.ts', $dts), @('pg_wasm.js', $js), @('pg_wasm_bg.wasm', 'wasm'))) {
            $p = Join-Path $temp $pair[0]
            Set-Content -LiteralPath $p -Value $pair[1]
            [IO.File]::SetLastWriteTimeUtc($p, $future)
        }
        $okOut = & node $checkScript $temp 2>&1 | Out-String
        Assert-Equal 0 $LASTEXITCODE "valid generated API must pass: $okOut"

        $brokenDts = $dts -replace 'ready\(\): string;', 'ready(extra: number): string;'
        Set-Content -LiteralPath (Join-Path $temp 'pg_wasm.d.ts') -Value $brokenDts
        [IO.File]::SetLastWriteTimeUtc((Join-Path $temp 'pg_wasm.d.ts'), $future)
        $badOut = & node $checkScript $temp 2>&1 | Out-String
        Assert-True ($LASTEXITCODE -ne 0) 'changed signature must fail check-wasm-api.js'
        Assert-True ($badOut -match 'PanGlossGrammar\.ready') "failure must name the changed method: $badOut"
    } finally {
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Write-TestSummary
