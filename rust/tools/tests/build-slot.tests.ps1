<#
  .DESCRIPTION
  Covers: Enter-ResourceSlot / Exit-ResourceSlot (rust/tools/_slots.ps1) after the switch from ONE
  counted semaphore to N named mutexes, plus the diagnostic slot ledger and commit-charge reporting.

  Why this file exists: the semaphore it replaced DEADLOCKED every worktree on this machine.
  A counted semaphore never restores its count when the holder dies, and in agent
  workflows the holder dies routinely (tool timeouts, agent stop/resume, detached invocations whose
  parent conversation is gone). Observed: 4+ worktrees waiting 20+ minutes with zero compilers alive
  machine-wide, recoverable only by hand-releasing the semaphore until it threw. The leak-on-kill
  test below is the regression gate for exactly that.

  TWO THINGS THAT SHAPE EVERY TEST HERE:

  1. Contention must be tested ACROSS PROCESSES, never within one. A Windows mutex has thread
     affinity and is RECURSIVE: the thread that already owns it re-acquires immediately instead of
     blocking. So a single-process "acquire twice, expect the second to fail" test passes trivially
     and proves nothing. (Found the hard way -- the first draft of this file asserted exactly that
     and reported the pool as broken when it was the test that was wrong.) This costs nothing in
     production, where every build is its own process, but it dictates the child-process helpers.
  2. Slot NAMES are redirected per-process, because the machine runs real builds and waiting on the
     live Global\PanGlossBuildSlot0 would either contend with them or block for the full timeout.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$script:BuildSlotMutexPrefix = "Global\PanGlossTestSlot$PID-"
$script:RunSlotMutexPrefix = "Global\PanGlossTestSlot$PID--run-"
$script:CommonPath = (Resolve-Path "$PSScriptRoot\..\_common.ps1").Path
$script:ProbeDir = New-TestTempDir -Prefix 'pg-slot-probe'
$script:ProbeHangGuardMs = 900000
$script:HolderReadyGuardMs = 900000

# A child that tries to take a slot and reports the outcome, then releases immediately.
Set-Content -Path (Join-Path $script:ProbeDir 'probe.ps1') -Encoding UTF8 -Value @'
param([string]$Common, [string]$Prefix, [int]$Slots, [int]$TimeoutSec, [string]$Pool = 'build', [string]$Verdict, [string]$Class)
. $Common
$script:BuildSlotMutexPrefix = $Prefix
$script:RunSlotMutexPrefix = "$Prefix-run-"
$extra = @{}
if ($Class) { $extra.Class = $Class }
$s = Enter-ResourceSlot -Pool $Pool -MaxConcurrent $Slots -TimeoutSeconds $TimeoutSec @extra
if ($null -eq $s) { Set-Content -LiteralPath $Verdict -Value 'DENIED' }
else { Set-Content -LiteralPath $Verdict -Value 'ACQUIRED'; Exit-ResourceSlot -Slot $s }
'@

# A child that takes a slot and then sits on it, so the test can kill it mid-hold.
Set-Content -Path (Join-Path $script:ProbeDir 'holder.ps1') -Encoding UTF8 -Value @'
param([string]$Common, [string]$Prefix, [int]$Slots, [string]$Pool = 'build', [string]$Class)
. $Common
$script:BuildSlotMutexPrefix = $Prefix
$script:RunSlotMutexPrefix = "$Prefix-run-"
$extra = @{}
if ($Class) { $extra.Class = $Class }
$s = Enter-ResourceSlot -Pool $Pool -MaxConcurrent $Slots -TimeoutSeconds 30 @extra
if ($null -eq $s) { 'DENIED'; exit 1 }
'HOLDING'
Start-Sleep -Seconds 180
'@

