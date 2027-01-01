<#
  .DESCRIPTION
  Covers: Invoke-PgUnderStileRun and ConvertTo-PgArgumentList (rust/tools/_common.ps1) with a fake runner, so no real
  stile is involved: a heavy pg.ps1 run re-runs itself as `stile run --class <class> -- pwsh ...`, returns stile's exit
  code, skips visibly when asked or already inside, and never calls `stile admit` or any job-count flag.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

function New-FakeStile {
    param([int]$Code = 0)
    $state = @{ Calls = [System.Collections.Generic.List[object]]::new(); Marker = [System.Collections.Generic.List[string]]::new() }
    $state.Runner = { param($StileArgs) $state.Calls.Add($StileArgs); $state.Marker.Add("$env:PANGLOSS_ADMITTED"); $Code }.GetNewClosure()
    $state
}

Test-Case 'the bound parameters become the same command line, switches by name and remaining arguments last' {
    $bound = @{ Mode = 'test'; Package = @('pg-cli', 'pg-parse'); Heavy = [switch]::new($true); NoSccache = [switch]::new($false); Jobs = 4; ExtraArgs = @('--', 'foo') }
    Assert-Equal '-Heavy -Jobs 4 -Mode test -Package pg-cli,pg-parse -- foo' ((ConvertTo-PgArgumentList -Bound $bound) -join ' ')
}

Test-Case 'a heavy run is wrapped in stile run with the class and returns stile exit code' {
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null; $env:PANGLOSS_PREFLIGHT_DONE = $null
    $old = $env:PANGLOSS_STILE_MEMORY_MAX
    try {
        $env:PANGLOSS_STILE_MEMORY_MAX = $null
        $f = New-FakeStile 7
        $code = & { Invoke-PgUnderStileRun -Bound @{ Mode = 'build' } -Mode build -Class urgent -ScriptPath '/x/pg.ps1' -Runner $f.Runner } 6>&1 | Where-Object { $_ -is [int] }
        Assert-Equal 7 $code
        Assert-Equal 1 $f.Calls.Count
        Assert-Equal 'run --class urgent --name pg-build --memory-max 16G -- pwsh -NoProfile -File /x/pg.ps1 -Mode build' ($f.Calls[0] -join ' ')
        Assert-Equal '1' $f.Marker[0] 'the re-run carries PANGLOSS_ADMITTED=1'
        Assert-True (-not $env:PANGLOSS_ADMITTED) 'the marker does not outlive the call'
        Assert-True (-not $env:PANGLOSS_PREFLIGHT_DONE) 'preflight marker is not set unless requested'
    } finally { $env:PANGLOSS_STILE_MEMORY_MAX = $old }
}

Test-Case 'PANGLOSS_STILE_MEMORY_MAX overrides, defaults on blank, and disables on off/none' {
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null; $env:PANGLOSS_PREFLIGHT_DONE = $null
    $old = $env:PANGLOSS_STILE_MEMORY_MAX
    try {
        $f = New-FakeStile 0
        $cases = @(
            @{ Val = '12G'; Expected = '--memory-max 12G '; Log = '--memory-max 12G' }
            @{ Val = ''; Expected = '--memory-max 16G '; Log = '--memory-max 16G' }
            @{ Val = '   '; Expected = '--memory-max 16G '; Log = '--memory-max 16G' }
            @{ Val = 'off'; Expected = '--memory-max none '; Log = '--memory-max off' }
            @{ Val = 'OFF'; Expected = '--memory-max none '; Log = '--memory-max off' }
            @{ Val = 'none'; Expected = '--memory-max none '; Log = '--memory-max off' }
        )
        $newStile = { "  --memory-max SIZE     with --class: cap the command's memory. 'none' or 'off': no cap (default: 8G for background)" }
        for ($i = 0; $i -lt $cases.Count; $i++) {
            $env:PANGLOSS_STILE_MEMORY_MAX = $cases[$i].Val
            $out = (Invoke-PgUnderStileRun -Bound @{ Mode = 'test' } -Mode test -ScriptPath '/x/pg.ps1' -Runner $f.Runner -Help $newStile 6>&1 | ForEach-Object { "$_" }) -join "`n"
            Assert-Equal "run --class normal --name pg-test $($cases[$i].Expected)-- pwsh -NoProfile -File /x/pg.ps1 -Mode test" ($f.Calls[$i] -join ' ') "val=[$($cases[$i].Val)]"
            Assert-True ($out.Contains($cases[$i].Log)) "log must contain $($cases[$i].Log) for val=[$($cases[$i].Val)]"
        }
    } finally { $env:PANGLOSS_STILE_MEMORY_MAX = $old }
}

