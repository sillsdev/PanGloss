<#
  .DESCRIPTION
  Covers: Test-FreshBuildTree (rust/tools/_common.ps1) with an injected runner, the pg-fresh-probe.sh
  wrapper itself, and that pg.ps1 skips admission and the build slot only on a fresh verdict.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$pgScript = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\pg.ps1')
$wrapper = Join-Path $PSScriptRoot '..\pg-fresh-probe.sh'

function Invoke-Probe {
    param([int[]]$Codes, [bool]$WriteMark = $false, [string]$Off = '')
    $env:PANGLOSS_FRESH_PROBE = $Off
    $calls = [System.Collections.Generic.List[object]]::new()
    $runner = {
        param($CargoArgs, $ProbeEnv)
        $i = $calls.Count
        $calls.Add($CargoArgs)
        if ($WriteMark) { Add-Content -LiteralPath $ProbeEnv.PG_PROBE_MARK -Value 'rustc --emit=link' }
        $Codes[[Math]::Min($i, $Codes.Count - 1)]
    }.GetNewClosure()
    $out = & { Test-FreshBuildTree -Commands @(, @('clippy'); , @('nextest', 'run', '--no-run')) -Runner $runner } 6>&1
    $env:PANGLOSS_FRESH_PROBE = $null
    [PSCustomObject]@{ Fresh = [bool](@($out | Where-Object { $_ -is [bool] })[-1]); Calls = $calls; Text = (($out | Where-Object { $_ -isnot [bool] }) | ForEach-Object { "$_" }) -join "`n" }
}

Test-Case 'a fresh tree (all exit 0, no marker) is reported fresh after probing every command' {
    $r = Invoke-Probe -Codes @(0)
    Assert-True $r.Fresh
    Assert-Equal 2 $r.Calls.Count
    Assert-True ($r.Text -match 'fresh: nothing to compile -- skipping admit and the build slot')
}

Test-Case 'a marker with content falls back to normal admission' {
    $r = Invoke-Probe -Codes @(0) -WriteMark $true
    Assert-False $r.Fresh
    Assert-True ($r.Text -match 'fresh probe: compile needed -- normal admission')
}

Test-Case 'a nonzero exit with no marker falls back and stops probing' {
    $r = Invoke-Probe -Codes @(101)
    Assert-False $r.Fresh
    Assert-Equal 1 $r.Calls.Count
    Assert-True ($r.Text -match 'compile needed')
}

Test-Case 'on Windows the probe reports stale without running anything' -WindowsOnly 'the probe is off on Windows, so pg.ps1 keeps its old flow' {
    Assert-False ((Test-FreshBuildTree -Commands @(, @('clippy')) 6>&1 | Where-Object { $_ -is [bool] })[-1])
}

Test-Case 'PANGLOSS_FRESH_PROBE=off runs nothing and says so' {
    $r = Invoke-Probe -Codes @(0) -Off 'off'
    Assert-False $r.Fresh
    Assert-Equal 0 $r.Calls.Count
    Assert-True ($r.Text -match 'fresh probe: off')
}

Test-Case 'the probe wrapper passes -vV through and refuses --emit with exit 97, recording the mark' -LinuxOnly 'the probe is a /bin/sh script' {
    $mark = Join-Path ([IO.Path]::GetTempPath()) "pg-probe-test-$([guid]::NewGuid().ToString('N')).mark"
    $env:PG_PROBE_MARK = $mark
    try {
        $v = & sh $wrapper rustc -vV 2>&1
        Assert-Equal 0 $LASTEXITCODE
        Assert-True (($v -join "`n") -match 'rustc ')
        Assert-False (Test-Path -LiteralPath $mark) 'an info query must not record a compile'
        $null = & sh $wrapper rustc --emit=link --crate-name x 2>&1
        Assert-Equal 97 $LASTEXITCODE
        Assert-True ((Get-Content -Raw -LiteralPath $mark) -match '--emit=link')
        Remove-Item -LiteralPath $mark -Force
        $null = & sh $wrapper rustc '@args.txt' 2>&1
        Assert-Equal 97 $LASTEXITCODE 'an @argfile hides --emit, so it counts as a compile'
        Assert-True (Test-Path -LiteralPath $mark)
    } finally {
        $env:PG_PROBE_MARK = $null
        Remove-Item -LiteralPath $mark -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'pg.ps1 skips admission, the build slot and the compile-only step only when the tree is fresh' {
    Assert-True ($pgScript -match '(?s)if \(-not \$freshTree -and \(\$Mode -in @\(''check'', ''quick''.{0,500}Invoke-PgUnderStileRun') 'admission is gated on a non-fresh tree'
    Assert-True ($pgScript -match '(?s)if \(\$freshTree\) \{ \$slotPool = ''run''') 'a fresh tree takes only the run pool'
    Assert-True ($pgScript -match "(?s)-and \(-not \`$freshTree -or \`$CompileOnly\)\) \{\s*# Tests run") 'compile-only is skipped when fresh, unless -CompileOnly asks for it (the build-seed producer)'
}

Test-Case 'end to end: a tiny crate probes fresh after a build, stale after a touch, and builds normally afterwards' -LinuxOnly 'the probe is a /bin/sh script' {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { Write-Host '        (skipped: cargo not on PATH)'; return }
    $d = Join-Path ([IO.Path]::GetTempPath()) "pg-probe-e2e-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Force (Join-Path $d 'src') | Out-Null
    [IO.File]::WriteAllText((Join-Path $d 'Cargo.toml'), "[package]`nname = `"probe_e2e`"`nversion = `"0.0.0`"`nedition = `"2021`"`n")
    [IO.File]::WriteAllText((Join-Path $d 'src/lib.rs'), "pub fn a() -> u8 { 1 }`n")
    $oldTarget = $env:CARGO_TARGET_DIR; $oldWrap = $env:RUSTC_WRAPPER; $oldProbe = $env:PANGLOSS_FRESH_PROBE
    $env:CARGO_TARGET_DIR = Join-Path $d 'target'; $env:RUSTC_WRAPPER = $null; $env:PANGLOSS_FRESH_PROBE = $null
    $global:PgStableNs = $null
    try {
        Push-Location $d
        & cargo build -q 2>&1 | Out-Null
        Assert-Equal 0 $LASTEXITCODE 'baseline build'
        $cmds = @(, @('build', '-q'))
        Assert-True ((Test-FreshBuildTree -Commands $cmds -WorkingDirectory $d 6>&1 | Where-Object { $_ -is [bool] })[-1]) 'fresh after a build'
        [IO.File]::WriteAllText((Join-Path $d 'src/lib.rs'), "pub fn a() -> u8 { 2 }`n")
        Assert-False ((Test-FreshBuildTree -Commands $cmds -WorkingDirectory $d 6>&1 | Where-Object { $_ -is [bool] })[-1]) 'stale after a touch'
        & cargo build -q 2>&1 | Out-Null
        Assert-Equal 0 $LASTEXITCODE 'a normal build works after a refused probe'
        Assert-True ((Test-FreshBuildTree -Commands $cmds -WorkingDirectory $d 6>&1 | Where-Object { $_ -is [bool] })[-1]) 'fresh again'
    } finally {
        Pop-Location
        $env:CARGO_TARGET_DIR = $oldTarget; $env:RUSTC_WRAPPER = $oldWrap; $env:PANGLOSS_FRESH_PROBE = $oldProbe
        Remove-Item -Recurse -Force $d -ErrorAction SilentlyContinue
    }
}

Write-TestSummary
