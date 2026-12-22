<#
  .DESCRIPTION
  Where the per-run temp root of a test run lives, how big it may grow, and how much the run wrote to disk.
  Where a tmpfs exists (Linux outside CI) the root is in RAM, under a per-run cap. Where none exists (CI, Windows)
  it is the ordinary disk temp folder. A run that finds a tmpfs but too little RAM waits, then refuses.
#>

# About three times the 33 MB true peak of a full `-Mode test` run at 4 test threads; a quiet machine runs more at once.
$script:PgTmpCapBytes = 96MB
# Left free for the test processes themselves and everything else on the machine.
$script:PgTmpRamReserveBytes = 4GB
# Under a memory limit (a pane's, or stile run --memory-max) the temp root counts against it, next to the tests.
$script:PgTmpCgroupReserveBytes = 2GB
$script:PgTmpWaitSeconds = 600
# A test run that wrote more than this to disk is reported as a warning.
$script:PgDiskWriteWarnBytes = 2MB
$script:ExitCodeTestTmpRam = 46
$script:ExitCodeTestDiskWrites = 47

function Get-PgTmpCapBytes {
    if ($env:PANGLOSS_TEST_TMP_CAP_MB) { return [long]$env:PANGLOSS_TEST_TMP_CAP_MB * 1MB }
    return [long]$script:PgTmpCapBytes
}

function Format-PgBytes {
    param([long]$Bytes)
    if ($Bytes -ge 1GB) { return ('{0:N2} GB' -f ($Bytes / 1GB)) }
    return ('{0:N1} MB' -f ($Bytes / 1MB))
}

function Get-PgTmpfsDir {
    <# .DESCRIPTION The tmpfs directory to hold temp roots, or $null where this host should keep disk temp (not Linux, CI, no tmpfs). #>
    param(
        [string]$Candidate = $(if ($env:PANGLOSS_TEST_TMPFS) { $env:PANGLOSS_TEST_TMPFS } else { '/dev/shm' }),
        [bool]$Linux = $IsLinux,
        [bool]$Ci = [bool]$env:CI,
        [string[]]$Mounts
    )
    if (-not $Linux -or $Ci) { return $null }
    if (-not (Test-Path -LiteralPath $Candidate -PathType Container)) { return $null }
    if (-not $PSBoundParameters.ContainsKey('Mounts')) { $Mounts = @(Get-Content -LiteralPath '/proc/mounts') }
    $full = [IO.Path]::GetFullPath($Candidate).TrimEnd('/')
    # The mount that holds the candidate is the longest mount point that is a prefix of it.
    $best = ''; $type = ''; $options = ''
    foreach ($line in $Mounts) {
        $f = $line -split ' '
        if ($f.Count -lt 3) { continue }
        $point = $f[1].TrimEnd('/')
        if (($full -eq $point -or $full.StartsWith("$point/")) -and $point.Length -ge $best.Length) { $best = $point; $type = $f[2]; $options = "$($f[3])" }
    }
    # Tests compile and run programs under their temp folder, so a noexec mount cannot hold it.
    if ($type -ne 'tmpfs' -or ($options -split ',') -contains 'noexec') { return $null }
    return $full
}

function Get-PgDirBytes {
    <# .DESCRIPTION Bytes allocated under a directory; 0 when it is gone. #>
    param([Parameter(Mandatory)][string]$Path)
    $line = & du -s --block-size=1 -- $Path 2>$null | Select-Object -Last 1
    if ($line -match '^(\d+)') { return [long]$Matches[1] }
    return [long]0
}

function Get-PgMemoryAvailableBytes {
    foreach ($line in [IO.File]::ReadAllLines('/proc/meminfo')) {
        if ($line -match '^MemAvailable:\s+(\d+) kB') { return [long]$Matches[1] * 1KB }
    }
    return [long]0
}

function Get-PgCgroupDir {
    <# .DESCRIPTION This process's cgroup v2 directory, or $null. #>
    foreach ($line in @(Get-Content -LiteralPath '/proc/self/cgroup' -ErrorAction SilentlyContinue)) {
        if ($line.StartsWith('0::')) { return "/sys/fs/cgroup$($line.Substring(3))".TrimEnd('/') }
    }
    return $null
}

