# Process measurement and Linux memory-cap detection. Dot-sourced by compare-hermitcrab.ps1 and compare-hermitcrab.tests.ps1.

if ($IsWindows -and -not ('BenchNative' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class BenchNative {
    [DllImport("kernel32.dll")] public static extern bool GetSystemTimes(out long idle, out long kernel, out long user);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern IntPtr CreateJobObject(IntPtr attrs, string name);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool SetInformationJobObject(IntPtr job, int cls, IntPtr info, int len);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [StructLayout(LayoutKind.Sequential)] struct BASIC { public long PerProcessUserTimeLimit, PerJobUserTimeLimit; public uint LimitFlags; public UIntPtr MinWs, MaxWs; public uint ActiveProcessLimit; public UIntPtr Affinity; public uint PriorityClass, SchedulingClass; }
    [StructLayout(LayoutKind.Sequential)] struct IOC { public ulong a, b, c, d, e, f; }
    [StructLayout(LayoutKind.Sequential)] struct EXTENDED { public BASIC Basic; public IOC Io; public UIntPtr ProcessMemoryLimit, JobMemoryLimit, PeakProcessMemoryUsed, PeakJobMemoryUsed; }
    [StructLayout(LayoutKind.Sequential)] struct PMC { public uint cb, PageFaultCount; public UIntPtr PeakWorkingSetSize, WorkingSetSize, a, b, c, d, e, f; }
    [DllImport("psapi.dll")] static extern bool GetProcessMemoryInfo(IntPtr process, out PMC counters, uint cb);
    // Peak working set of a process, still readable through its handle after it exited; 0 when the call fails.
    public static ulong PeakWorkingSet(IntPtr processHandle) { PMC c; return GetProcessMemoryInfo(processHandle, out c, (uint)Marshal.SizeOf(typeof(PMC))) ? c.PeakWorkingSetSize.ToUInt64() : 0UL; }
    // JOB_OBJECT_LIMIT_JOB_MEMORY (0x200): a commit limit for the whole job; the process dies or fails allocations at the cap.
    // Returns null on success, else a description of the failing call with its Win32 error.
    public static string Cap(IntPtr processHandle, ulong bytes) {
        IntPtr job = CreateJobObject(IntPtr.Zero, null);
        if (job == IntPtr.Zero) return "CreateJobObject failed, Win32 error " + Marshal.GetLastWin32Error();
        var info = new EXTENDED();
        info.Basic.LimitFlags = 0x200;
        info.JobMemoryLimit = new UIntPtr(bytes);
        int len = Marshal.SizeOf(typeof(EXTENDED));
        IntPtr buf = Marshal.AllocHGlobal(len);
        try { Marshal.StructureToPtr(info, buf, false); if (!SetInformationJobObject(job, 9, buf, len)) return "SetInformationJobObject failed, Win32 error " + Marshal.GetLastWin32Error(); }
        finally { Marshal.FreeHGlobal(buf); }
        return AssignProcessToJobObject(job, processHandle) ? null : "AssignProcessToJobObject failed, Win32 error " + Marshal.GetLastWin32Error();
    }
}
'@
}

function Get-CpuList([int]$count) {
    if ($IsWindows) {
        $mask = [int64][System.Diagnostics.Process]::GetCurrentProcess().ProcessorAffinity
        $ids = 0..62 | Where-Object { ($mask -shr $_) -band 1 }
    } else {
        $line = (Get-Content /proc/self/status | Where-Object { $_ -like 'Cpus_allowed_list:*' }) -replace '^Cpus_allowed_list:\s*', ''
        $ids = foreach ($part in $line.Split(',')) {
            if ($part -match '^(\d+)-(\d+)$') { [int]$Matches[1]..[int]$Matches[2] } else { [int]$part }
        }
    }
    @($ids | Select-Object -First $count)
}

function Get-SystemBusySeconds {
    if ($IsWindows) {
        $idle = 0L; $kernel = 0L; $user = 0L
        [void][BenchNative]::GetSystemTimes([ref]$idle, [ref]$kernel, [ref]$user)
        return ($kernel + $user - $idle) / 1e7
    }
    $f = (Get-Content /proc/stat -TotalCount 1) -split '\s+'
    # user nice system idle iowait irq softirq steal, in USER_HZ (100) ticks
    $busy = [double]$f[1] + [double]$f[2] + [double]$f[3] + [double]$f[6] + [double]$f[7] + [double]$f[8]
    $busy / 100.0
}

function Get-ForeignCores([double]$windowSeconds) {
    # Cores kept busy by everything except this script's own child: system busy time minus nothing of ours (idle window).
    $a = Get-SystemBusySeconds; $t = [Diagnostics.Stopwatch]::StartNew()
    Start-Sleep -Milliseconds ([int]($windowSeconds * 1000))
    $b = Get-SystemBusySeconds
    [math]::Max(0, ($b - $a) / $t.Elapsed.TotalSeconds)
}

function Find-OuterMemoryCgroup {
    # Detects when the current process already runs inside a cgroup v2 whose memory.max <= CapBytes and memory.swap.max == 0.
    param(
        [Parameter(Mandatory)][int64]$CapBytes,
        [string]$ProcCgroupPath = '/proc/self/cgroup',
        [string]$CgroupRoot = '/sys/fs/cgroup'
    )
    if (-not (Test-Path -LiteralPath $ProcCgroupPath)) { return $null }
    $line = Get-Content -LiteralPath $ProcCgroupPath -ErrorAction SilentlyContinue | Where-Object { $_ -match '^0::(.+)$' } | Select-Object -First 1
    if (-not $line -or $line -notmatch '^0::(.+)$') { return $null }
    $rel = $Matches[1].Trim().TrimStart('/')
    $rootFull = [IO.Path]::GetFullPath($CgroupRoot).TrimEnd([IO.Path]::DirectorySeparatorChar, [IO.Path]::AltDirectorySeparatorChar)
    $cur = if ($rel) { Join-Path $rootFull $rel } else { $rootFull }
    while ($cur) {
        $maxFile = Join-Path $cur 'memory.max'
        $swapFile = Join-Path $cur 'memory.swap.max'
        if ((Test-Path -LiteralPath $maxFile) -and (Test-Path -LiteralPath $swapFile)) {
            $maxText = Get-Content -LiteralPath $maxFile -TotalCount 1 -ErrorAction SilentlyContinue
            $swapText = Get-Content -LiteralPath $swapFile -TotalCount 1 -ErrorAction SilentlyContinue
            [int64]$maxBytes = 0
            [int64]$swapBytes = -1
            if ([int64]::TryParse("$maxText".Trim(), [ref]$maxBytes) -and $maxBytes -gt 0 -and $maxBytes -le $CapBytes -and
                [int64]::TryParse("$swapText".Trim(), [ref]$swapBytes) -and $swapBytes -eq 0) {
                return [pscustomobject]@{
                    Dir = $cur
                    MemoryMaxBytes = $maxBytes
                    MemorySwapMaxBytes = $swapBytes
                    EventsFile = (Join-Path $cur 'memory.events')
                }
            }
        }
        if ([IO.Path]::GetFullPath($cur).TrimEnd([IO.Path]::DirectorySeparatorChar, [IO.Path]::AltDirectorySeparatorChar) -eq $rootFull) { break }
        $parent = Split-Path -Parent $cur
        if (-not $parent -or $parent -eq $cur) { break }
        $cur = $parent
    }
    $null
}

function Get-CgroupOomKills {
    param([string]$EventsPath)
    if (-not $EventsPath -or -not (Test-Path -LiteralPath $EventsPath)) { return 0 }
    $ev = Get-Content -LiteralPath $EventsPath -ErrorAction SilentlyContinue | Where-Object { $_ -like 'oom_kill *' } | Select-Object -First 1
    if ($ev -and $ev -match '^oom_kill\s+(\d+)') { return [int]$Matches[1] }
    0
}

function Resolve-LinuxCapMethod {
    param(
        [Parameter(Mandatory)][int64]$CapBytes,
        [string]$ProcCgroupPath = '/proc/self/cgroup',
        [string]$CgroupRoot = '/sys/fs/cgroup'
    )
    $outer = Find-OuterMemoryCgroup -CapBytes $CapBytes -ProcCgroupPath $ProcCgroupPath -CgroupRoot $CgroupRoot
    if ($null -ne $outer) {
        return [pscustomobject]@{
            Method = 'outer cgroup (MemoryMax + MemorySwapMax=0)'
            OuterCgroup = $outer
        }
    }
    $method = 'none (stile not on PATH: the cap is NOT enforced)'
    if (Get-Command stile -ErrorAction SilentlyContinue) {
        & stile run --class background --memory-max 1G -- true 2>$null
        if ($LASTEXITCODE -eq 0) { $method = 'stile run --class background --memory-max' }
    }
    [pscustomobject]@{
        Method = $method
        OuterCgroup = $null
    }
}

function Get-ReapedChildCpuMs {
    # Linux: user + system time of every child this process has waited for (with their waited-for descendants), from
    # /proc/self/stat cutime and cstime in USER_HZ (100) ticks. Process.TotalProcessorTime cannot be read after exit.
    $stat = [IO.File]::ReadAllText('/proc/self/stat')
    $f = $stat.Substring($stat.LastIndexOf(')') + 2).Split(' ')
    10.0 * ([double]$f[13] + [double]$f[14])
}

function Invoke-Measured {
    param(
        [Parameter(Mandatory)][string]$Exe,
        [Parameter(Mandatory)][AllowEmptyCollection()][string[]]$Arguments,
        [Parameter(Mandatory)][string]$StdoutFile,
        [Parameter(Mandatory)][string]$StderrFile,
        [Parameter(Mandatory)][int]$KillAfterMs,
        [hashtable]$Environment = @{},
        [int]$Cpus = 1,
        [double]$MemoryCapGB = 4,
        [string]$CapMethod = '',
        [string]$OuterCgroupEvents = '',
        [double]$ContestedCores = 1.0,
        [double]$IdleSampleSeconds = 2.0,
        [int]$PollIntervalMs = 25,
        [int]$SampleIntervalMs = 250
    )
    $capBytes = [int64]($MemoryCapGB * 1GB)
    $cpuList = Get-CpuList $Cpus
    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    if ($IsWindows) {
        $psi.FileName = $Exe
        foreach ($a in $Arguments) { $psi.ArgumentList.Add($a) }
    } elseif ($CapMethod -like 'stile run*') {
        $psi.FileName = 'stile'
        foreach ($a in @('run', '--class', 'background', '--memory-max', "$([int]($MemoryCapGB * 1024))M", '--', 'taskset', '-c', ($cpuList -join ','), $Exe) + $Arguments) { $psi.ArgumentList.Add($a) }
    } else {
        $psi.FileName = 'taskset'
        foreach ($a in @('-c', ($cpuList -join ','), $Exe) + $Arguments) { $psi.ArgumentList.Add($a) }
    }
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    foreach ($k in $Environment.Keys) { $psi.Environment[$k] = [string]$Environment[$k] }

    $before = if ($IdleSampleSeconds -gt 0) { Get-ForeignCores $IdleSampleSeconds } else { 0.0 }
    $loadBefore = $before
    $cgEvents = if (-not $IsWindows -and $OuterCgroupEvents) { $OuterCgroupEvents } else { $null }
    $oomKillBase = if ($cgEvents) { Get-CgroupOomKills $cgEvents } else { 0 }
    $outStream = [IO.File]::Create($StdoutFile); $errStream = [IO.File]::Create($StderrFile)
    $reapedBefore = if ($IsWindows) { 0.0 } else { Get-ReapedChildCpuMs }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $p = [System.Diagnostics.Process]::Start($psi)
    $copyOut = $p.StandardOutput.BaseStream.CopyToAsync($outStream)
    $copyErr = $p.StandardError.BaseStream.CopyToAsync($errStream)
    $setupErrors = [System.Collections.Generic.List[string]]::new()
    if ($IsWindows) {
        try { $p.ProcessorAffinity = [IntPtr]([int64](($cpuList | ForEach-Object { 1L -shl $_ } | Measure-Object -Sum).Sum)) }
        catch { $setupErrors.Add("CPU affinity not enforced: $($_.Exception.Message)") }
        $capError = [BenchNative]::Cap($p.Handle, [uint64]$capBytes)
        if ($capError) { $setupErrors.Add("memory cap not enforced: $capError") }
    }
    $samples = [System.Collections.Generic.List[double]]::new()
    $foreignSamples = [System.Collections.Generic.List[double]]::new()
    $peakKb = 0.0
    $oomKills = 0
    $stoppedByUs = $false
    $lastSys = Get-SystemBusySeconds; $lastOurs = 0.0; $lastTick = $clock.Elapsed.TotalSeconds
    $lastSampleMs = 0L
    while (-not $p.HasExited) {
        [int64]$remaining = [int64]$KillAfterMs - $clock.ElapsedMilliseconds
        if ($remaining -le 0) {
            $stoppedByUs = $true
            try { $p.Kill($true) } catch { }
            break
        }
        $stepMs = [int][math]::Max(1L, [math]::Min([int64]$PollIntervalMs, $remaining))
        if ($p.WaitForExit($stepMs)) { break }
        $elapsedMs = $clock.ElapsedMilliseconds
        if ($elapsedMs -ge $KillAfterMs -and -not $p.HasExited) {
            $stoppedByUs = $true
            try { $p.Kill($true) } catch { }
            break
        }
        if ($elapsedMs - $lastSampleMs -lt $SampleIntervalMs) { continue }
        $lastSampleMs = $elapsedMs
        try {
            $kb = $null
            if ($IsWindows) { $p.Refresh(); $kb = $p.WorkingSet64 / 1KB; $peakKb = [math]::Max($peakKb, $p.PeakWorkingSet64 / 1KB) }
            else {
                if (-not $cgEvents) {
                    $cg = (Get-Content "/proc/$($p.Id)/cgroup" -ErrorAction SilentlyContinue | Select-Object -First 1) -replace '^0::', ''
                    if ($cg -like '*.scope') { $cgEvents = "/sys/fs/cgroup$cg/memory.events" }
                }
                if ($cgEvents) {
                    $delta = (Get-CgroupOomKills $cgEvents) - $oomKillBase
                    if ($delta -gt $oomKills) { $oomKills = $delta }
                }
                $status = Get-Content "/proc/$($p.Id)/status" -ErrorAction Stop
                $rss = $status | Where-Object { $_ -like 'VmRSS:*' }; $hwm = $status | Where-Object { $_ -like 'VmHWM:*' }
                if ($rss) { $kb = [double]($rss -replace '[^\d]', '') }
                if ($hwm) { $peakKb = [math]::Max($peakKb, [double]($hwm -replace '[^\d]', '')) }
            }
            if ($null -ne $kb) { $samples.Add($kb); $peakKb = [math]::Max($peakKb, $kb) }
            $now = $clock.Elapsed.TotalSeconds
            if ($now - $lastTick -ge 1.0) {
                $sys = Get-SystemBusySeconds; $ours = $p.TotalProcessorTime.TotalSeconds
                $foreignSamples.Add([math]::Max(0, (($sys - $lastSys) - ($ours - $lastOurs)) / ($now - $lastTick)))
                $lastSys = $sys; $lastOurs = $ours; $lastTick = $now
            }
        } catch { }
    }
    $p.WaitForExit()
    $wallMs = $clock.ElapsedMilliseconds
    $exit = $p.ExitCode
    $cpuMs = if ($IsWindows) { $p.TotalProcessorTime.TotalMilliseconds } else { (Get-ReapedChildCpuMs) - $reapedBefore }
    if (-not $IsWindows -and $cgEvents) {
        $delta = (Get-CgroupOomKills $cgEvents) - $oomKillBase
        if ($delta -gt $oomKills) { $oomKills = $delta }
    }
    # A process shorter than the 250 ms sampling interval leaves no sample; Windows still reports its peak.
    if ($IsWindows) { $peakKb = [math]::Max($peakKb, [BenchNative]::PeakWorkingSet($p.Handle) / 1KB) }
    $copyOut.Wait(); $copyErr.Wait(); $outStream.Dispose(); $errStream.Dispose()

    $avgMb = if ($samples.Count) { ($samples | Measure-Object -Average).Average / 1024 } else { 0 }
    $peakMb = $peakKb / 1024
    $hitCap = $false
    if (-not $stoppedByUs) {
        if ($IsWindows) { $hitCap = ($exit -ne 0) -and ($peakMb -ge 0.85 * $MemoryCapGB * 1024) }
        else { $hitCap = ($exit -eq 137) -or ($exit -eq -9) -or ($oomKills -gt 0) }
    }
    # Contested: other processes' busy cores rose by more than -ContestedCores, in the run's mean or in any 5 s window.
    $loadAfter = if ($foreignSamples.Count) { ($foreignSamples | Select-Object -Last 5 | Measure-Object -Average).Average } else { $loadBefore }
    $worst = $loadAfter
    for ($i = 0; $i + 5 -le $foreignSamples.Count; $i++) {
        $m = ($foreignSamples.GetRange($i, 5) | Measure-Object -Average).Average
        if ($m -gt $worst) { $worst = $m }
    }
    [pscustomobject]@{
        WallMs = $wallMs; CpuMs = $cpuMs; ExitCode = $exit; StoppedAtLimit = $stoppedByUs; OomKills = $oomKills; AvgMb = $avgMb; PeakMb = $peakMb; HitCap = $hitCap
        LoadBefore = $loadBefore; LoadAfter = $loadAfter; Contested = ($worst -gt $loadBefore + $ContestedCores); SetupErrors = @($setupErrors)
    }
}

function Get-ReleaseAssetSha256 {
    <# .DESCRIPTION The lowercase SHA-256 GitHub records for one asset of a release (the releases API object); throws when there is none. #>
    param([Parameter(Mandatory)]$Release, [Parameter(Mandatory)][string]$Name)
    $asset = @($Release.assets | Where-Object { $_.name -ceq $Name })
    if ($asset.Count -ne 1 -or "$($asset[0].digest)" -notmatch '^sha256:[0-9a-f]{64}$') {
        throw "PanGloss release $($Release.tag_name) has no asset $Name with a sha256 digest."
    }
    return $asset[0].digest.Substring(7)
}
