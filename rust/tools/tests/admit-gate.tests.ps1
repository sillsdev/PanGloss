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
    $bound = @{ Mode = 'test'; Package = @('pg-cli', 'pg-parse'); Full = [switch]::new($true); NoSccache = [switch]::new($false); Jobs = 4; ExtraArgs = @('--', 'foo') }
    Assert-Equal '-Full -Jobs 4 -Mode test -Package pg-cli pg-parse -- foo' ((ConvertTo-PgArgumentList -Bound $bound) -join ' ')
}

Test-Case 'a heavy run is wrapped in stile run with the class and returns stile exit code' {
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $f = New-FakeStile 7
    $code = & { Invoke-PgUnderStileRun -Bound @{ Mode = 'build' } -Mode build -Class urgent -ScriptPath '/x/pg.ps1' -Runner $f.Runner } 6>&1 | Where-Object { $_ -is [int] }
    Assert-Equal 7 $code
    Assert-Equal 1 $f.Calls.Count
    Assert-Equal 'run --class urgent --name pg-build -- pwsh -NoProfile -File /x/pg.ps1 -Mode build' ($f.Calls[0] -join ' ')
    Assert-Equal '1' $f.Marker[0] 'the re-run carries PANGLOSS_ADMITTED=1'
    Assert-True (-not $env:PANGLOSS_ADMITTED) 'the marker does not outlive the call'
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

Test-Case 'pg.ps1 wraps heavy modes and preland, and no admit, lease or job-count plumbing is left in the tools' {
    $pg = Get-Content -Raw "$PSScriptRoot\..\pg.ps1"
    Assert-Equal 2 ([regex]::Matches($pg, 'Invoke-PgUnderStileRun -Bound \$PSBoundParameters').Count) 'heavy modes and preland'
    $text = (Get-ChildItem "$PSScriptRoot\.." -Filter *.ps1 | ForEach-Object { Get-Content -Raw $_.FullName }) -join "`n"
    foreach ($gone in 'Wait-StileAdmission', 'Clear-StileAdmissionMarker', 'Get-AdmitLadder', 'Set-StileLeaseJobs', 'Set-PrelandPhaseLease', 'AdmitGrantedJobs', 'AdmitPhaseJobs', 'AdmitLeaseHeld', '--hold-pid', '--release-blocker', 'ReleaseBlocker', "'admit'") {
        Assert-True (-not $text.Contains($gone)) "$gone is gone"
    }
}

Test-Case 'a run wrapped by hand is told the unwrapped call; a pg- named run is not' {
    $scope = '0::/user.slice/stile.slice/stile-background.slice/stile-background-PanGloss-my-branch-w3_p81-pwsh-948008.scope'
    $hint = Get-PgHandWrapHint -RunScope 'background:948008:0' -Cgroup $scope -Mode preland
    Assert-True ($hint.Contains('records this run as `pwsh`, not pg-preland')) $hint
    Assert-True ($hint.Contains('pg.ps1 -Mode preland -Class background')) $hint
    Assert-True ($null -eq (Get-PgHandWrapHint -RunScope 'background:948008:0' -Cgroup ($scope -replace '-pwsh-', '-pg_preland-') -Mode preland)) 'named by pg.ps1'
    Assert-True ($null -eq (Get-PgHandWrapHint -RunScope 'background:111111:0' -Cgroup $scope -Mode preland)) 'not the scope of the run'
    Assert-True ($null -eq (Get-PgHandWrapHint -RunScope '' -Cgroup $scope -Mode preland)) 'no run'
}

Write-TestSummary