function Get-PgCgroupHeadroom {
    <# .DESCRIPTION Bytes left under the tightest memory.max from -Dir up, counting file cache as free; $null without a limit. #>
    param([string]$Dir = (Get-PgCgroupDir), [string]$Top = '/sys/fs/cgroup')
    $best = $null
    while ($Dir -and $Dir.Length -gt $Top.Length) {
        $max = "$(Get-Content -LiteralPath "$Dir/memory.max" -ErrorAction SilentlyContinue)"
        if ($max -match '^\d+$') {
            $used = [long]"$(Get-Content -LiteralPath "$Dir/memory.current" -ErrorAction SilentlyContinue)"
            foreach ($line in @(Get-Content -LiteralPath "$Dir/memory.stat" -ErrorAction SilentlyContinue)) {
                if ($line -match '^(inactive_file|active_file) (\d+)') { $used -= [long]$Matches[2] }
            }
            $left = [long]$max - $used
            if ($null -eq $best -or $left -lt $best) { $best = $left }
        }
        $Dir = Split-Path -Parent $Dir
    }
    return $best
}

function Get-PgOomKills {
    <# .DESCRIPTION How many processes of this cgroup the kernel has killed for memory; 0 where it cannot be read. #>
    param([string]$Dir = (Get-PgCgroupDir))
    foreach ($line in @(Get-Content -LiteralPath "$Dir/memory.events" -ErrorAction SilentlyContinue)) {
        if ($line -match '^oom_kill (\d+)') { return [long]$Matches[1] }
    }
    return [long]0
}

function Get-PgTmpfsFreeBytes {
    param([Parameter(Mandatory)][string]$Path)
    return [long]([IO.DriveInfo]::new($Path).AvailableFreeSpace)
}

function Test-PgTmpRoom {
    <#
      .DESCRIPTION
      Pure: may one more run take a root of -Cap bytes? Every live run is counted as if it will fill its cap, so
      what it has not written yet is subtracted from both the available RAM and the tmpfs free space.
    #>
    param(
        [Parameter(Mandatory)][long]$Cap,
        [Parameter(Mandatory)][long]$MemAvailable,
        [Parameter(Mandatory)][long]$TmpfsFree,
        [long[]]$LiveRootBytes = @(),
        [long]$Reserve = $script:PgTmpRamReserveBytes,
        # Room left under this process's memory limit; $null when it has none.
        [Nullable[long]]$CgroupHeadroom = $null,
        [long]$CgroupReserve = $script:PgTmpCgroupReserveBytes
    )
    $outstanding = [long]0; $held = [long]0
    foreach ($used in $LiveRootBytes) { $held += $used; $outstanding += [math]::Max([long]0, $Cap - $used) }
    $ok = ($MemAvailable - $outstanding) -ge ($Cap + $Reserve) -and ($TmpfsFree - $outstanding) -ge $Cap
    $detail = "$(Format-PgBytes $MemAvailable) RAM available and $(Format-PgBytes $TmpfsFree) tmpfs free; $($LiveRootBytes.Count) live run(s) hold $(Format-PgBytes $held) and may still take $(Format-PgBytes $outstanding); this run needs a $(Format-PgBytes $Cap) cap plus $(Format-PgBytes $Reserve) reserve"
    if ($null -ne $CgroupHeadroom) {
        $ok = $ok -and $CgroupHeadroom -ge ($Cap + $CgroupReserve)
        $detail += "; this process's memory limit has $(Format-PgBytes $CgroupHeadroom) left and needs the cap plus $(Format-PgBytes $CgroupReserve)"
    }
    return [PSCustomObject]@{ Ok = $ok; Detail = $detail }
}

function Get-PgLiveRootBytes {
    param([Parameter(Mandatory)][string]$Parent)
    foreach ($dir in @(Get-ChildItem -LiteralPath $Parent -Directory -Filter 'pg-run-*' -ErrorAction SilentlyContinue)) {
        if ($dir.Name -match '^pg-run-(\d+)-' -and (Test-Path -LiteralPath "/proc/$($Matches[1])")) { Get-PgDirBytes -Path $dir.FullName }
    }
}