function Invoke-SlotProbe {
    param([int]$Slots = 1, [int]$TimeoutSec = 2, [string]$Pool = 'build', [string]$Class)
    # The child writes its verdict itself: redirected output is copied by this process and can trail the child's exit.
    $verdict = Join-Path $script:ProbeDir "probe-verdict-$([guid]::NewGuid().ToString('N')).txt"
    $err = "$verdict.err"
    $p = Start-Process -FilePath 'pwsh' -PassThru -NoNewWindow -RedirectStandardError $err `
        -ArgumentList (@('-NoProfile', '-File', (Join-Path $script:ProbeDir 'probe.ps1'),
        $script:CommonPath, $script:BuildSlotMutexPrefix, "$Slots", "$TimeoutSec", $Pool, $verdict) + @($Class | Where-Object { $_ }))
    # Hang guard only: pwsh start-up plus dot-sourcing _common.ps1 takes minutes on a loaded machine, so this is generous and names what hung.
    if (-not $p.WaitForExit($script:ProbeHangGuardMs)) {
        Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
        throw "slot probe (pool=$Pool slots=$Slots timeout=${TimeoutSec}s pid=$($p.Id)) did not finish within $($script:ProbeHangGuardMs / 1000)s"
    }
    if (-not (Test-Path -LiteralPath $verdict)) {
        $p.WaitForExit()
        throw "slot probe (pool=$Pool slots=$Slots) exited $($p.ExitCode) with no verdict: $(Get-Content -LiteralPath $err -Raw -ErrorAction SilentlyContinue)"
    }
    return (Get-Content -LiteralPath $verdict -Raw).Trim()
}

function Start-SlotHolder {
    param([int]$Slots = 1, [string]$Pool = 'build', [string]$Class)
    $out = Join-Path $script:ProbeDir "holder-out-$([guid]::NewGuid().ToString('N')).txt"
    $p = Start-Process -FilePath 'pwsh' -PassThru -NoNewWindow -RedirectStandardOutput $out `
        -ArgumentList (@('-NoProfile', '-File', (Join-Path $script:ProbeDir 'holder.ps1'),
        $script:CommonPath, $script:BuildSlotMutexPrefix, "$Slots", $Pool) + @($Class | Where-Object { $_ }))
    # Hang guard only; the child normally reports in a second or two but start-up scales with machine load.
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $script:HolderReadyGuardMs) {
        Start-Sleep -Milliseconds 100
        if ((Test-Path $out) -and ((Get-Content $out -Raw) -match 'HOLDING')) { return $p }
        if ($p.HasExited) { throw "holder child (pool=$Pool slots=$Slots) exited early: $(Get-Content $out -Raw)" }
    }
    Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
    throw "holder child (pool=$Pool slots=$Slots pid=$($p.Id)) never reported HOLDING within $($script:HolderReadyGuardMs / 1000)s"
}

function Wait-SlotHolderExit {
    param($Holder)
    if (-not $Holder.WaitForExit($script:ProbeHangGuardMs)) {
        throw "killed slot holder (pid=$($Holder.Id)) did not exit within $($script:ProbeHangGuardMs / 1000)s"
    }
}

Test-Case 'a slot is acquired and released, and can be reacquired' {
    $a = Enter-ResourceSlot -Pool 'build' -MaxConcurrent 2 -TimeoutSeconds 120
    Assert-True ($null -ne $a) 'first acquire must succeed on an idle pool'
    Exit-ResourceSlot -Slot $a
    $b = Enter-ResourceSlot -Pool 'build' -MaxConcurrent 2 -TimeoutSeconds 120
    Assert-True ($null -ne $b) 'a released slot must be reusable'
    Exit-ResourceSlot -Slot $b
}

Test-Case 'a full 1-slot pool denies another PROCESS' {
    # Cross-process, for the recursion reason in this file's header.
    $holder = Start-SlotHolder -Slots 1
    try {
        Assert-Equal 'DENIED' (Invoke-SlotProbe -Slots 1 -TimeoutSec 2) 'a held 1-slot pool must deny a second process'
    } finally { Stop-Process -Id $holder.Id -Force -ErrorAction SilentlyContinue }
}

