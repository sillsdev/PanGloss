<#
  .DESCRIPTION
  Runs rust/tools/preland.ps1 itself, in a throwaway repository with stub pg.ps1, cargo, bash, node and conformance
  driver, and covers when focused-tests starts: after every other step, never once a step has failed or timed out
  (unless -KeepGoing), and a stopped run exits non-zero and records no pass receipt.
#>
. "$PSScriptRoot\_test-harness.ps1"

$work = New-TestTempDir
$real = (Resolve-Path "$PSScriptRoot\..").Path
$sep = [IO.Path]::PathSeparator
$pwshExe = (Get-Process -Id $PID).Path

# Each stub appends its step name to STUB_LOG and fails when STUB_FAIL names it (times out when STUB_TIMEOUT does).
$stubCommon = @'
function Step([string]$name) {
    Add-Content -LiteralPath $env:STUB_LOG -Value $name
    if ($env:STUB_TIMEOUT -eq $name) { '[pg] timed out after 5s waiting for a build slot'; exit 15 }
    if (($env:STUB_FAIL -split ',') -contains $name) { "stub failure: $name"; exit 1 }
}
'@

$stubPg = $stubCommon + @'

$line = $args -join ' '
$name = if ($line -match '-Mode check') { 'clippy' }
elseif ($line -match 'source_guards') { 'source-guards' }
elseif ($line -match 'stats_manifest_roundtrip') { 'stats-manifest' }
elseif ($line -match 'motif_contract') { 'motif-contract' }
elseif ($line -match '-DebugProfile') { 'wasm-api' }
elseif ($line -match 'wasm32') { 'wasm-size' }
elseif ($line -match '--profile ci') { 'pg-cli-gates' }
elseif ($line -match 'conformance_fixtures_gate') { 'conformance-fixtures-gate' }
elseif ($line -match 'wordmaker_parity') { 'wordmaker-parity' }
elseif ($line -match '-TestOptBuild') { 'conformance' }
else { 'focused-tests' }
# This stub runs inside preland's process, so the step before focused-tests can wait for preland's own tool-test job.
if ($name -eq 'conformance' -and $env:STUB_AWAIT_TOOLS) { $null = Get-Job | Wait-Job -Timeout 900 }
Step $name
if ($name -eq 'focused-tests' -and $env:STUB_FOCUSED_MARK) { Set-Content -LiteralPath $env:STUB_FOCUSED_MARK -Value x }
if ($line -match '-Mode build') {
    $target = $env:STUB_TARGET
    $exe = if ($IsWindows) { 'pangloss.exe' } else { 'pangloss' }
    foreach ($f in "pg-test-opt/$exe", 'wasm32-unknown-unknown/debug/pg_wasm.wasm', 'wasm32-unknown-unknown/release/pg_wasm.wasm') {
        $p = Join-Path $target $f
        $null = New-Item -ItemType Directory -Force -Path (Split-Path -Parent $p)
        Set-Content -LiteralPath $p -Value x
    }
    "[pg] cargo build -p x (target-dir: $target, runner: cargo)"
}
exit 0
'@

$stubs = @{
    'cargo.ps1'        = $stubCommon + @'

if ($args[0] -eq 'metadata') { Get-Content -Raw -LiteralPath $env:STUB_METADATA; exit 0 }
if ($args[0] -eq 'fmt') { Step 'fmt' }
exit 0
'@
    'bash.ps1'         = $stubCommon + @'

if ("$($args[0])" -match 'ci-doc-gate') { Step 'ci-doc-gate' } else { Step 'wasm-size-check' }
exit 0
'@
    'node.ps1'         = $stubCommon + "`nStep 'wasm-api-check'`nexit 0`n"
    'driver.ps1'       = @'
if (($env:STUB_FAIL -split ',') -contains 'conformance-driver') { $s = 'FAIL'; $p = 0; $f = 1 } else { $s = 'PASS'; $p = 1; $f = 0 }
"discovered 1 fixture(s) under x"
"[$s] stub-fixture (1ms)"
"totals: $p runs passed, $f failed, 0 skipped (of 1 runs attempted across 1 fixtures)"
exit $f
'@
    'rustup.ps1'       = "'wasm32-unknown-unknown'`nexit 0`n"
    'wasm-bindgen.ps1' = "exit 0`n"
    'wasm-opt.ps1'     = "exit 0`n"
}
$stubDir = Join-Path $work 'stubs'
$null = New-Item -ItemType Directory -Force -Path $stubDir
foreach ($k in $stubs.Keys) { Set-Content -LiteralPath (Join-Path $stubDir $k) -Value $stubs[$k] }
$stubDriver = Join-Path $stubDir 'driver.ps1'
if ($IsLinux) {
    # The real driver is an executable, which preland starts through env; a .ps1 cannot be started that way.
    $stubDriver = Join-Path $stubDir 'driver'
    [IO.File]::WriteAllText($stubDriver, "#!/bin/sh`nexec `"`$STUB_PWSH`" -NoProfile -File `"`$0.ps1`" `"`$@`"`n")
    & chmod +x $stubDriver
}