function New-PgTmpfsRoot {
    <#
      .DESCRIPTION
      Waits, at most -WaitSeconds, until there is room for one more capped root in -Parent, then creates it under a
      lock so two runs cannot both take the last of the room. Returns { Root; Detail }; Root is $null on timeout.
    #>
    param(
        [Parameter(Mandatory)][string]$Parent,
        [long]$Cap = (Get-PgTmpCapBytes),
        [int]$WaitSeconds = $(if ($env:PANGLOSS_TEST_TMP_WAIT_SECONDS) { [int]$env:PANGLOSS_TEST_TMP_WAIT_SECONDS } else { $script:PgTmpWaitSeconds }),
        [scriptblock]$Room = { param($p, $c) Test-PgTmpRoom -Cap $c -MemAvailable (Get-PgMemoryAvailableBytes) -TmpfsFree (Get-PgTmpfsFreeBytes $p) -LiveRootBytes @(Get-PgLiveRootBytes -Parent $p) -CgroupHeadroom (Get-PgCgroupHeadroom) }
    )
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $said = $false
    while ($true) {
        $lock = $null
        try { $lock = [IO.File]::Open((Join-Path $Parent 'pg-run.lock'), 'OpenOrCreate', 'ReadWrite', 'None') } catch [IO.IOException] { $lock = $null }
        if ($lock) {
            try {
                Remove-StalePgRunTempRoots -Parent $Parent
                $verdict = & $Room $Parent $Cap
                if ($verdict.Ok) {
                    $root = Join-Path $Parent "pg-run-$PID-$([guid]::NewGuid().ToString('N').Substring(0, 8))"
                    New-Item -ItemType Directory -Force -Path $root | Out-Null
                    return [PSCustomObject]@{ Root = $root; Detail = $verdict.Detail }
                }
            } finally { $lock.Dispose() }
        } else {
            $verdict = [PSCustomObject]@{ Ok = $false; Detail = 'another run holds the temp-root lock' }
        }
        if ($clock.Elapsed.TotalSeconds -ge $WaitSeconds) { return [PSCustomObject]@{ Root = $null; Detail = $verdict.Detail } }
        if (-not $said) {
            Write-Host "[pg] waiting up to ${WaitSeconds}s for RAM for the test temp root: $($verdict.Detail)" -ForegroundColor Yellow
            $said = $true
        }
        Start-Sleep -Milliseconds ([math]::Min(5000, [math]::Max(100, $WaitSeconds * 1000)))
    }
}

function Start-PgTmpCapGuard {
    <#
      .DESCRIPTION
      Watches -Root and, once it holds more than -Cap bytes, stops every process whose TMPDIR is inside it, so the
      run fails instead of eating RAM. Returns the thread job and the shared state Stop-PgTmpCapGuard reads.
    #>
    param([Parameter(Mandatory)][string]$Root, [long]$Cap = (Get-PgTmpCapBytes), [int]$IntervalMs = 500)
    $state = [hashtable]::Synchronized(@{ Stop = $false; Exceeded = $false; Peak = [long]0; Cap = $Cap; Error = $null; Died = $null })
    $job = Start-ThreadJob -ArgumentList $Root, $state, $IntervalMs, $PID -ScriptBlock {
        param($root, $state, $interval, $owner)
        try {
            while ($true) {
                $line = & du -s --block-size=1 -- $root 2>$null | Select-Object -Last 1
                if ($line -match '^(\d+)') {
                    $bytes = [long]$Matches[1]
                    if ($bytes -gt $state.Peak) { $state.Peak = $bytes }
                    if ($bytes -gt $state.Cap) { $state.Exceeded = $true }
                }
                if ($state.Exceeded) {
                    foreach ($proc in [IO.Directory]::GetDirectories('/proc')) {
                        $id = 0
                        if (-not [int]::TryParse([IO.Path]::GetFileName($proc), [ref]$id) -or $id -eq $owner) { continue }
                        try { $environ = [IO.File]::ReadAllText("$proc/environ") } catch { continue }
                        if ("`0$environ".Contains("`0TMPDIR=$root")) { try { [Diagnostics.Process]::GetProcessById($id).Kill() } catch { } }
                    }
                }
                if ($state.Stop) { return }
                Start-Sleep -Milliseconds $interval
            }
        } catch { $state.Error = "$_" }
    }
    return [PSCustomObject]@{ Job = $job; State = $state }
}