Test-Case 'MaxConcurrent is honoured per invocation, not frozen by the first caller' {
    # A semaphore's max is fixed by whichever process creates it first; a mutex's is just how many names a caller waits on.
    $holder = Start-SlotHolder -Slots 1          # holds slot0 only
    try {
        Assert-Equal 'DENIED' (Invoke-SlotProbe -Slots 1 -TimeoutSec 2) '1-slot caller sees a full pool'
        Assert-Equal 'ACQUIRED' (Invoke-SlotProbe -Slots 2 -TimeoutSec 120) '2-slot caller may still take slot1'
    } finally { Stop-Process -Id $holder.Id -Force -ErrorAction SilentlyContinue }
}

Test-Case 'the Linux polling wait skips a slot another process holds and takes the free one' {
    # WaitAny over several named mutexes throws off Windows; this is the path Linux uses instead.
    $holder = Start-SlotHolder -Slots 1          # holds slot0 only
    $mutexes = @(0, 1 | ForEach-Object { New-ResourceSlotMutex -Name "$($script:BuildSlotMutexPrefix)$_" })
    try {
        Assert-Equal 1 (Wait-AnyMutexByPolling -Mutexes $mutexes -TimeoutMs 120000) 'slot0 is held, so slot1 must be taken'
        $mutexes[1].ReleaseMutex()
    } finally {
        Stop-Process -Id $holder.Id -Force -ErrorAction SilentlyContinue
        $mutexes | ForEach-Object { $_.Dispose() }
    }
}

Test-Case 'the Linux polling wait times out when every slot is held' {
    $holder = Start-SlotHolder -Slots 1
    $mutexes = @(New-ResourceSlotMutex -Name "$($script:BuildSlotMutexPrefix)0")
    try {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $index = Wait-AnyMutexByPolling -Mutexes $mutexes -TimeoutMs 600 -PollMs 100
        $sw.Stop()
        Assert-Equal ([System.Threading.WaitHandle]::WaitTimeout) $index 'a fully held pool must time out'
        # Lower bound only: an upper wall-clock bound measures machine load, not the wait. A hang is caught by the harness.
        Assert-True ($sw.ElapsedMilliseconds -ge 550) "the wait must not give up before its timeout (took $($sw.ElapsedMilliseconds)ms of 600ms)"
    } finally {
        Stop-Process -Id $holder.Id -Force -ErrorAction SilentlyContinue
        $mutexes | ForEach-Object { $_.Dispose() }
    }
}

Test-Case 'the Linux polling wait recovers a slot whose holder was killed' {
    $holder = Start-SlotHolder -Slots 1
    Stop-Process -Id $holder.Id -Force
    Wait-SlotHolderExit $holder   # the kernel reclaims the slot at exit; a fixed sleep races under load
    $mutexes = @(New-ResourceSlotMutex -Name "$($script:BuildSlotMutexPrefix)0")
    try {
        Assert-Equal 0 (Wait-AnyMutexByPolling -Mutexes $mutexes -TimeoutMs 120000) 'an abandoned slot must be taken'
        $mutexes[0].ReleaseMutex()
    } finally { $mutexes | ForEach-Object { $_.Dispose() } }
}

Test-Case 'timing out returns null rather than throwing or hanging' {
    $holder = Start-SlotHolder -Slots 1
    try {
        # DENIED is Enter-ResourceSlot having returned null, which pg.ps1 maps to exit 15.
        Assert-Equal 'DENIED' (Invoke-SlotProbe -Slots 1 -TimeoutSec 1)
    } finally { Stop-Process -Id $holder.Id -Force -ErrorAction SilentlyContinue }
}

