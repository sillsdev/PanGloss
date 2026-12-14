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
    $out = & { Wait-StileAdmission -Jobs 3 -Mode build -MaxWaitSeconds $MaxWait -ReleaseBlocker $Blocker -Runner $Fake.Runner -Sleeper { param($s) $slept.Add($s) } } 6>&1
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
    $out = & { Wait-StileAdmission -Jobs 1 -Mode build -Runner $f.Runner -Sleeper { param($s) $slept.Add($s) } -DiskRelief $relief } 6>&1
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
    $out = & { Wait-StileAdmission -Jobs 1 -Mode build -MaxWaitSeconds 0 -Runner $f.Runner -Sleeper { param($s) $slept.Add($s) } -DiskRelief $relief } 6>&1
    Assert-Equal 1 $ran.Count 'gc runs once per wait, however long the wait'
    Assert-Equal $script:ExitCodeAdmitTimeout (@($out | Where-Object { $_ -is [int] })[-1]) 'still short on disk after gc: the normal timeout'
}

Test-Case 'a load wait never runs gc' {
    $f = New-FakeStile @(10, 0)
    $ran = [System.Collections.Generic.List[int]]::new()
    $relief = { $ran.Add(1); [PSCustomObject]@{ Code = 0; Lines = @() } }.GetNewClosure()
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $null = & { Wait-StileAdmission -Jobs 1 -Mode build -Runner $f.Runner -Sleeper { param($s) } -DiskRelief $relief } 6>&1
    Assert-Equal 0 $ran.Count 'only a disk-floor wait frees disk'
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'stile is asked for the jobs the mode uses and passes -ReleaseBlocker through' {
    $f = New-FakeStile @(0)
    $null = Invoke-Admit $f -Blocker 'queue blocked'
    $a = $f.Calls[0]
    Assert-Equal 'admit' $a[0]
    Assert-Equal '3' $a[$a.IndexOf('--jobs') + 1]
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
        $out = Wait-StileAdmission -Jobs 1 -Mode build -MaxWaitSeconds 0 -Runner $f.Runner 6>&1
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
    $null = Wait-StileAdmission -Jobs 1 -Mode build -Runner $f.Runner 6>&1
    Clear-StileAdmissionMarker
    Assert-Equal '1' $env:PANGLOSS_ADMITTED
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'stile absent from PATH skips with one visible line' {
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $oldPath = $env:PATH
    try {
        $env:PATH = [System.IO.Path]::GetTempPath()
        $out = Wait-StileAdmission -Jobs 1 -Mode build -MaxWaitSeconds 0 6>&1
    } finally { $env:PATH = $oldPath }
    Assert-Equal 0 @($out | Where-Object { $_ -is [int] })[-1]
    Assert-True ((($out | ForEach-Object { "$_" }) -join ' ') -match 'stile not on PATH') 'must say why it skipped'
}

Test-Case 'the admit asks for a lease held by this process, with the jobs it was given' {
    $f = New-FakeStile @(0)
    $null = Invoke-Admit $f
    $a = $f.Calls[0]
    Assert-True ($a -contains '--lease') 'must pass --lease'
    Assert-Equal "$PID" $a[$a.IndexOf('--hold-pid') + 1]
    Assert-Equal '3' $a[$a.IndexOf('--jobs') + 1]
    Clear-StileAdmissionMarker -Runner { param($x) }
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'Clear-StileAdmissionMarker releases the lease once, for this pid, only after an admit' {
    $calls = [System.Collections.Generic.List[object]]::new()
    $rel = { param($StileArgs) $calls.Add($StileArgs) }.GetNewClosure()
    Clear-StileAdmissionMarker -Runner $rel
    Assert-Equal 0 $calls.Count 'no lease held, nothing to release'
    $f = New-FakeStile @(0)
    $null = Invoke-Admit $f
    Clear-StileAdmissionMarker -Runner $rel
    Clear-StileAdmissionMarker -Runner $rel
    Assert-Equal 1 $calls.Count 'released exactly once'
    Assert-Equal 'admit' $calls[0][0]
    Assert-True ($calls[0] -contains '--release') 'must pass --release'
    Assert-Equal "$PID" $calls[0][$calls[0].IndexOf('--hold-pid') + 1]
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'a failing release never throws' {
    $null = Invoke-Admit (New-FakeStile @(0))
    Clear-StileAdmissionMarker -Runner { param($x) throw 'stile gone' }
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'the admit wait is measured in seconds and exposed for the run receipt' {
    $f = New-FakeStile @(10, 0)
    $null = Invoke-Admit $f
    Assert-True ($script:AdmitWaitSeconds -ge 0) 'AdmitWaitSeconds is set once admitted'
    Clear-StileAdmissionMarker -Runner { param($x) }
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'pg.ps1 asks for the job count it computed, and preland no longer asks for a constant 1' {
    $pg = Get-Content -Raw "$PSScriptRoot\..\pg.ps1"
    Assert-True ($pg -match 'Wait-StileAdmission -Jobs \$admitJobs') 'heavy modes pass admitJobs'
    Assert-True ($pg -match '\$admitJobs = if \(\$Mode -eq ''run'' -and \$Exe\) \{ 1 \} else \{ \$Jobs \}') 'admitJobs is the resolved $Jobs (also CARGO_BUILD_JOBS)'
    Assert-True ($pg -match 'Wait-StileAdmission -Jobs \(\[Math\]::Max\(1, \$prelandJobs\)\)') 'preland passes its derived count'
    Assert-Equal 2 ([regex]::Matches($pg, 'Get-PgDefaultJobs').Count) 'one helper derives the default job count for both'
}

# Fake stile that grants only asks of at most $Fit jobs and refuses (exit 10) larger ones; records every --jobs asked.
function New-FitStile {
    param([int]$Fit)
    $state = @{ Asked = [System.Collections.Generic.List[int]]::new() }
    $state.Runner = {
        param($StileArgs)
        $n = [int]$StileArgs[([array]::IndexOf($StileArgs, '--jobs') + 1)]
        $state.Asked.Add($n)
        if ($n -le $Fit) { [PSCustomObject]@{ Code = 0; Out = 'start: ok' } }
        else { [PSCustomObject]@{ Code = 10; Out = "waiting: build jobs $($n + 30)/40" } }
    }.GetNewClosure()
    $state
}

Test-Case 'the ladder halves from -Jobs down to the floor' {
    Assert-Equal '14,7,3,2' ((Get-AdmitLadder -Jobs 14 -MinJobs 2) -join ',')
    Assert-Equal '4' ((Get-AdmitLadder -Jobs 4 -MinJobs 4) -join ',')
    Assert-Equal '1' ((Get-AdmitLadder -Jobs 1 -MinJobs 2) -join ',')
}

Test-Case 'a refused full ask falls down the ladder in the same round and leases the granted count' {
    $f = New-FitStile 5
    $slept = [System.Collections.Generic.List[int]]::new()
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $out = & { Wait-StileAdmission -Jobs 14 -MinJobs 2 -Mode check -Runner $f.Runner -Sleeper { param($s) $slept.Add($s) } } 6>&1
    Assert-Equal 0 (@($out | Where-Object { $_ -is [int] })[-1])
    Assert-Equal '14,7,3' ($f.Asked -join ',') 'asks 14, 7, then 3 and stops at the first grant'
    Assert-Equal 3 $script:AdmitGrantedJobs
    Assert-Equal 0 $slept.Count
    Assert-True ((($out | Where-Object { $_ -isnot [int] }) -join "`n") -match 'with 3 of 14 jobs') 'the admit line says granted of asked'
    Clear-StileAdmissionMarker -Runner { param($x) }
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'nothing fits: every recheck asks the whole ladder, then times out holding no lease' {
    $f = New-FitStile 0
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $out = & { Wait-StileAdmission -Jobs 8 -MinJobs 2 -Mode check -MaxWaitSeconds 0 -Runner $f.Runner -Sleeper { param($s) } } 6>&1
    Assert-Equal $script:ExitCodeAdmitTimeout (@($out | Where-Object { $_ -is [int] })[-1])
    Assert-Equal '8,4,2' ($f.Asked -join ',')
    Assert-True (-not $script:AdmitLeaseHeld) 'no lease after a timeout'
}

Test-Case 'without -MinJobs the ask is exactly -Jobs' {
    $f = New-FitStile 0
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $null = & { Wait-StileAdmission -Jobs 6 -Mode build -MaxWaitSeconds 0 -Runner $f.Runner -Sleeper { param($s) } } 6>&1
    Assert-Equal '6' ($f.Asked -join ',')
}

Test-Case 'the test phase re-takes the lease at the thread count; a refused shrink keeps the larger lease' {
    $f = New-FitStile 14
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $null = & { Wait-StileAdmission -Jobs 14 -MinJobs 2 -Mode test -Runner $f.Runner -Sleeper { param($s) } } 6>&1
    Assert-Equal 14 $script:AdmitGrantedJobs
    Assert-Equal 6 (& { Set-StileLeaseJobs -Jobs 6 -Runner $f.Runner } 6>&1 | Where-Object { $_ -is [int] })
    Assert-Equal '14,6' ($f.Asked -join ',')
    Assert-Equal 6 $script:AdmitGrantedJobs
    Assert-Equal '14,6' ($script:AdmitPhaseJobs -join ',') 'receipt lists granted count per phase'
    $refuse = { param($a) [PSCustomObject]@{ Code = 10; Out = 'waiting: load' } }
    Assert-Equal 6 (& { Set-StileLeaseJobs -Jobs 2 -Runner $refuse } 6>&1 | Where-Object { $_ -is [int] }) 'a refused shrink keeps the lease'
    Assert-Equal 6 $script:AdmitGrantedJobs
    Clear-StileAdmissionMarker -Runner { param($x) }
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'a lock-busy exit 10 retries the same rung next round instead of walking the ladder' {
    $calls = [System.Collections.Generic.List[int]]::new()
    $runner = { param($a) $calls.Add([int]$a[([array]::IndexOf($a, '--jobs') + 1)]); if ($calls.Count -le 1) { [PSCustomObject]@{ Code = 10; Out = 'waiting: another admit holds the lease lock; wait' } } else { [PSCustomObject]@{ Code = 0; Out = 'start: ok' } } }.GetNewClosure()
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    $null = & { Wait-StileAdmission -Jobs 14 -MinJobs 2 -Mode check -Runner $runner -Sleeper { param($s) } } 6>&1
    Assert-Equal '14,14' ($calls -join ',')
    Clear-StileAdmissionMarker -Runner { param($x) }
    $env:PANGLOSS_ADMITTED = $null
}

Test-Case 'a lease of another holder pid can be grown and shrunk' {
    $f = New-FitStile 14
    Assert-Equal 6 (& { Set-StileLeaseJobs -Jobs 6 -HoldPid 4242 -Current 14 -Runner $f.Runner } 6>&1 | Where-Object { $_ -is [int] })
    Assert-Equal 14 (& { Set-StileLeaseJobs -Jobs 14 -HoldPid 4242 -Current 6 -Runner $f.Runner } 6>&1 | Where-Object { $_ -is [int] })
}

Test-Case 'pg.ps1 wires fit-down, CARGO_BUILD_JOBS from the grant, the test-phase shrink and the receipt' {
    $pg = Get-Content -Raw "$PSScriptRoot\..\pg.ps1"
    Assert-True ($pg -match 'Wait-StileAdmission -Jobs \$admitJobs -MinJobs') 'fit-down floor passed'
    Assert-True ($pg -match '\$env:CARGO_BUILD_JOBS = "\$Jobs"\s*\}') 'CARGO_BUILD_JOBS reset from the grant'
    Assert-True ($pg -match 'Set-StileLeaseJobs -Jobs') 'test phase shrinks to TestThreads'
    Assert-True ($pg -match '-AdmitJobs') 'receipt carries per-phase granted jobs'
}

Write-TestSummary
