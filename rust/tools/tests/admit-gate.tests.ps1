<#
  .DESCRIPTION
  Covers: Wait-StileAdmission (rust/tools/_common.ps1) with a fake `stile` runner and sleeper, so no
  real stile, load or clock is involved: waits on exit 10 and proceeds on 0, times out, fails closed
  on any other exit, skips visibly, and keeps preland's child runs from waiting twice.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

function New-FakeStile {
    param([int[]]$Codes)
    $state = @{ Codes = $Codes; Calls = [System.Collections.Generic.List[object]]::new() }
    $state.Runner = {
        param($StileArgs)
        $i = $state.Calls.Count
        $state.Calls.Add($StileArgs)
        $c = $state.Codes[[Math]::Min($i, $state.Codes.Count - 1)]
        [PSCustomObject]@{ Code = $c; Out = $(if ($c -eq 10) { 'waiting: load 53.71 > 2.5 x 20 cores = 50' } else { 'start: ok' }) }
    }.GetNewClosure()
    $state
}

function Invoke-Admit {
    param($Fake, [int]$MaxWait = 3600, [string]$Blocker = '')
    $slept = [System.Collections.Generic.List[int]]::new()
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $out = & { Wait-StileAdmission -Mode build -MaxWaitSeconds $MaxWait -ReleaseBlocker $Blocker -Runner $Fake.Runner -Sleeper { param($s) $slept.Add($s) } } 6>&1
    $code = @($out | Where-Object { $_ -is [int] })[-1]
    [PSCustomObject]@{ Code = $code; Slept = $slept; Text = (($out | Where-Object { $_ -isnot [int] }) | ForEach-Object { "$_" }) -join "`n" }
}

Test-Case 'exit 10, 10, 0 waits twice with backoff, then admits and marks the run admitted' {
    $f = New-FakeStile @(10, 10, 0)
    $r = Invoke-Admit $f
    Assert-Equal 0 $r.Code
    Assert-Equal 3 $f.Calls.Count
    Assert-Equal 2 $r.Slept.Count
    Assert-Equal 15 $r.Slept[0]
    Assert-Equal 22 $r.Slept[1]
    Assert-Equal 2 ([regex]::Matches($r.Text, '\[pg\] admit: waiting').Count) 'one wait line per exit 10'
    Assert-Equal '1' $env:PANGLOSS_ADMITTED
    $env:PANGLOSS_ADMITTED = $null
}

function New-DiskStile {
    param([int[]]$Codes)
    $state = @{ Codes = $Codes; Calls = 0 }
    $state.Runner = {
        param($StileArgs)
        $i = $state.Calls; $state.Calls++
        $c = $state.Codes[[Math]::Min($i, $state.Codes.Count - 1)]
        [PSCustomObject]@{ Code = $c; Out = $(if ($c -eq 10) { 'waiting: disk root has 24.8 GB free (floor 25 GB)' } else { 'start: ok' }) }
    }.GetNewClosure()
    $state
}