Test-Case 'a slot whose holder is KILLED is reclaimed by the kernel, not leaked' {
    # A mutex is used because the kernel releases it when a holder dies; a counted semaphore leaks its count instead.
    $holder = Start-SlotHolder -Slots 1
    Assert-Equal 'DENIED' (Invoke-SlotProbe -Slots 1 -TimeoutSec 2) 'precondition: the slot is genuinely held'
    Stop-Process -Id $holder.Id -Force
    Wait-SlotHolderExit $holder   # the kernel reclaims the slot at exit; a fixed sleep races under load
    Assert-Equal 'ACQUIRED' (Invoke-SlotProbe -Slots 1 -TimeoutSec 120) `
        'the slot MUST be reclaimable after its holder was killed -- this is the deadlock regression'
}

Test-Case 'the build and run pools do not exclude each other' {
    # The whole reason the run pool exists: a 0.3s `pangloss parse` must not queue behind a build.
    $holder = Start-SlotHolder -Slots 1 -Pool 'build'
    try {
        Assert-Equal 'DENIED' (Invoke-SlotProbe -Slots 1 -TimeoutSec 2 -Pool 'build') 'precondition: the build pool is genuinely full'
        Assert-Equal 'ACQUIRED' (Invoke-SlotProbe -Slots 1 -TimeoutSec 120 -Pool 'run') 'a full build pool must leave the run pool free'
    } finally { Stop-Process -Id $holder.Id -Force -ErrorAction SilentlyContinue }

    $runHolder = Start-SlotHolder -Slots 1 -Pool 'run'
    try {
        Assert-Equal 'DENIED' (Invoke-SlotProbe -Slots 1 -TimeoutSec 2 -Pool 'run') 'precondition: the run pool is genuinely full'
        Assert-Equal 'ACQUIRED' (Invoke-SlotProbe -Slots 1 -TimeoutSec 120 -Pool 'build') 'a full run pool must leave the build pool free'
    } finally { Stop-Process -Id $runHolder.Id -Force -ErrorAction SilentlyContinue }
}

Test-Case 'a killed run-slot holder is reclaimed by the kernel, same as a build slot' {
    $holder = Start-SlotHolder -Slots 1 -Pool 'run'
    Assert-Equal 'DENIED' (Invoke-SlotProbe -Slots 1 -TimeoutSec 2 -Pool 'run') 'precondition: the slot is genuinely held'
    Stop-Process -Id $holder.Id -Force
    Wait-SlotHolderExit $holder   # the kernel reclaims the slot at exit; a fixed sleep races under load
    Assert-Equal 'ACQUIRED' (Invoke-SlotProbe -Slots 1 -TimeoutSec 120 -Pool 'run') `
        'the run pool must self-heal on a dead holder exactly as the build pool does'
}

Test-Case 'the two pools keep separate ledgers' {
    # A shared ledger would report a run as occupying a build slot, which is what the split exists to stop.
    $env:PANGLOSS_STATE_ROOT = New-TestTempDir -Prefix 'pg-slots'
    try {
        Write-SlotHolder -Pool 'run' -Slot 0 -Mode 'run' -Worktree 'probe'
        Assert-Equal 0 @(Get-SlotHolders -Pool 'build').Count 'a run holder must not appear in the build pool'
        $r = @(Get-SlotHolders -Pool 'run')
        Assert-Equal 1 $r.Count
        Assert-Equal 'run' $r[0].Pool
        Clear-SlotHolder -Pool 'run' -Slot 0
        Assert-Equal 0 @(Get-SlotHolders -Pool 'run').Count
    } finally { Remove-Item Env:\PANGLOSS_STATE_ROOT -ErrorAction SilentlyContinue }
}

Test-Case 'Exit-ResourceSlot tolerates null and a double release without throwing' {
    # Runs inside a finally, so it must never itself throw and mask a build failure underneath it.
    Exit-ResourceSlot -Slot $null
    $s = Enter-ResourceSlot -Pool 'build' -MaxConcurrent 2 -TimeoutSeconds 120
    Exit-ResourceSlot -Slot $s
    Exit-ResourceSlot -Slot $s
    Assert-True $true 'no throw'
}