Test-Case 'an older stile without --memory-max none gets no --memory-max flag when the cap is off' {
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null; $env:PANGLOSS_PREFLIGHT_DONE = $null
    $old = $env:PANGLOSS_STILE_MEMORY_MAX
    try {
        $f = New-FakeStile 0
        $oldStile = { "  --memory-max SIZE     with --class: cap the command's memory (K, M or G suffix, e.g. 8G)" }
        foreach ($val in 'off', 'none') {
            $env:PANGLOSS_STILE_MEMORY_MAX = $val
            Invoke-PgUnderStileRun -Bound @{ Mode = 'test' } -Mode test -ScriptPath '/x/pg.ps1' -Runner $f.Runner -Help $oldStile 6>&1 | Out-Null
        }
        foreach ($call in $f.Calls) {
            Assert-Equal 'run --class normal --name pg-test -- pwsh -NoProfile -File /x/pg.ps1 -Mode test' ($call -join ' ')
        }
        Assert-True (-not (Get-PgStileMemoryNone -Help { 'usage: stile run --memory-max SIZE' })) 'old help: unsupported'
        Assert-True (-not (Get-PgStileMemoryNone -Help { "  --memory-max SIZE  cap memory`n  --other  'none' to disable" })) 'unrelated flag mentioning none: unsupported'
        Assert-True (Get-PgStileMemoryNone -Help { "--memory-max SIZE cap ... 'none' or 'off': no cap" }) 'new help: supported'
        Assert-True (-not (Get-PgStileMemoryNone -Help { '' })) 'no help text: unsupported'
    } finally { $env:PANGLOSS_STILE_MEMORY_MAX = $old }
}

Test-Case 'PreflightDone passes PANGLOSS_PREFLIGHT_DONE=1 to the re-run and omitting it clears inherited state' {
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null; $env:PANGLOSS_PREFLIGHT_DONE = $null
    $seen = [System.Collections.Generic.List[string]]::new()
    $runner = { param($StileArgs) $seen.Add("$env:PANGLOSS_ADMITTED/$env:PANGLOSS_PREFLIGHT_DONE"); 0 }.GetNewClosure()
    $code = & { Invoke-PgUnderStileRun -Bound @{ Mode = 'check' } -Mode check -PreflightDone -ScriptPath '/x/pg.ps1' -Runner $runner } 6>&1 | Where-Object { $_ -is [int] }
    Assert-Equal 0 $code
    Assert-Equal '1/1' $seen[0] 'both admission and preflight markers reach the re-run'
    Assert-True (-not $env:PANGLOSS_ADMITTED) 'admission marker restored'
    Assert-True (-not $env:PANGLOSS_PREFLIGHT_DONE) 'preflight marker restored'

    $env:PANGLOSS_PREFLIGHT_DONE = '1'
    $code2 = & { Invoke-PgUnderStileRun -Bound @{ Mode = 'check' } -Mode check -ScriptPath '/x/pg.ps1' -Runner $runner } 6>&1 | Where-Object { $_ -is [int] }
    Assert-Equal 0 $code2
    Assert-Equal '1/' $seen[1] 'omitting -PreflightDone clears inherited preflight marker for the re-run'
    Assert-Equal '1' $env:PANGLOSS_PREFLIGHT_DONE 'caller preflight marker restored'
    $env:PANGLOSS_PREFLIGHT_DONE = $null
}

