<#
  .DESCRIPTION
  Covers: rust/tools/wasm-size-budget.js (#1420), the 2% write margin and 0.5% minimum-headroom ratchet.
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
        [Parameter(Mandatory)][string]$BudgetPath
    )
    $psi = [System.Diagnostics.ProcessStartInfo]::new('node')
    foreach ($a in @($budgetScript, $Mode, $WasmPath)) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $psi.Environment['WASM_SIZE_BUDGET_FILE'] = $BudgetPath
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

Test-Case 'write stores measured sizes and sets brotliBytes to ceil(brotli * 1.02)' {
    $fx = New-DummyWasm
    $r = Invoke-Budget -Mode 'write' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 0 $r.Exit $r.All
    $b = Get-Content -LiteralPath $fx.Budget -Raw | ConvertFrom-Json
    Assert-Equal 4096 $b.measuredRawBytes
    Assert-True ($b.measuredBrotliBytes -gt 1000) "expected realistic brotli size, got $($b.measuredBrotliBytes)"
    $expectedBudget = [int][math]::Ceiling($b.measuredBrotliBytes * 1.02)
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

Test-Case 'check fails when growing leaves less than 0.5% headroom and passes at exactly 0.5%' {
    $fx = New-DummyWasm
    $null = Invoke-Budget -Mode 'write' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    $brotli = (Get-Content -LiteralPath $fx.Budget -Raw | ConvertFrom-Json).measuredBrotliBytes
    $measured = $brotli - 1
    $minHeadroom = [int][math]::Ceiling($measured * 0.005)
    Assert-True ($minHeadroom -ge 2) "need minHeadroom >= 2 to test boundary, got $minHeadroom"

    Write-BudgetJson -Path $fx.Budget -BrotliBytes ($brotli + $minHeadroom - 1) -MeasuredBrotliBytes $measured
    $fail = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 1 $fail.Exit $fail.All
    Assert-True ($fail.Err.Contains('node tools/wasm-size-budget.js write')) "expected write instruction: $($fail.Err)"

    Write-BudgetJson -Path $fx.Budget -BrotliBytes ($brotli + $minHeadroom) -MeasuredBrotliBytes $measured
    $pass = Invoke-Budget -Mode 'check' -WasmPath $fx.Wasm -BudgetPath $fx.Budget
    Assert-Equal 0 $pass.Exit $pass.All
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

Write-TestSummary