foreach ($pool in 'build', 'run') {
    Test-Case "an urgent $pool run gets in while two others hold the ordinary slots, and only one urgent extra exists" {
        $env:PANGLOSS_STATE_ROOT = New-TestTempDir -Prefix 'pg-slots'
        $holders = @()
        try {
            $holders += Start-SlotHolder -Slots 2 -Pool $pool
            $holders += Start-SlotHolder -Slots 2 -Pool $pool
            Assert-Equal 'DENIED' (Invoke-SlotProbe -Slots 2 -TimeoutSec 2 -Pool $pool) 'no -Class: two slots, as before'
            Assert-Equal 'DENIED' (Invoke-SlotProbe -Slots 2 -TimeoutSec 2 -Pool $pool -Class normal) 'normal has two slots'
            Assert-Equal 'ACQUIRED' (Invoke-SlotProbe -Slots 2 -TimeoutSec 120 -Pool $pool -Class urgent) 'urgent has a third'
            $holders += Start-SlotHolder -Slots 2 -Pool $pool -Class urgent
            Assert-Equal 'DENIED' (Invoke-SlotProbe -Slots 2 -TimeoutSec 2 -Pool $pool -Class urgent) 'the extra slot is one slot'
        } finally {
            $holders | ForEach-Object { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue }
            Remove-Item Env:\PANGLOSS_STATE_ROOT -ErrorAction SilentlyContinue
        }
    }

    Test-Case "a background $pool run cannot take a second slot, and normal still gets in" {
        $env:PANGLOSS_STATE_ROOT = New-TestTempDir -Prefix 'pg-slots'
        $holder = Start-SlotHolder -Slots 2 -Pool $pool -Class background
        try {
            Assert-Equal 'DENIED' (Invoke-SlotProbe -Slots 2 -TimeoutSec 2 -Pool $pool -Class background) 'background holds at most one'
            Assert-Equal 'ACQUIRED' (Invoke-SlotProbe -Slots 2 -TimeoutSec 120 -Pool $pool -Class normal) 'the other slot is free for normal'
        } finally {
            Stop-Process -Id $holder.Id -Force -ErrorAction SilentlyContinue
            Remove-Item Env:\PANGLOSS_STATE_ROOT -ErrorAction SilentlyContinue
        }
    }
}

Test-Case 'each class gets its slot numbers, and older two-slot checkouts share 0 and 1' {
    Assert-Equal '0,1,2' (@(Get-ResourceSlotIndices -Width 2 -Class urgent) -join ',')
    Assert-Equal '0,1' (@(Get-ResourceSlotIndices -Width 2) -join ',')
    Assert-Equal '1' (@(Get-ResourceSlotIndices -Width 2 -Class background) -join ',')
    Assert-Equal '1,2,3' (@(Get-ResourceSlotIndices -Width 4 -Class background) -join ',')
    Assert-Equal '0' (@(Get-ResourceSlotIndices -Width 1 -Class background) -join ',')
}

Test-Case 'the waiting message names each holder with its class, worktree and age' {
    $env:PANGLOSS_STATE_ROOT = New-TestTempDir -Prefix 'pg-slots'
    $holder = $null
    try {
        $holder = Start-SlotHolder -Slots 1 -Class background
        $text = (& { $null = Enter-ResourceSlot -Pool build -MaxConcurrent 1 -TimeoutSeconds 1 } 6>&1 | ForEach-Object { "$_" }) -join "`n"
        Assert-True ($text -match 'background build in \S+\) -- alive since [\d:]+ for \d+m') $text
    } finally {
        if ($holder) { Stop-Process -Id $holder.Id -Force -ErrorAction SilentlyContinue }
        Remove-Item Env:\PANGLOSS_STATE_ROOT -ErrorAction SilentlyContinue
    }
}

# Ledger: DIAGNOSTIC ONLY -- never consulted to decide whether a slot is free; the mutexes are the exclusion.

Test-Case 'the ledger records a holder and reports it as alive' {
    $env:PANGLOSS_STATE_ROOT = New-TestTempDir -Prefix 'pg-slots'
    try {
        Write-SlotHolder -Pool 'build' -Slot 0 -Mode 'corpus-test' -Worktree 'crp-objective'
        $h = @(Get-SlotHolders -Pool 'build')
        Assert-Equal 1 $h.Count
        Assert-Equal 'corpus-test' $h[0].Mode
        Assert-Equal 'crp-objective' $h[0].Worktree
        Assert-True $h[0].Alive 'this process is the recorded holder, so it must read as alive'
        Clear-SlotHolder -Pool 'build' -Slot 0
        Assert-Equal 0 @(Get-SlotHolders -Pool 'build').Count
    } finally { Remove-Item Env:\PANGLOSS_STATE_ROOT -ErrorAction SilentlyContinue }
}