Test-Case 'pg.ps1 skips duplicate preflight only when already admitted and clears PANGLOSS_PREFLIGHT_DONE' {
    $pg = Get-Content -Raw "$PSScriptRoot\..\pg.ps1"
    Assert-True ($pg -match "\`$preflightDone = \(\`$env:PANGLOSS_ADMITTED -eq '1'\) -and \(\`$env:PANGLOSS_PREFLIGHT_DONE -eq '1'\)") 'requires both markers'
    Assert-True ($pg -match 'Remove-Item Env:PANGLOSS_PREFLIGHT_DONE -ErrorAction SilentlyContinue') 'clears marker so nested pg.ps1 calls do not inherit it'
    Assert-True ($pg -match 'Invoke-PgUnderStileRun -Bound \$PSBoundParameters -Mode \$Mode -Class \$Class -PreflightDone') 'pg.ps1 passes -PreflightDone'
}

Test-Case 'PANGLOSS_SKIP_ADMIT=1 and PANGLOSS_ADMITTED=1 skip without calling stile' {
    foreach ($name in 'PANGLOSS_SKIP_ADMIT', 'PANGLOSS_ADMITTED') {
        $f = New-FakeStile
        $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
        Set-Item "env:$name" '1'
        $r = Invoke-PgUnderStileRun -Bound @{ Mode = 'build' } -Mode build -Runner $f.Runner 6>&1 | Where-Object { $_ -isnot [string] -and $_ -isnot [System.Management.Automation.InformationRecord] }
        $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
        Assert-Equal 0 $f.Calls.Count "$name must not call stile"
        Assert-True ($null -eq $r) "$name returns nothing, so the caller carries on"
    }
}

Test-Case 'stile absent from PATH skips with one visible line saying why' {
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $oldPath = $env:PATH
    try {
        $env:PATH = [System.IO.Path]::GetTempPath()
        $out = Invoke-PgUnderStileRun -Bound @{ Mode = 'build' } -Mode build 6>&1
    } finally { $env:PATH = $oldPath }
    $why = 'stile not on PATH'
    Assert-True ((($out | ForEach-Object { "$_" }) -join ' ').Contains($why)) "must say why it skipped: $why"
}

Test-Case 'pg.ps1 wraps heavy modes, and no admit, lease or job-count plumbing is left in the tools' {
    $pg = Get-Content -Raw "$PSScriptRoot\..\pg.ps1"
    Assert-Equal 1 ([regex]::Matches($pg, 'Invoke-PgUnderStileRun -Bound \$PSBoundParameters').Count) 'one place wraps'
    $text = (Get-ChildItem "$PSScriptRoot\.." -Filter *.ps1 | ForEach-Object { Get-Content -Raw $_.FullName }) -join "`n"
    foreach ($gone in 'Wait-StileAdmission', 'Clear-StileAdmissionMarker', 'Get-AdmitLadder', 'Set-StileLeaseJobs', 'AdmitGrantedJobs', 'AdmitPhaseJobs', 'AdmitLeaseHeld', '--hold-pid', '--release-blocker', 'ReleaseBlocker', "'admit'") {
        Assert-True (-not $text.Contains($gone)) "$gone is gone"
    }
}

Test-Case 'a run wrapped by hand is told the unwrapped call; a pg- named run is not' {
    $scope = '0::/user.slice/stile.slice/stile-background.slice/stile-background-PanGloss-my-branch-w3_p81-pwsh-948008.scope'
    $hint = Get-PgHandWrapHint -RunScope 'background:948008:0' -Cgroup $scope -Mode test
    Assert-True ($hint.Contains('records this run as `pwsh`, not pg-test')) $hint
    Assert-True ($hint.Contains('pg.ps1 -Mode test -Class background')) $hint
    Assert-True ($null -eq (Get-PgHandWrapHint -RunScope 'background:948008:0' -Cgroup ($scope -replace '-pwsh-', '-pg_test-') -Mode test)) 'named by pg.ps1'
    Assert-True ($null -eq (Get-PgHandWrapHint -RunScope 'background:111111:0' -Cgroup $scope -Mode test)) 'not the scope of the run'
    Assert-True ($null -eq (Get-PgHandWrapHint -RunScope '' -Cgroup $scope -Mode test)) 'no run'
}

Write-TestSummary