$toolStub = @'
if ($env:STUB_TOOL_WAIT) {
    # Released by focused-tests starting. The bound only ends a broken run, so it is far past any load.
    $waited = [Diagnostics.Stopwatch]::StartNew()
    while (-not (Test-Path -LiteralPath $env:STUB_TOOL_WAIT) -and $waited.Elapsed.TotalMinutes -lt 15) { Start-Sleep -Milliseconds 100 }
}
Add-Content -LiteralPath $env:STUB_LOG -Value 'tool-tests'
$failed = [int](($env:STUB_FAIL -split ',') -contains 'tool-tests')
"1 test(s), $failed failed, 0 skipped"
exit $failed
'@

function New-StubRepo([string]$Name, [string]$Crate) {
    $repo = Join-Path $work $Name
    $tools = Join-Path $repo 'rust/tools'
    $null = New-Item -ItemType Directory -Force -Path (Join-Path $tools 'tests'), (Join-Path $repo "rust/crates/$Crate/src")
    Copy-Item -Path (Join-Path $real '_*.ps1') -Destination $tools
    Copy-Item -LiteralPath (Join-Path $real 'preland.ps1') -Destination $tools
    # The real pg.ps1 wraps preland.ps1 (receipts, exit code); preland.ps1's child pg.ps1 is the stub.
    Copy-Item -LiteralPath (Join-Path $real 'pg.ps1') -Destination (Join-Path $tools 'outer-pg.ps1')
    Set-Content -LiteralPath (Join-Path $tools 'pg.ps1') -Value $stubPg
    Add-Content -LiteralPath (Join-Path $tools '_common.ps1') -Value @'
function Sync-ConformanceSuite { param($RepoRoot) [PSCustomObject]@{ Ok = $true; Mode = 'pinned'; Detail = '' } }
function Find-PinMatchedConformanceDriver { param($PinCommit, $Jobs) [PSCustomObject]@{ Ok = $true; ExePath = $env:STUB_DRIVER; Detail = '' } }
# Runs the stub pg.ps1 in this process (a function outranks the pwsh on PATH): a real pwsh per step took minutes.
function pwsh {
    if ("$($args[2])" -like '*pg.ps1' -and (Split-Path -Leaf $args[2]) -eq 'pg.ps1') { $rest = @($args | Select-Object -Skip 3); & $args[2] @rest }
    else { & $env:STUB_PWSH @args }
}
'@
    foreach ($f in 'ci-doc-gate.sh', 'wasm-size-budget.sh', 'check-wasm-api.js', 'known-conformance-divergences.txt') {
        Set-Content -LiteralPath (Join-Path $tools $f) -Value ''
    }
    Set-Content -LiteralPath (Join-Path $tools 'tests/stub.tests.ps1') -Value $toolStub
    $src = Join-Path $repo "rust/crates/$Crate/src/lib.rs"
    Set-Content -LiteralPath $src -Value '// base'
    & git -C $repo init -q 2>&1 | Out-Null
    & git -C $repo config user.email t@example.invalid
    & git -C $repo config user.name t
    & git -C $repo add -A 2>&1 | Out-Null
    & git -C $repo commit -q -m base 2>&1 | Out-Null
    & git -C $repo tag base
    Set-Content -LiteralPath $src -Value '// changed'
    & git -C $repo commit -q -am change 2>&1 | Out-Null
    $root = (& git -C $repo rev-parse --show-toplevel)
    $meta = @{ packages = @(@{ name = $Crate; manifest_path = "$root/rust/crates/$Crate/Cargo.toml"; targets = @(@{ kind = @('lib') }); dependencies = @() }) }
    ConvertTo-Json -InputObject $meta -Depth 6 | Set-Content -LiteralPath (Join-Path $work "$Name.metadata.json")
    return $repo
}

$repo = New-StubRepo 'repo' 'pg-x'
$cliRepo = New-StubRepo 'cli-repo' 'pg-cli'

