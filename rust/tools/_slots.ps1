$script:BuildSlotMutexPrefix = 'Global\PanGlossBuildSlot'
$script:RunSlotMutexPrefix = 'Global\PanGlossRunSlot'
$script:MaxResourceSlotWidth = 64
$script:DefaultRunSlots = if ($env:PANGLOSS_RUN_SLOTS) { [int]$env:PANGLOSS_RUN_SLOTS } else { 4 }
$script:RunThreadsPerSlot = if ($env:PANGLOSS_RUN_THREADS_PER_SLOT) { [int]$env:PANGLOSS_RUN_THREADS_PER_SLOT } else { 1 }

function Get-SlotMutexPrefix {
    param([ValidateSet('build', 'run')][string]$Pool = 'build')
    if ($Pool -eq 'run') { return $script:RunSlotMutexPrefix }
    return $script:BuildSlotMutexPrefix
}

function Get-ResourceSlotContract {
    param([ValidateSet('build', 'run')][string]$Pool = 'build', [int]$RequestedWidth = 1)
    if ($RequestedWidth -lt 1 -or $RequestedWidth -gt $script:MaxResourceSlotWidth) {
        throw "resource slot width $RequestedWidth is outside the supported range 1..$($script:MaxResourceSlotWidth) for the $Pool pool"
    }
    return [PSCustomObject]@{
        Pool = $Pool
        Prefix = Get-SlotMutexPrefix -Pool $Pool
        RequestedWidth = $RequestedWidth
    }
}

function Get-ResourceSlotIndices {
    # Which slot numbers a class may hold in a pool of this width (docs/research/build-resource-governance.md).
    # Older checkouts wait on 0..width-1 only, so the urgent slot is the next number up.
    param([Parameter(Mandatory)][int]$Width, [ValidateSet('urgent', 'normal', 'background')][string]$Class = 'normal')
    switch ($Class) {
        'urgent' { return @(0..$Width) }
        'background' { return @([Math]::Min(1, $Width - 1)..($Width - 1)) }
        default { return @(0..($Width - 1)) }
    }
}