Test-Case 'a disk-floor wait runs gc once, reports what it freed, and re-admits at once' {
    $f = New-DiskStile @(10, 0)
    $ran = [System.Collections.Generic.List[int]]::new()
    $relief = { $ran.Add(1); [PSCustomObject]@{ Code = 0; Lines = @('[gc] 2 worktree(s) fully committed and idle 2+ days', '[gc] removed 3 directories; freed 9000000000 file bytes.') } }.GetNewClosure()
    $slept = [System.Collections.Generic.List[int]]::new()
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $out = & { Wait-StileAdmission -Mode build -Runner $f.Runner -Sleeper { param($s) $slept.Add($s) } -DiskRelief $relief } 6>&1
    Assert-Equal 0 (@($out | Where-Object { $_ -is [int] })[-1])
    Assert-Equal 1 $ran.Count 'gc must run once'
    Assert-Equal 0 $slept.Count 'the retry after gc must not sleep first'
    $text = ($out | Where-Object { $_ -isnot [int] } | ForEach-Object { "$_" }) -join "`n"
    Assert-True ($text -match 'freed 9000000000 file bytes') 'what gc freed must be printed'
    Assert-True ($text -match 'admitted for -Mode build after gc') 'the admit line says gc preceded it'
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'a disk-floor wait that gc does not clear runs gc only once and then times out' {
    $f = New-DiskStile @(10)
    $ran = [System.Collections.Generic.List[int]]::new()
    $relief = { $ran.Add(1); [PSCustomObject]@{ Code = 0; Lines = @('[gc] removed 0 directories; freed 0 file bytes.') } }.GetNewClosure()
    $slept = [System.Collections.Generic.List[int]]::new()
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $out = & { Wait-StileAdmission -Mode build -MaxWaitSeconds 0 -Runner $f.Runner -Sleeper { param($s) $slept.Add($s) } -DiskRelief $relief } 6>&1
    Assert-Equal 1 $ran.Count 'gc runs once per wait, however long the wait'
    Assert-Equal $script:ExitCodeAdmitTimeout (@($out | Where-Object { $_ -is [int] })[-1]) 'still short on disk after gc: the normal timeout'
}

Test-Case 'a load wait never runs gc' {
    $f = New-FakeStile @(10, 0)
    $ran = [System.Collections.Generic.List[int]]::new()
    $relief = { $ran.Add(1); [PSCustomObject]@{ Code = 0; Lines = @() } }.GetNewClosure()
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $null = & { Wait-StileAdmission -Mode build -Runner $f.Runner -Sleeper { param($s) } -DiskRelief $relief } 6>&1
    Assert-Equal 0 $ran.Count 'only a disk-floor wait frees disk'
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case '-ReleaseBlocker is passed through to stile' {
    $f = New-FakeStile @(0)
    $null = Invoke-Admit $f -Blocker 'queue blocked'
    $a = $f.Calls[0]
    Assert-Equal 'admit' $a[0]
    Assert-Equal 'queue blocked' $a[$a.IndexOf('--release-blocker') + 1]
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'exit 10 forever times out with ExitCodeAdmitTimeout and does not mark admitted' {
    $f = New-FakeStile @(10)
    $r = Invoke-Admit $f -MaxWait 0
    Assert-Equal $script:ExitCodeAdmitTimeout $r.Code
    Assert-Equal 1 $f.Calls.Count
    Assert-True ($r.Text -match 'nothing was started') 'timeout must say nothing started'
    Assert-True (-not $env:PANGLOSS_ADMITTED) 'a timed-out run must not claim admission'
}

Test-Case 'any exit other than 0 or 10 fails closed with ExitCodeAdmit' {
    foreach ($code in 1, 2, 3, 11, 127) {
        $r = Invoke-Admit (New-FakeStile @($code))
        Assert-Equal $script:ExitCodeAdmit $r.Code "stile exit $code"
    }
}

Test-Case 'PANGLOSS_SKIP_ADMIT=1 and PANGLOSS_ADMITTED=1 skip without calling stile' {
    foreach ($name in 'PANGLOSS_SKIP_ADMIT', 'PANGLOSS_ADMITTED') {
        $f = New-FakeStile @(10)
        $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
        Set-Item "env:$name" '1'
        $out = Wait-StileAdmission -Mode build -MaxWaitSeconds 0 -Runner $f.Runner 6>&1
        $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
        Assert-Equal 0 @($out | Where-Object { $_ -is [int] })[-1]
        Assert-Equal 0 $f.Calls.Count
        Assert-True ((($out | ForEach-Object { "$_" }) -join ' ') -match 'admit: skipped') 'skip must print one visible line'
    }
}

Test-Case 'Clear-StileAdmissionMarker clears only a marker this invocation set, never one inherited from the parent' {
    $f = New-FakeStile @(0)
    $null = Invoke-Admit $f
    Assert-Equal '1' $env:PANGLOSS_ADMITTED
    Clear-StileAdmissionMarker
    Assert-True (-not $env:PANGLOSS_ADMITTED) 'the invocation that set the marker clears it on exit'
    $env:PANGLOSS_ADMITTED = '1'; $env:PANGLOSS_SKIP_ADMIT = $null
    $null = Wait-StileAdmission -Mode build -Runner $f.Runner 6>&1
    Clear-StileAdmissionMarker
    Assert-Equal '1' $env:PANGLOSS_ADMITTED
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'stile absent from PATH skips with one visible line' {
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $oldPath = $env:PATH
    try {
        $env:PATH = [System.IO.Path]::GetTempPath()
        $out = Wait-StileAdmission -Mode build -MaxWaitSeconds 0 6>&1
    } finally { $env:PATH = $oldPath }
    Assert-Equal 0 @($out | Where-Object { $_ -is [int] })[-1]
    Assert-True ((($out | ForEach-Object { "$_" }) -join ' ') -match 'stile not on PATH') 'must say why it skipped'
}

Test-Case 'the admit wait is measured in seconds and exposed for the run receipt' {
    $f = New-FakeStile @(10, 0)
    $null = Invoke-Admit $f
    Assert-True ($script:AdmitWaitSeconds -ge 0) 'AdmitWaitSeconds is set once admitted'
    Clear-StileAdmissionMarker
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'the admit call carries only the placement and the release blocker' {
    $f = New-FakeStile @(0)
    $null = Invoke-Admit $f -Blocker 'v1 release'
    $a = $f.Calls[0]
    Assert-Equal 'admit' $a[0]
    Assert-True ($a -contains '--placement') 'placement passed'
    Assert-Equal 'v1 release' $a[([array]::IndexOf($a, '--release-blocker') + 1)]
    foreach ($gone in '--jobs', '--lease', '--hold-pid', '--shrink', '--release') { Assert-True ($a -notcontains $gone) "$gone is not asked" }
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'no lease, ladder or job-count plumbing is left in the tools' {
    $text = (Get-ChildItem "$PSScriptRoot\.." -Filter *.ps1 | ForEach-Object { Get-Content -Raw $_.FullName }) -join "`n"
    foreach ($gone in 'Get-AdmitLadder', 'Set-StileLeaseJobs', 'Set-PrelandPhaseLease', 'AdmitGrantedJobs', 'AdmitPhaseJobs', 'AdmitLeaseHeld', '--hold-pid') {
        Assert-True (-not $text.Contains($gone)) "$gone is gone"
    }
}

Write-TestSummary