function Invoke-StubPreland {
    param([string]$Repo = $script:repo, [string[]]$Switches = @('-All'), [hashtable]$Stub = @{}, [switch]$ThroughPg)
    $run = New-TestTempDir 'run'
    $log = Join-Path $run 'steps.log'
    Set-Content -LiteralPath $log -Value $null
    $set = @{
        PATH = "$stubDir$sep$env:PATH"; STUB_LOG = $log; STUB_TARGET = (Join-Path $run 'target'); STUB_DRIVER = $stubDriver
        STUB_METADATA = "$Repo.metadata.json"; STUB_FAIL = ''; STUB_TIMEOUT = ''; STUB_TOOL_WAIT = ''; STUB_AWAIT_TOOLS = ''; STUB_FOCUSED_MARK = ''
        STUB_PWSH = $pwshExe; PANGLOSS_ADMITTED = ''; PANGLOSS_SKIP_ADMIT = '1'; PANGLOSS_EXTRA_ARGS = ''; PANGLOSS_TIMINGS_LOG = 'off'
        PANGLOSS_PRELAND_RECEIPTS = (Join-Path $run 'receipts'); PANGLOSS_PRELAND_REPORTS = (Join-Path $run 'reports')
    }
    foreach ($k in $Stub.Keys) { $set[$k] = if ($Stub[$k] -like 'run:*') { Join-Path $run $Stub[$k].Substring(4) } else { $Stub[$k] } }
    $saved = @{}
    foreach ($k in $set.Keys) { $saved[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $set[$k]) }
    Push-Location $Repo
    try {
        [string[]]$entry = if ($ThroughPg) { @((Join-Path $Repo 'rust/tools/outer-pg.ps1'), '-Mode', 'preland') } else { @(Join-Path $Repo 'rust/tools/preland.ps1') }
        $out = & $pwshExe -NoProfile -File @entry -Base base @Switches 2>&1 | Out-String
        $code = $LASTEXITCODE
    } finally {
        Pop-Location
        foreach ($k in $saved.Keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k]) }
    }
    [PSCustomObject]@{ Code = $code; Output = $out; Steps = @(Get-Content -LiteralPath $log | Where-Object { $_ }); Receipts = (Join-Path $run 'receipts/receipts.json') }
}

function Assert-FocusedNotRun($Run, [string]$Cause) {
    Assert-False ($Run.Steps -contains 'focused-tests') "focused-tests must not start; steps: $($Run.Steps -join ' ')`n$($Run.Output)"
    Assert-True ($Run.Output -match "(?m)^\s+NOT RUN\s+focused-tests\s.*NOT RUN: $([regex]::Escape($Cause))\r?$") "the summary must say NOT RUN: $Cause`n$($Run.Output)"
}

$everyStep = @('fmt', 'clippy', 'ci-doc-gate', 'source-guards', 'stats-manifest', 'wasm-api', 'wasm-api-check', 'wasm-size',
    'wasm-size-check', 'pg-cli-gates', 'conformance-fixtures-gate', 'wordmaker-parity', 'conformance', 'tool-tests', 'focused-tests')

Test-Case 'the stop reason names every finished failure, then timeouts, and a NOT RUN row never passes' {
    . (Join-Path $real 'preland.ps1')
    function Row($Check, $Status, $Detail = '') { [PSCustomObject]@{ Check = $Check; Status = $Status; Detail = $Detail } }
    Assert-True ($null -eq (Get-PrelandStopReason -Results @((Row 'fmt' 'PASS'), (Row 'conformance' 'SKIPPED')))) 'nothing failed'
    Assert-Equal 'fmt, wasm-size failed' (Get-PrelandStopReason -Results @((Row 'fmt' 'FAIL'), (Row 'clippy' 'PASS'), (Row 'source-guards' 'TIMEOUT'), (Row 'wasm-size' 'FAIL')))
    Assert-Equal 'source-guards timed out' (Get-PrelandStopReason -Results @((Row 'fmt' 'PASS'), (Row 'source-guards' 'TIMEOUT')))
    Assert-Equal 'clippy failed' (Get-PrelandStopReason -Results @((Row 'clippy' 'FAIL'), (Row 'ci-doc-gate' 'FAIL' 'not attempted: clippy failed')))
    Assert-Equal 42 (Get-PrelandExitCode -Results @((Row 'focused-tests' 'NOT RUN')))
    Assert-Equal 43 (Get-PrelandExitCode -Results @((Row 'source-guards' 'TIMEOUT'), (Row 'focused-tests' 'NOT RUN')))
}