function New-ResourceSlotMutex {
    param([Parameter(Mandatory)][string]$Name)
    try {
        return New-Object System.Threading.Mutex($false, $Name)
    } catch [System.UnauthorizedAccessException] {
        return New-Object System.Threading.Mutex($false, ($Name -replace '^Global\\', 'Local\'))
    }
}

function Wait-AnyMutexByPolling {
    <#
      .DESCRIPTION
      WaitHandle.WaitAny over several named mutexes throws NotSupportedException off Windows, so
      Linux polls each mutex instead. Returns the acquired index, or WaitHandle.WaitTimeout.
    #>
    param(
        [Parameter(Mandatory)][System.Threading.Mutex[]]$Mutexes,
        [int]$TimeoutMs = [System.Threading.Timeout]::Infinite,
        [string]$Pool = 'build',
        [int]$PollMs = 250
    )
    $deadline = if ($TimeoutMs -lt 0) { [datetime]::MaxValue } else { (Get-Date).AddMilliseconds($TimeoutMs) }
    while ($true) {
        for ($i = 0; $i -lt $Mutexes.Count; $i++) {
            try {
                if ($Mutexes[$i].WaitOne(0)) { return $i }
            } catch [System.Threading.AbandonedMutexException] {
                Write-Host "[build-env] recovered an abandoned $Pool slot ($i) -- its previous holder exited without releasing it." -ForegroundColor Yellow
                return $i
            }
        }
        if ((Get-Date) -ge $deadline) { return [System.Threading.WaitHandle]::WaitTimeout }
        Start-Sleep -Milliseconds $PollMs
    }
}

function Enter-ResourceSlot {
    param(
        [ValidateSet('build', 'run')][string]$Pool = 'build',
        [int]$MaxConcurrent = 2,
        [int]$TimeoutSeconds = 0,
        [ValidateSet('urgent', 'normal', 'background')][string]$Class = $(if ($script:CurrentPgClass) { $script:CurrentPgClass } else { 'normal' })
    )
    $contract = Get-ResourceSlotContract -Pool $Pool -RequestedWidth $MaxConcurrent
    $numbers = @(Get-ResourceSlotIndices -Width $MaxConcurrent -Class $Class)
    $mutexes = @($numbers | ForEach-Object { New-ResourceSlotMutex -Name "$($contract.Prefix)$_" })

    $waited = [Diagnostics.Stopwatch]::StartNew()
    $index = -1
    # An uncontended slot is taken without the waiting banner and the holder listing (about 0.4 s of JSON and process reads).
    try {
        for ($i = 0; $i -lt $mutexes.Count -and $index -lt 0; $i++) { if ($mutexes[$i].WaitOne(0)) { $index = $i } }
    } catch [System.Threading.AbandonedMutexException] {
        $index = $i
        Write-Host "[build-env] recovered an abandoned $Pool slot ($index) -- its previous holder exited without releasing it." -ForegroundColor Yellow
    }
    if ($index -lt 0) {
    Write-Host "[build-env] waiting for a $Pool slot ($Class may use $($numbers.Count), across all worktrees)..." -ForegroundColor DarkGray
    try {
        foreach ($h in @(Get-SlotHolders -Pool $Pool)) {
            $age = if ($null -ne $h.AgeMinutes) { " for $($h.AgeMinutes)m" } else { '' }
            $state = if ($h.Alive) { "alive since $($h.AcquiredAt)$age" } else { 'NOT ALIVE (kernel will hand this slot over)' }
            $holderClass = if ($h.Class) { $h.Class } else { 'unknown class' }
            Write-Host "[build-env]   $Pool slot $($h.Slot): pid $($h.Pid) ($holderClass $($h.Mode) in $($h.Worktree)) -- $state" -ForegroundColor DarkGray
        }
    } catch {}

    $timeoutMs = if ($TimeoutSeconds -le 0) { [System.Threading.Timeout]::Infinite } else { $TimeoutSeconds * 1000 }
    try {
        if ($mutexes.Count -gt 1 -and ($IsLinux -or $IsMacOS)) {
            $index = Wait-AnyMutexByPolling -Mutexes $mutexes -TimeoutMs $timeoutMs -Pool $Pool
        } else {
            $index = [System.Threading.WaitHandle]::WaitAny($mutexes, $timeoutMs)
        }
    } catch [System.Threading.AbandonedMutexException] {
        $index = $_.Exception.MutexIndex
        Write-Host "[build-env] recovered an abandoned $Pool slot ($index) -- its previous holder exited without releasing it." -ForegroundColor Yellow
    }
    }

    if ($index -eq [System.Threading.WaitHandle]::WaitTimeout -or $index -lt 0) {
        foreach ($m in $mutexes) { $m.Dispose() }
        return $null
    }
    $held = $mutexes[$index]
    $index = $numbers[$index]
    Write-Host ("[build-env] took {0} slot {1} after {2}s" -f $Pool, $index, [math]::Round($waited.Elapsed.TotalSeconds, 1).ToString([Globalization.CultureInfo]::InvariantCulture)) -ForegroundColor DarkGray

    $slot = [PSCustomObject]@{
        Mutexes = $mutexes
        Mutex = $held
        Index = $index
        Pool = $Pool
        Prefix = $contract.Prefix
    }
    try {
        Write-SlotHolder -Pool $Pool -Slot $index -Class $Class
    } catch {
        try { $held.ReleaseMutex() } catch {}
        foreach ($m in $mutexes) { $m.Dispose() }
        throw "could not record ownership of the acquired $Pool slot: $($_.Exception.Message)"
    }
    return $slot
}

function Exit-ResourceSlot {
    param($Slot)
    if (-not $Slot) { return }
    try {
        if ($null -ne $Slot.Index -and $Slot.Mutexes -and $Slot.Pool) {
            try { $Slot.Mutex.ReleaseMutex() } catch {}
            try { Clear-SlotHolder -Pool $Slot.Pool -Slot $Slot.Index } catch {}
            foreach ($m in $Slot.Mutexes) { $m.Dispose() }
        }
    } catch {}
}

function Get-SlotLedgerPath {
    param([ValidateSet('build', 'run')][string]$Pool = 'build')
    $root = if ($env:PANGLOSS_STATE_ROOT) { $env:PANGLOSS_STATE_ROOT } elseif ($env:ProgramData) { Join-Path $env:ProgramData 'PanGloss' } else { Join-Path ([System.IO.Path]::GetTempPath()) 'PanGloss' }
    if (-not [IO.Directory]::Exists($root)) { [void][IO.Directory]::CreateDirectory($root) }
    return (Join-Path $root "$Pool-slots")
}

function Write-SlotHolder {
    param(
        [ValidateSet('build', 'run')][string]$Pool = 'build',
        [Parameter(Mandatory)][int]$Slot,
        [string]$Mode = '',
        [string]$Worktree = '',
        [string]$Class = ''
    )
    $dir = Get-SlotLedgerPath -Pool $Pool
    [void][IO.Directory]::CreateDirectory($dir)
    if (-not $Mode) { $Mode = if ($script:CurrentPgMode) { $script:CurrentPgMode } else { 'build' } }
    if (-not $Worktree) { $Worktree = try { Split-Path (Get-RepoRoot) -Leaf } catch { 'unknown' } }
    $worktreePath = try { Get-RepoRoot } catch { '' }
    if (-not $PSBoundParameters.ContainsKey('Worktree') -and $worktreePath) { $Worktree = Split-Path $worktreePath -Leaf }
    $startTicks = ''
    if ($IsLinux) {
        $self = Get-LinuxProcessRecord -ProcessId $PID
        if ($null -eq $self.StartTicks -or $null -eq $self.Uid) { throw 'cannot identify the current Linux process in /proc' }
        $startTicks = [string]$self.StartTicks
    }
    [PSCustomObject]@{
        Pid = $PID; Mode = $Mode; Class = $Class; Worktree = $Worktree; WorktreePath = $worktreePath
        TargetDir = [string]$env:CARGO_TARGET_DIR; ProcStartTicks = $startTicks
        AcquiredAt = (Get-Date).ToString('HH:mm:ss'); AcquiredAtUtc = (Get-Date).ToUniversalTime().ToString('o')
    } |
        ConvertTo-Json -Compress | ForEach-Object { [IO.File]::WriteAllText((Join-Path $dir "slot$Slot.json"), $_, [Text.UTF8Encoding]::new($true)) }
}

function Clear-SlotHolder {
    param([ValidateSet('build', 'run')][string]$Pool = 'build', [Parameter(Mandatory)][int]$Slot)
    try { [IO.File]::Delete((Join-Path (Get-SlotLedgerPath -Pool $Pool) "slot$Slot.json")) } catch { }
}

function Get-SlotHolders {
    param([ValidateSet('build', 'run')][string]$Pool = 'build')
    $dir = Get-SlotLedgerPath -Pool $Pool
    if (-not [IO.Directory]::Exists($dir)) { return @() }
    $out = @()
    # .NET enumeration: Get-ChildItem/Get-Content cost ~0.7 s of provider start-up on a cold pwsh.
    foreach ($path in @([IO.Directory]::EnumerateFiles($dir, 'slot*.json'))) {
        $f = [PSCustomObject]@{ FullName = $path; BaseName = [IO.Path]::GetFileNameWithoutExtension($path) }
        try {
            $e = [IO.File]::ReadAllText($path) | ConvertFrom-Json
            $alive = $false
            $startTicks = [string]$e.ProcStartTicks
            if ($IsLinux -and (Get-Command Get-LinuxProcessRecord -ErrorAction SilentlyContinue)) {
                try {
                    $process = Get-LinuxProcessRecord -ProcessId ([int]$e.Pid)
                    $alive = $null -ne $process.Uid -and $process.Uid -eq (Get-LinuxEffectiveUid)
                    if ($alive -and $startTicks -and $startTicks -ne [string]$process.StartTicks) { $alive = $false }
                } catch { $alive = $false }
            } else {
                try { $alive = $null -ne (Get-Process -Id $e.Pid -ErrorAction Stop) } catch { $alive = $false }
            }
            $ageMinutes = if ($e.AcquiredAtUtc) { [int][Math]::Floor(((Get-Date).ToUniversalTime() - ([datetime]$e.AcquiredAtUtc).ToUniversalTime()).TotalMinutes) } else { $null }
            $out += [PSCustomObject]@{
                Pool       = $Pool
                Slot       = ($f.BaseName -replace '^slot', '')
                Pid        = [int]$e.Pid
                Mode       = [string]$e.Mode
                Class      = [string]$e.Class
                AgeMinutes = $ageMinutes
                Worktree   = [string]$e.Worktree
                WorktreePath = [string]$e.WorktreePath
                TargetDir = [string]$e.TargetDir
                ProcStartTicks = $startTicks
                AcquiredAt = [string]$e.AcquiredAt
                Alive      = $alive
            }
        } catch {}
    }
    return @($out | Sort-Object Slot)
}

$script:RustBuildCoreProcessNames = @('rustc.exe', 'cargo.exe')
$script:RustBuildLinkerProcessNames = @('link.exe', 'lld-link.exe', 'rust-lld.exe')
$script:RustBuildProcessNames = @($script:RustBuildCoreProcessNames) + @($script:RustBuildLinkerProcessNames)
$script:LiveBuildActivityNames = @($script:RustBuildProcessNames) + @('cc1.exe', 'cc1plus.exe', 'sccache.exe', 'cargo-nextest.exe', 'pangloss.exe')
$script:OrphanedCargoProcessNames = @($script:RustBuildProcessNames) + @('cc1.exe')

function Get-ProcessDescendants {
    param([Parameter(Mandatory)][int]$RootPid, [Parameter(Mandatory)]$Snapshot)
    $byParent = @{}
    foreach ($p in $Snapshot) {
        $key = [string]$p.ParentProcessId
        if (-not $byParent.ContainsKey($key)) { $byParent[$key] = @() }
        $byParent[$key] += $p
    }
    $root = $Snapshot | Where-Object { $_.ProcessId -eq $RootPid } | Select-Object -First 1
    $out = @()
    $visited = @{ ([string]$RootPid) = $true }
    $frontier = @([PSCustomObject]@{ ProcessId = $RootPid; CreationDate = $(if ($root) { $root.CreationDate } else { $null }) })
    while ($frontier.Count -gt 0) {
        $next = @()
        foreach ($node in $frontier) {
            foreach ($child in @($byParent[[string]$node.ProcessId])) {
                if ($node.CreationDate -and $child.CreationDate -and $child.CreationDate -lt $node.CreationDate) { continue }
                $key = [string]$child.ProcessId
                if (-not $key -or $visited.ContainsKey($key)) { continue }
                $visited[$key] = $true
                $out += $child
                $next += $child
            }
        }
        $frontier = $next
    }
    return $out
}

function Test-ManagedProcessTreeIdle {
    param([Parameter(Mandatory)][int]$RootPid, [Parameter(Mandatory)]$Snapshot, [string[]]$ExtraLiveNames = @())
    $root = $Snapshot | Where-Object { $_.ProcessId -eq $RootPid } | Select-Object -First 1
    if (-not $root) { return $false }
    $tree = @($root) + @(Get-ProcessDescendants -RootPid $RootPid -Snapshot $Snapshot)
    $active = @($tree | Where-Object { $_.Name -in @($script:LiveBuildActivityNames) + @($ExtraLiveNames) })
    return $active.Count -eq 0
}

function Test-BuildSlotHolderStale {
    param($Holder, $Snapshot, [int]$MinAgeMinutes = 20, [datetime]$Now = (Get-Date))
    if (-not $Holder.Alive) { return $false }
    $proc = $Snapshot | Where-Object { $_.ProcessId -eq $Holder.Pid } | Select-Object -First 1
    if (-not $proc -or -not $proc.CreationDate) { return $false }
    if (($Now - $proc.CreationDate).TotalMinutes -lt $MinAgeMinutes) { return $false }
    return Test-ManagedProcessTreeIdle -RootPid $Holder.Pid -Snapshot $Snapshot
}

function Remove-StaleBuildSlotHolders {
    param([switch]$WhatIfOnly = $true, [int]$MinAgeMinutes = 20)
    $snapshot = Get-ProcessSnapshot
    $now = Get-Date
    foreach ($h in @(Get-SlotHolders -Pool 'build')) {
        if (-not (Test-BuildSlotHolderStale -Holder $h -Snapshot $snapshot -MinAgeMinutes $MinAgeMinutes -Now $now)) { continue }
        $ageMin = [int](($now - ($snapshot | Where-Object { $_.ProcessId -eq $h.Pid } | Select-Object -First 1).CreationDate).TotalMinutes)
        if ($WhatIfOnly) {
            Write-Host "[gc] would kill stale build-slot holder PID $($h.Pid) (slot $($h.Slot), $($h.Mode) in $($h.Worktree), alive ${ageMin}min with no compiler activity)" -ForegroundColor Yellow
        } else {
            Write-Host "[gc] killing stale build-slot holder PID $($h.Pid) (slot $($h.Slot), $($h.Mode) in $($h.Worktree), ${ageMin}min idle)" -ForegroundColor Yellow
            & taskkill /T /F /PID $h.Pid 2>$null | Out-Null
            try { Clear-SlotHolder -Pool 'build' -Slot $h.Slot } catch {}
        }
    }
}