Test-Case 'a stale entry from a dead holder reads as NOT alive rather than being trusted' {
    # Expected and harmless after a kill. This is a label on a diagnostic, never a decision input.
    $env:PANGLOSS_STATE_ROOT = New-TestTempDir -Prefix 'pg-slots'
    try {
        $dir = Get-SlotLedgerPath -Pool 'build'
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        '{"Pid":999999,"Mode":"build","Worktree":"ghost","AcquiredAt":"01:02:03"}' |
            Set-Content -Path (Join-Path $dir 'slot1.json') -Encoding UTF8
        $h = @(Get-SlotHolders -Pool 'build')
        Assert-Equal 1 $h.Count
        Assert-False $h[0].Alive 'a nonexistent pid must never read as alive'
    } finally { Remove-Item Env:\PANGLOSS_STATE_ROOT -ErrorAction SilentlyContinue }
}

Test-Case 'a corrupt ledger entry is skipped, not thrown on' {
    $env:PANGLOSS_STATE_ROOT = New-TestTempDir -Prefix 'pg-slots'
    try {
        $dir = Get-SlotLedgerPath -Pool 'build'
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        'not json at all' | Set-Content -Path (Join-Path $dir 'slot0.json') -Encoding UTF8
        Assert-Equal 0 @(Get-SlotHolders -Pool 'build').Count 'a half-written file must degrade to no-data'
    } finally { Remove-Item Env:\PANGLOSS_STATE_ROOT -ErrorAction SilentlyContinue }
}

Test-Case 'commit charge is reported and is internally consistent' {
    # Commit charge, not physical memory: a git fork can fail on MEM_COMMIT while physical memory is free.
    $c = Get-CommitChargeGB
    if ($null -ne $c) {
        Assert-True ($c.LimitGB -gt 0) 'commit limit must be positive'
        Assert-True ($c.CommittedGB -ge 0)
        Assert-True ($c.PercentUsed -ge 0) "percent out of range: $($c.PercentUsed)"
        # Linux enforces CommitLimit only in strict mode (vm.overcommit_memory=2); otherwise Committed_AS may exceed it.
        $limitEnforced = -not $IsLinux -or ((Get-Content -Raw '/proc/sys/vm/overcommit_memory').Trim() -eq '2')
        if ($limitEnforced) {
            Assert-True ($c.CommittedGB -le $c.LimitGB) 'committed cannot exceed an enforced limit'
            Assert-True ($c.PercentUsed -le 100) "percent out of range: $($c.PercentUsed)"
        }
    }
}

Test-Case 'an uncontended slot is taken without the waiting banner or the holder listing, and the ledger still records it' {
    $env:PANGLOSS_STATE_ROOT = New-TestTempDir -Prefix 'pg-slots'
    try {
        $out = & { $s = Enter-ResourceSlot -Pool run -MaxConcurrent 2 -TimeoutSeconds 5; $script:fastSlot = $s } 6>&1
        $text = ($out | ForEach-Object { "$_" }) -join "`n"
        Assert-True ($null -ne $script:fastSlot) 'acquired'
        Assert-False ($text -match 'waiting for a run slot') 'no banner when free'
        Assert-True ($text -match 'took run slot \d after') 'the took line names the slot and the wait'
        Assert-True (@(Get-SlotHolders -Pool run | Where-Object { $_.Pid -eq $PID }).Count -eq 1) 'ledger entry written'
        Exit-ResourceSlot -Slot $script:fastSlot
        Assert-Equal 0 @(Get-SlotHolders -Pool run).Count 'ledger entry removed on exit'
    } finally { Remove-Item Env:\PANGLOSS_STATE_ROOT -ErrorAction SilentlyContinue }
}

Write-TestSummary