Test-Case 'a clean run executes every step, focused-tests after the other steps, and records a receipt' {
    $run = Invoke-StubPreland -ThroughPg
    Assert-Equal 0 $run.Code $run.Output
    Assert-Equal (($everyStep | Sort-Object) -join ' ') (($run.Steps | Sort-Object) -join ' ') $run.Output
    Assert-Equal 'focused-tests' @($run.Steps | Where-Object { $_ -ne 'tool-tests' })[-1] ($run.Steps -join ' ')
    Assert-True (Test-Path -LiteralPath $run.Receipts) 'a pass is recorded'
}

Test-Case 'every failing step is named, focused-tests does not start, and pg.ps1 exits 42 with no receipt' {
    $run = Invoke-StubPreland -ThroughPg -Stub @{ STUB_FAIL = 'fmt,ci-doc-gate,source-guards,stats-manifest,wasm-api,wasm-size,pg-cli-gates,conformance-fixtures-gate,wordmaker-parity,conformance-driver' }
    Assert-Equal 42 $run.Code $run.Output
    Assert-FocusedNotRun $run 'fmt, ci-doc-gate, source-guards, stats-manifest, wasm-api, wasm-size, pg-cli-gates, conformance-fixtures-gate, wordmaker-parity, conformance failed'
    Assert-False (Test-Path -LiteralPath $run.Receipts) 'no receipt for a stopped run'
    Assert-True ($run.Output -match 'preland: INCOMPLETE, not run: focused-tests') $run.Output
    Assert-True ($run.Output -match '\[pg\] preland exit 42: .*focused-tests \(not run\)') $run.Output
}

Test-Case 'failures of the wasm checks and the conformance build also stop focused-tests' {
    $run = Invoke-StubPreland -Stub @{ STUB_FAIL = 'wasm-api-check,wasm-size-check,conformance' }
    Assert-Equal 42 $run.Code $run.Output
    Assert-FocusedNotRun $run 'wasm-api, wasm-size, conformance failed'
}

Test-Case 'a clippy failure skips focused-tests and exits 42' {
    $run = Invoke-StubPreland -Stub @{ STUB_FAIL = 'clippy' }
    Assert-Equal 42 $run.Code $run.Output
    Assert-FocusedNotRun $run 'clippy failed'
}

Test-Case 'a motif-contract failure skips focused-tests' {
    $run = Invoke-StubPreland -Repo $cliRepo -Switches @() -Stub @{ STUB_FAIL = 'motif-contract' }
    Assert-Equal 42 $run.Code $run.Output
    Assert-FocusedNotRun $run 'motif-contract failed'
}

Test-Case 'a finished tool-test failure skips focused-tests' {
    $run = Invoke-StubPreland -Stub @{ STUB_FAIL = 'tool-tests'; STUB_AWAIT_TOOLS = '1' }
    Assert-Equal 42 $run.Code $run.Output
    Assert-FocusedNotRun $run 'tool-tests failed'
}

Test-Case 'tool tests still running are not waited for, and their failure still fails the run' {
    $mark = Join-Path (New-TestTempDir 'mark') 'focused.started'
    $run = Invoke-StubPreland -Stub @{ STUB_FAIL = 'tool-tests'; STUB_TOOL_WAIT = $mark; STUB_FOCUSED_MARK = $mark }
    Assert-Equal 42 $run.Code $run.Output
    Assert-True ([array]::IndexOf($run.Steps, 'focused-tests') -lt [array]::IndexOf($run.Steps, 'tool-tests')) "focused-tests must start before the slow tool test ends: $($run.Steps -join ' ')"
}

Test-Case 'a timed-out step skips focused-tests and the run exits 43' {
    $run = Invoke-StubPreland -Stub @{ STUB_TIMEOUT = 'source-guards' }
    Assert-Equal 43 $run.Code $run.Output
    Assert-FocusedNotRun $run 'source-guards timed out'
}

Test-Case 'pg.ps1 passes -KeepGoing on: every step runs after failures, exit 42, no receipt' {
    $run = Invoke-StubPreland -ThroughPg -Switches @('-All', '-KeepGoing') -Stub @{ STUB_FAIL = 'fmt,clippy,tool-tests' }
    Assert-Equal 42 $run.Code $run.Output
    Assert-Equal (($everyStep | Sort-Object) -join ' ') (($run.Steps | Sort-Object) -join ' ') $run.Output
    Assert-False ($run.Output -cmatch 'NOT RUN') $run.Output
    Assert-False (Test-Path -LiteralPath $run.Receipts) 'no receipt for a failed run'
}

Write-TestSummary