function Stop-PgTmpCapGuard {
    <# .DESCRIPTION Takes a last reading and returns the shared state (Peak, Exceeded, Cap, Died); says so when the guard had failed. #>
    param($Guard)
    if (-not $Guard) { return $null }
    # The loop returns only once told to stop, so a job that is already over has failed.
    $early = $Guard.Job.State -notin 'NotStarted', 'Running'
    $Guard.State.Stop = $true
    $done = $Guard.Job | Wait-Job -Timeout 30
    $Guard.State.Died = if ($Guard.State.Error) { $Guard.State.Error } elseif ($early) { "it ended early: $($Guard.Job.State)" } elseif (-not $done) { 'it did not stop' }
    $Guard.Job | Remove-Job -Force
    if ($Guard.State.Died) { Write-Host "[pg] WARNING: the temp-root cap guard failed ($($Guard.State.Died)), so the cap may not have been enforced and the peak may be low." -ForegroundColor Red }
    return $Guard.State
}

function Get-PgCapMessage {
    param([Parameter(Mandatory)][long]$Peak, [Parameter(Mandatory)][long]$Cap)
    return "the test temp root reached $(Format-PgBytes $Peak), over the $(Format-PgBytes $Cap) cap, so the run was stopped. Find the test that writes this much and make it smaller; PANGLOSS_TEST_TMP_CAP_MB raises the cap for one run."
}

function Resolve-PgTestExitCode {
    <# .DESCRIPTION Pure: a passed cap overrides any exit code; under -Strict, test processes over the disk limit fail a run that passed. #>
    param([int]$Code, $CapState, $Writes, [bool]$Strict)
    if ($CapState -and $CapState.Exceeded) { return $script:ExitCodeTestTmpRam }
    if ($Strict -and $Code -eq 0 -and $Writes -and $Writes.Total -gt $script:PgDiskWriteWarnBytes) { return $script:ExitCodeTestDiskWrites }
    return $Code
}

function Get-PgWriteBytes {
    <# .DESCRIPTION Bytes this process and its reaped children have sent toward block storage; tmpfs writes are not counted. $null off Linux. #>
    param([string]$IoFile = "/proc/$PID/io")
    if (-not (Test-Path -LiteralPath $IoFile)) { return $null }
    foreach ($line in [IO.File]::ReadAllLines($IoFile)) {
        if ($line -match '^write_bytes:\s+(\d+)') { return [long]$Matches[1] }
    }
    return $null
}

function Start-PgTestWriteLog {
    <#
      .DESCRIPTION
      Makes cargo run each test binary through test-write-runner.sh, logging to a file under -Root (in RAM). Returns
      the state Stop-PgTestWriteLog restores, or $null when the host already has a target runner.
    #>
    param([Parameter(Mandatory)][string]$Root)
    $arch = [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture
    $cpu = if ($arch -eq 'Arm64') { 'AARCH64' } else { 'X86_64' }
    $name = "CARGO_TARGET_${cpu}_UNKNOWN_LINUX_GNU_RUNNER"
    if ([Environment]::GetEnvironmentVariable($name)) { return $null }
    $log = Join-Path $Root 'test-writes.tsv'
    [Environment]::SetEnvironmentVariable($name, (Join-Path $PSScriptRoot 'test-write-runner.sh'))
    $env:PANGLOSS_TEST_WRITE_LOG = $log
    return [PSCustomObject]@{ Variable = $name; Log = $log }
}

function Get-PgTestWriteSummary {
    <# .DESCRIPTION Pure: the total of the runner's log and its five largest writers. Cargo's own compiling is not in it. #>
    param([string[]]$Lines)
    $total = [long]0
    $rows = [Collections.Generic.List[object]]::new()
    foreach ($line in $Lines) {
        $bytes, $test = $line -split "`t", 2
        if ($bytes -notmatch '^\d+$') { continue }
        $total += [long]$bytes
        if ([long]$bytes -gt 0) { $rows.Add([PSCustomObject]@{ Bytes = [long]$bytes; Test = $test }) }
    }
    return [PSCustomObject]@{ Total = $total; Top = @($rows | Sort-Object Bytes -Descending | Select-Object -First 5) }
}

function Stop-PgTestWriteLog {
    <# .DESCRIPTION Removes the runner from the environment and returns the summary, or $null. #>
    param($State)
    if (-not $State) { return $null }
    [Environment]::SetEnvironmentVariable($State.Variable, $null)
    Remove-Item Env:PANGLOSS_TEST_WRITE_LOG -ErrorAction SilentlyContinue
    if (-not (Test-Path -LiteralPath $State.Log)) { return $null }
    return Get-PgTestWriteSummary -Lines ([IO.File]::ReadAllLines($State.Log))
}
