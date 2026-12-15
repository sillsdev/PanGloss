#!/usr/bin/env pwsh
#Requires -Version 7
<#
.SYNOPSIS
  Times a published SIL.Machine HermitCrab (NuGet) or XAmple against a published PanGloss release, in wall-clock time.

.DESCRIPTION
  Per grammar: the comparator first (HermitCrab or XAmple, never both), then PanGloss on all words, then, when the
  comparator did not finish inside -TimeLimit, a "matched" PanGloss row on exactly the words the comparator attempted.
  Only the matched row feeds an "at least N x" figure. Both engines run on the same CPU set under the same memory cap.
  Details, row fields and the grammar-list format: tools/bench/README.md.

.EXAMPLE
  pwsh tools/bench/compare-hermitcrab.ps1 -Grammars grammars.json -PanGlossVersion v0.39.32 -OutDir out/bench

.PARAMETER Grammars
  CSV or JSON list: name, project, words, comparator (auto|hermitcrab|xample, default auto). Relative paths resolve
  against the list file. project is a FieldWorks .fwdata or a HermitCrab XML (.xml).
.PARAMETER MachineVersion
  SIL.Machine.Morphology.HermitCrab NuGet version (default 3.9.8, the newest that hc-runner compiles against), or 'latest' (newest stable).
.PARAMETER PanGlossVersion
  A published PanGloss release tag (v0.39.32), or 'latest'.
.PARAMETER TimeLimit
  Per engine run, wall clock, from process start: 90s, 20m, 2h or a timespan. Default 20m.
.PARAMETER Cpus
  CPUs for both engines (default: all). HermitCrab gets it as both word concurrency and per-word parallelism.
.PARAMETER MemoryCapGB
  Memory cap per engine run (default 4).
.PARAMETER MaxWords
  Use only the first N words of each word file (0 = all).
.PARAMETER MaxLoad
  Linux: start only when the 1-minute load average is at or below this (default max(1, 10% of the CPUs)).
.PARAMETER MaxForeignCores
  Start each run only when other processes keep at most this many cores busy (default 0.5).
.PARAMETER ContestedCores
  A row is contested when other processes' busy cores rose by more than this during it (default 1.0).
.PARAMETER WaitMinutes
  Give up waiting for an unloaded machine after this long (default 720).
.PARAMETER HcProjectDll
  HcProject.dll built from fieldworks-parser-conformance tools/hc-project (Linux): projects a .fwdata to HermitCrab XML.
.PARAMETER XampleProjector
  XampleProjector.exe (tools/xample-projector, Windows): projects a .fwdata to HermitCrab XML and runs the real XAmple.
.PARAMETER PredictOnly
  Print the predicted maximum total time and stop.
.PARAMETER PanGlossOnly
  Run only PanGloss. Machine's result is not re-measured: it is read from the stored baseline (-Baseline) and joined with the
  PanGloss run on the words Machine attempted. Refuses when the grammar file, the word list or -MachineVersion is not the one
  the baseline was measured on. Not with -MaxWords or an XAmple comparator.
.PARAMETER Baseline
  The stored Machine baseline folder (default tools/bench/baseline); written by export-baseline.ps1.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Grammars,
    [string]$MachineVersion = '3.9.8',
    [string]$PanGlossVersion = 'latest',
    [string]$TimeLimit = '20m',
    [int]$Cpus = 0,
    [double]$MemoryCapGB = 4,
    [Parameter(Mandatory)][string]$OutDir,
    [int]$MaxWords = 0,
    [double]$MaxLoad = -1,
    [double]$MaxForeignCores = 0.5,
    [double]$ContestedCores = 1.0,
    [int]$WaitMinutes = 720,
    [string]$HcProjectDll,
    [string]$XampleProjector,
    [switch]$PanGlossOnly,
    [string]$Baseline = (Join-Path $PSScriptRoot 'baseline'),
    [switch]$PredictOnly
)
Set-StrictMode -Version 3
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'claim.ps1')
. (Join-Path $PSScriptRoot 'baseline.ps1')
$inv = [Globalization.CultureInfo]::InvariantCulture
$onWindows = $IsWindows

# ---------------------------------------------------------------- helpers
function ConvertTo-Limit([string]$text) {
    if ($text -match '^(\d+(?:\.\d+)?)(ms|s|m|h)$') {
        $n = [double]::Parse($Matches[1], $inv)
        switch ($Matches[2]) { 'ms' { return [timespan]::FromMilliseconds($n) } 's' { return [timespan]::FromSeconds($n) } 'm' { return [timespan]::FromMinutes($n) } 'h' { return [timespan]::FromHours($n) } }
    }
    $span = [timespan]::Zero
    if ([timespan]::TryParse($text, $inv, [ref]$span)) { return $span }
    throw "-TimeLimit '$text' is not a duration (use 90s, 20m, 2h or hh:mm:ss)."
}

function Format-Duration([double]$ms) {
    $s = [math]::Round($ms / 1000)
    '{0}h{1:00}m' -f [math]::Floor($s / 3600), [math]::Floor(($s % 3600) / 60)
}

function Get-CpuList([int]$count) {
    if ($onWindows) {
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
    if ($onWindows) {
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

function Get-LoadAverage {
    if ($onWindows) { return $null }
    [double]((Get-Content /proc/loadavg -TotalCount 1) -split ' ')[0]
}

function Wait-Unloaded([string]$why) {
    $deadline = [datetime]::UtcNow.AddMinutes($WaitMinutes)
    while ($true) {
        $load = Get-LoadAverage
        $foreign = Get-ForeignCores 3
        $loadOk = ($null -eq $load) -or ($first -eq $false) -or ($load -le $script:MaxLoadEffective)
        if ($loadOk -and $foreign -le $MaxForeignCores) { return @{ foreign = $foreign; load = $load } }
        if ([datetime]::UtcNow -gt $deadline) { throw "Machine still loaded after $WaitMinutes minutes ($why): load average $load, other processes keep $([math]::Round($foreign,2)) cores busy." }
        Write-Host ("waiting for an unloaded machine ({0}): load average {1}, other cores busy {2:N2}" -f $why, $load, $foreign)
        Start-Sleep -Seconds 30
    }
}

function Get-MachineDescription {
    if ($onWindows) {
        $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
        $ram = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB, 1)
        $cores = ($cpu.NumberOfCores | Measure-Object -Sum).Sum
        return "$($cpu.Name.Trim()), $cores cores / $($cpu.NumberOfLogicalProcessors) threads, $ram GB RAM, $([System.Runtime.InteropServices.RuntimeInformation]::OSDescription)"
    }
    $model = ((Get-Content /proc/cpuinfo | Where-Object { $_ -like 'model name*' } | Select-Object -First 1) -split ':', 2)[1].Trim()
    $threads = [Environment]::ProcessorCount
    $kb = [double]((Get-Content /proc/meminfo -TotalCount 1) -replace '[^\d]', '')
    "$model, $threads threads, $([math]::Round($kb / 1MB, 1)) GB RAM, $([System.Runtime.InteropServices.RuntimeInformation]::OSDescription)"
}

function Read-WordsFile([string]$path) {
    @([IO.File]::ReadAllLines($path, [Text.UTF8Encoding]::new($false)) | ForEach-Object { $_.Trim() } | Where-Object { $_.Length -gt 0 })
}

function Set-ParseTime($row, $loadMs) {
    # parse_ms is the wall time minus grammar/project load; it stays empty when the engine reported no load time.
    if ($null -eq $loadMs) { return }
    $row.load_ms = [int64][math]::Round([double]$loadMs)
    $row.parse_ms = [math]::Max(0, [int64]$row.wall_ms - $row.load_ms)
}

function Read-LoadTime([string]$stderrFile) {
    # PanGloss and XampleProjector print 'LOADTIME ... total_ms=N' on stderr once the grammar is loaded.
    $hit = Select-String -LiteralPath $stderrFile -Pattern '^LOADTIME\t.*\btotal_ms=([\d.]+)' | Select-Object -First 1
    if ($hit) { [double]::Parse($hit.Matches[0].Groups[1].Value, $inv) }
}

function Get-ActiveParser([string]$fwdata) {
    # FieldWorks stores ParserParameters as escaped XML; an absent <ActiveParser> means XAmple (as PanGloss reads it).
    $take = $false
    foreach ($line in [IO.File]::ReadLines($fwdata)) {
        if ($line -match '<ParserParameters>') { $take = $true; continue }
        if ($take) {
            $xml = [System.Net.WebUtility]::HtmlDecode($line)
            if ($xml -match '<ActiveParser>\s*(HC|XAmple)\s*</ActiveParser>') { return $Matches[1] }
            return 'XAmple'
        }
    }
    'XAmple'
}

# ---------------------------------------------------------------- native helpers (Windows Job Object, system times)
if ($onWindows) {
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

# ---------------------------------------------------------------- measured process
function Invoke-Measured {
    param(
        [Parameter(Mandatory)][string]$Exe,
        [Parameter(Mandatory)][string[]]$Arguments,
        [Parameter(Mandatory)][string]$StdoutFile,
        [Parameter(Mandatory)][string]$StderrFile,
        [Parameter(Mandatory)][int]$KillAfterMs,
        [hashtable]$Environment = @{}
    )
    $capBytes = [int64]($MemoryCapGB * 1GB)
    $cpuList = Get-CpuList $script:CpusEffective
    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    if ($onWindows) {
        $psi.FileName = $Exe
        foreach ($a in $Arguments) { $psi.ArgumentList.Add($a) }
    } elseif ($script:CapMethod -like 'systemd-run*') {
        $psi.FileName = 'systemd-run'
        foreach ($a in @('--user', '--scope', '--quiet', '-p', "MemoryMax=$capBytes", '-p', 'MemorySwapMax=0', '--', 'taskset', '-c', ($cpuList -join ','), $Exe) + $Arguments) { $psi.ArgumentList.Add($a) }
    } else {
        $psi.FileName = 'taskset'
        foreach ($a in @('-c', ($cpuList -join ','), $Exe) + $Arguments) { $psi.ArgumentList.Add($a) }
    }
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    foreach ($k in $Environment.Keys) { $psi.Environment[$k] = [string]$Environment[$k] }

    $before = Get-ForeignCores 2
    $loadBefore = $before
    $outStream = [IO.File]::Create($StdoutFile); $errStream = [IO.File]::Create($StderrFile)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $p = [System.Diagnostics.Process]::Start($psi)
    $copyOut = $p.StandardOutput.BaseStream.CopyToAsync($outStream)
    $copyErr = $p.StandardError.BaseStream.CopyToAsync($errStream)
    $setupErrors = [System.Collections.Generic.List[string]]::new()
    if ($onWindows) {
        try { $p.ProcessorAffinity = [IntPtr]([int64](($cpuList | ForEach-Object { 1L -shl $_ } | Measure-Object -Sum).Sum)) }
        catch { $setupErrors.Add("CPU affinity not enforced: $($_.Exception.Message)") }
        $capError = [BenchNative]::Cap($p.Handle, [uint64]$capBytes)
        if ($capError) { $setupErrors.Add("memory cap not enforced: $capError") }
    }
    $samples = [System.Collections.Generic.List[double]]::new()
    $foreignSamples = [System.Collections.Generic.List[double]]::new()
    $peakKb = 0.0
    $oomKills = 0
    $cgEvents = $null
    $stoppedByUs = $false
    $lastSys = Get-SystemBusySeconds; $lastOurs = 0.0; $lastTick = $clock.Elapsed.TotalSeconds
    while (-not $p.HasExited) {
        Start-Sleep -Milliseconds 250
        try {
            if ($onWindows) { $p.Refresh(); $kb = $p.WorkingSet64 / 1KB; $peakKb = [math]::Max($peakKb, $p.PeakWorkingSet64 / 1KB) }
            else {
                if (-not $cgEvents) {
                    $cg = (Get-Content "/proc/$($p.Id)/cgroup" -ErrorAction SilentlyContinue | Select-Object -First 1) -replace '^0::', ''
                    if ($cg -like '*.scope') { $cgEvents = "/sys/fs/cgroup$cg/memory.events" }
                }
                if ($cgEvents -and (Test-Path $cgEvents)) {
                    $ev = Get-Content $cgEvents -ErrorAction SilentlyContinue | Where-Object { $_ -like 'oom_kill *' }
                    if ($ev) { $oomKills = [math]::Max($oomKills, [int]($ev -replace '\D', '')) }
                }
                $status = Get-Content "/proc/$($p.Id)/status" -ErrorAction Stop
                $rss = $status | Where-Object { $_ -like 'VmRSS:*' }; $hwm = $status | Where-Object { $_ -like 'VmHWM:*' }
                $kb = if ($rss) { [double]($rss -replace '[^\d]', '') } else { 0.0 }
                if ($hwm) { $peakKb = [math]::Max($peakKb, [double]($hwm -replace '[^\d]', '')) }
            }
            $samples.Add($kb); $peakKb = [math]::Max($peakKb, $kb)
            $now = $clock.Elapsed.TotalSeconds
            if ($now - $lastTick -ge 1.0) {
                $sys = Get-SystemBusySeconds; $ours = $p.TotalProcessorTime.TotalSeconds
                $foreignSamples.Add([math]::Max(0, (($sys - $lastSys) - ($ours - $lastOurs)) / ($now - $lastTick)))
                $lastSys = $sys; $lastOurs = $ours; $lastTick = $now
            }
        } catch { }
        if ($clock.ElapsedMilliseconds -ge $KillAfterMs -and -not $p.HasExited) {
            $stoppedByUs = $true
            try { $p.Kill($true) } catch { }
            break
        }
    }
    $p.WaitForExit()
    $wallMs = $clock.ElapsedMilliseconds
    $exit = $p.ExitCode
    # A process shorter than the 250 ms sampling interval leaves no sample; Windows still reports its peak.
    if ($onWindows) { $peakKb = [math]::Max($peakKb, [BenchNative]::PeakWorkingSet($p.Handle) / 1KB) }
    $copyOut.Wait(); $copyErr.Wait(); $outStream.Dispose(); $errStream.Dispose()

    $avgMb = if ($samples.Count) { ($samples | Measure-Object -Average).Average / 1024 } else { 0 }
    $peakMb = $peakKb / 1024
    $hitCap = $false
    if (-not $stoppedByUs) {
        if ($onWindows) { $hitCap = ($exit -ne 0) -and ($peakMb -ge 0.85 * $MemoryCapGB * 1024) }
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
        WallMs = $wallMs; ExitCode = $exit; StoppedAtLimit = $stoppedByUs; OomKills = $oomKills; AvgMb = $avgMb; PeakMb = $peakMb; HitCap = $hitCap
        LoadBefore = $loadBefore; LoadAfter = $loadAfter; Contested = ($worst -gt $loadBefore + $ContestedCores); SetupErrors = @($setupErrors)
    }
}

# ---------------------------------------------------------------- setup
$limit = ConvertTo-Limit $TimeLimit
$limitMs = [int64]$limit.TotalMilliseconds
$script:CpusEffective = if ($Cpus -gt 0) { $Cpus } else { (Get-CpuList 4096).Count }
$script:MaxLoadEffective = if ($MaxLoad -ge 0) { $MaxLoad } else { [math]::Max(1.0, 0.1 * $script:CpusEffective) }
$first = $true

$listPath = (Resolve-Path -LiteralPath $Grammars).Path
$listDir = Split-Path -Parent $listPath
$entries = if ($listPath -like '*.json') { @(Get-Content -Raw $listPath | ConvertFrom-Json) } else { @(Import-Csv $listPath) }
$grammarList = foreach ($e in $entries) {
    foreach ($field in 'name', 'project', 'words') { if (-not $e.$field) { throw "Grammar list row without '$field': $($e | ConvertTo-Json -Compress)" } }
    $comparator = if ($e.PSObject.Properties['comparator'] -and $e.comparator) { ([string]$e.comparator).ToLowerInvariant() } else { 'auto' }
    if ($comparator -notin 'auto', 'hermitcrab', 'xample') { throw "Grammar '$($e.name)': comparator must be auto, hermitcrab or xample, not '$comparator'." }
    $resolve = { param($p) if ([IO.Path]::IsPathRooted($p)) { $p } else { Join-Path $listDir $p } }
    [pscustomobject]@{ Name = $e.name; Project = (& $resolve $e.project); Words = (& $resolve $e.words); Requested = $comparator }
}
foreach ($g in $grammarList) {
    foreach ($f in $g.Project, $g.Words) { if (-not (Test-Path -LiteralPath $f)) { throw "Grammar '$($g.Name)': no such file: $f" } }
    $kind = $g.Requested
    if ($kind -eq 'auto') {
        $kind = if ($g.Project -like '*.xml') { 'hermitcrab' } elseif ((Get-ActiveParser $g.Project) -eq 'HC') { 'hermitcrab' } else { 'xample' }
    }
    $g | Add-Member -NotePropertyName Comparator -NotePropertyValue $kind
}

# Prediction: every grammar hits its limit in the comparator, in PanGloss on all words and in the matched row.
$n = @($grammarList).Count
$cmpTotal = if ($PanGlossOnly) { 0 } else { $limitMs * $n }
$pgTotal = $limitMs * $n * $(if ($PanGlossOnly) { 1 } else { 2 })
Write-Host "Predicted maximum total time, every grammar hitting its $TimeLimit limit (excludes waiting for an unloaded machine, downloads and builds):"
Write-Host ("  comparator (HermitCrab/XAmple): {0} grammars x {1} = {2}" -f $n, $TimeLimit, (Format-Duration $cmpTotal))
Write-Host ("  PanGloss ({0}):  {1} grammars x {2} x {3} = {4}" -f $(if ($PanGlossOnly) { 'the words Machine attempted' } else { 'all words + matched' }), $n, $(if ($PanGlossOnly) { 1 } else { 2 }), $TimeLimit, (Format-Duration $pgTotal))
Write-Host ("  total: {0}" -f (Format-Duration ($cmpTotal + $pgTotal)))
if ($PredictOnly) { return }

New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$toolsDir = Join-Path $OutDir 'tools'
New-Item -ItemType Directory -Force $toolsDir | Out-Null

# Memory cap method: systemd-run on Linux when a user manager answers, else documented as not enforced.
if ($onWindows) { $script:CapMethod = 'Windows Job Object (JOB_OBJECT_LIMIT_JOB_MEMORY, a commit limit)' }
else {
    $script:CapMethod = 'none (systemd-run --user --scope unavailable: the cap is NOT enforced)'
    if (Get-Command systemd-run -ErrorAction SilentlyContinue) {
        & systemd-run --user --scope --quiet -p MemoryMax=1G -- true 2>$null
        if ($LASTEXITCODE -eq 0) { $script:CapMethod = 'systemd-run --user --scope -p MemoryMax (MemorySwapMax=0)' }
    }
    if (-not (Get-Command taskset -ErrorAction SilentlyContinue)) { throw 'taskset not found (util-linux): needed to give both engines the same CPU set.' }
}
Write-Host "Memory cap: $MemoryCapGB GB via $script:CapMethod"

# Versions and tools.
if ($MachineVersion -eq 'latest') {
    $versions = (Invoke-RestMethod 'https://api.nuget.org/v3-flatcontainer/sil.machine.morphology.hermitcrab/index.json').versions
    $MachineVersion = ($versions | Where-Object { $_ -notmatch '-' } | Sort-Object { [version]$_ } | Select-Object -Last 1)
}
if ($PanGlossVersion -eq 'latest') { $PanGlossVersion = (Invoke-RestMethod 'https://api.github.com/repos/sillsdev/PanGloss/releases/latest').tag_name }
if ($PanGlossVersion -notmatch '^v') { $PanGlossVersion = "v$PanGlossVersion" }
Write-Host "SIL.Machine.Morphology.HermitCrab $MachineVersion, PanGloss $PanGlossVersion"

# -PanGlossOnly: every refusal comes before any download, build or run.
$baselineData = $null
$baselineEntries = @{}
if ($PanGlossOnly) {
    if ($MaxWords -gt 0) { throw '-PanGlossOnly cannot be used with -MaxWords: the stored Machine result is for the full word list.' }
    $baselineData = Read-Baseline $Baseline
    foreach ($g in $grammarList) {
        if ($g.Comparator -ne 'hermitcrab') { throw "-PanGlossOnly: '$($g.Name)' is compared with $($g.Comparator); the stored baseline holds HermitCrab only." }
        $entry = Find-BaselineEntry $baselineData $MachineVersion $g.Name
        Test-BaselineEntry $entry (Get-FileSha256 $g.Project) (Read-WordsFile $g.Words)
        $baselineEntries[$g.Name] = $entry
    }
    Write-Host "Machine results come from the stored baseline $Baseline (not re-measured)."
}

$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
$asset = if ($onWindows) { "pangloss-win-$arch.exe" } elseif ($IsMacOS) { "pangloss-osx-$arch" } else { "pangloss-linux-$arch" }
$pgDir = Join-Path $toolsDir "pangloss-$PanGlossVersion"
$pgExe = Join-Path $pgDir $asset
if (-not (Test-Path $pgExe)) {
    New-Item -ItemType Directory -Force $pgDir | Out-Null
    $base = "https://github.com/sillsdev/PanGloss/releases/download/$PanGlossVersion/$asset"
    Invoke-WebRequest $base -OutFile $pgExe
    $sumFile = "$pgExe.sha256"
    Invoke-WebRequest "$base.sha256" -OutFile $sumFile
    $want = ((Get-Content -Raw $sumFile) -split '\s+')[0].ToLowerInvariant()
    $got = (Get-FileHash $pgExe -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($want -ne $got) { Remove-Item $pgExe; throw "PanGloss $asset checksum mismatch: expected $want, got $got." }
    if (-not $onWindows) { & chmod +x $pgExe }
}

$needHc = (-not $PanGlossOnly) -and @($grammarList | Where-Object { $_.Comparator -eq 'hermitcrab' }).Count -gt 0
$hcRunnerDll = Join-Path $toolsDir "hc-runner-$MachineVersion/HcRunner.dll"
if ($needHc -and -not (Test-Path $hcRunnerDll)) {
    if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) { throw 'dotnet SDK not found: needed to build tools/bench/hc-runner against the NuGet package.' }
    $proj = Join-Path $PSScriptRoot 'hc-runner/HcRunner.csproj'
    & dotnet publish $proj -c Release "-p:MachineVersion=$MachineVersion" --artifacts-path (Join-Path $toolsDir "hc-runner-build-$MachineVersion") -o (Join-Path $toolsDir "hc-runner-$MachineVersion") --nologo -v q
    if ($LASTEXITCODE -ne 0) { throw "dotnet publish of hc-runner against SIL.Machine.Morphology.HermitCrab $MachineVersion failed." }
}

# Exclusive use of the machine: one stile lease for the whole run, when stile exists.
$stileLeased = $false
if (Get-Command stile -ErrorAction SilentlyContinue) {
    $deadline = [datetime]::UtcNow.AddMinutes($WaitMinutes)
    while ($true) {
        & stile admit --jobs $script:CpusEffective --lease --hold-pid $PID *> $null
        if ($LASTEXITCODE -eq 0) { $stileLeased = $true; break }
        if ($LASTEXITCODE -ne 10 -or [datetime]::UtcNow -gt $deadline) { throw "stile admit refused the benchmark (exit $LASTEXITCODE)." }
        Write-Host 'waiting for stile admit (exit 10)'
        Start-Sleep -Seconds 30
    }
}

# ---------------------------------------------------------------- results (rewritten after every row)
$rows = [System.Collections.Generic.List[object]]::new()
$failures = [System.Collections.Generic.List[string]]::new()
$machine = Get-MachineDescription
$csv = Join-Path $OutDir 'results.csv'
$mdPath = Join-Path $OutDir 'results.md'

function Format-Results {
    $md = [System.Text.StringBuilder]::new()
    [void]$md.AppendLine('# PanGloss vs HermitCrab / XAmple, wall-clock')
    [void]$md.AppendLine()
    [void]$md.AppendLine("Machine: $machine")
    [void]$md.AppendLine("Run: $([datetime]::UtcNow.ToString('u')), time limit $TimeLimit per engine run, $script:CpusEffective CPUs, memory cap $MemoryCapGB GB ($script:CapMethod), HermitCrab NuGet $MachineVersion, PanGloss $PanGlossVersion.")
    [void]$md.AppendLine('Wall time includes grammar load; parse ms = wall minus load (for XAmple the load includes opening the FieldWorks project), so it includes process start, output writing and teardown. Speed-ups use parse ms; the time limit applies to wall. Load before/after is how many cores other processes kept busy; contested = it rose by more than ' + $ContestedCores.ToString($inv) + ' during the row. Errored = words whose parse threw; they are never finished.')
    [void]$md.AppendLine()
    [void]$md.AppendLine('| grammar | engine | version | row | comparator | cpus | words total | words attempted | words finished | words errored | wall ms | load ms | parse ms | exit | stopped at limit | avg MB | peak MB | hit memory cap | GC ms | parses | load before | load after | contested |')
    [void]$md.AppendLine('|---|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|---|---:|---:|---:|---:|---|')
    foreach ($r in $rows) {
        $cells = 'grammar', 'engine', 'version', 'row', 'comparator', 'cpus', 'words_total', 'words_attempted', 'words_finished', 'words_errored', 'wall_ms', 'load_ms', 'parse_ms', 'exit_code', 'stopped_at_limit', 'avg_mb', 'peak_mb', 'hit_memory_cap', 'gc_ms', 'parses', 'load_before', 'load_after', 'contested' | ForEach-Object { "$($r.$_)" }
        [void]$md.AppendLine('| ' + ($cells -join ' | ') + ' |')
    }
    [void]$md.AppendLine()
    [void]$md.AppendLine('## Speed-up')
    [void]$md.AppendLine()
    [void]$md.AppendLine('A figure appears only when both rows ran the same word set, both exited 0 with the runner''s final flag, PanGloss finished every word it attempted, PanGloss hit no cap and both parse times are at least 100 ms; otherwise "no claim" and the reason (claim.ps1).')
    [void]$md.AppendLine()
    foreach ($g in $grammarList) {
        $mine = @($rows | Where-Object { $_.grammar -eq $g.Name })
        if ($mine.Count -eq 0) { continue }
        $cmp = $mine | Where-Object { $_.row -eq 'comparator' } | Select-Object -First 1
        $all = $mine | Where-Object { $_.row -eq 'all-words' } | Select-Object -First 1
        $matched = $mine | Where-Object { $_.row -eq 'matched' } | Select-Object -First 1
        $contested = @($mine | Where-Object { $_.contested -eq $true }).Count -gt 0
        $flag = if ($contested) { ' (contested: the machine was not quiet)' } else { '' }
        $c = Get-SpeedClaim $cmp $all $matched
        if (-not $c.Claim) { [void]$md.AppendLine("- $($g.Name): no claim ($($c.Reason))$flag"); continue }
        if ($c.Kind -eq 'at-least') {
            [void]$md.AppendLine("- $($g.Name): $($cmp.engine) did not finish in $TimeLimit; on the same $($cmp.words_attempted) words PanGloss is **at least $($c.Factor.ToString('0.0', $inv))x** faster ($($cmp.parse_ms) ms vs $($matched.parse_ms) ms parse time)$flag")
        } else {
            [void]$md.AppendLine("- $($g.Name): both finished all words; PanGloss is $($c.Factor.ToString('0.0', $inv))x faster ($($cmp.parse_ms) ms vs $($all.parse_ms) ms parse time)$flag")
        }
    }
    $notes = @($rows | Where-Object { $_.note })
    if ($notes.Count) {
        [void]$md.AppendLine(); [void]$md.AppendLine('## Notes'); [void]$md.AppendLine()
        foreach ($r in $notes) { [void]$md.AppendLine("- $($r.grammar) / $($r.engine) / $($r.row): $($r.note)") }
    }
    if ($failures.Count) {
        [void]$md.AppendLine(); [void]$md.AppendLine('## Errors (the run exits nonzero)'); [void]$md.AppendLine()
        foreach ($f in $failures) { [void]$md.AppendLine("- $f") }
    }
    $md.ToString()
}

function Write-Results {
    $rows | Export-Csv -Path $csv -NoTypeInformation -Encoding utf8
    [IO.File]::WriteAllText($mdPath, (Format-Results), [Text.UTF8Encoding]::new($false))
}

function New-Row($g, $engine, $version, $kind, $comparatorKind) {
    [ordered]@{
        grammar = $g.Name; engine = $engine; version = $version; row = $kind; comparator = $comparatorKind
        cpus = $script:CpusEffective; words_total = ''; words_attempted = ''; words_finished = ''; words_errored = ''
        wall_ms = ''; load_ms = ''; parse_ms = ''; exit_code = ''; final = ''; stopped_at_limit = ''
        avg_mb = ''; peak_mb = ''; hit_memory_cap = ''; gc_ms = ''; parses = ''
        load_before = ''; load_after = ''; contested = ''; note = ''
    }
}
function Add-Note($row, [string]$text) { $row.note = if ($row.note) { "$($row.note); $text" } else { $text } }
function Add-Row($row) {
    $o = [pscustomobject]$row
    $rows.Add($o)
    Write-Results
    $o
}
function Set-Measured($row, $m) {
    $row.wall_ms = $m.WallMs; $row.stopped_at_limit = $m.StoppedAtLimit; $row.exit_code = $m.ExitCode
    $row.final = ($m.ExitCode -eq 0) -and -not $m.StoppedAtLimit -and -not $m.HitCap
    # Zero means never sampled: leave the cell empty, not a measured 0.
    $row.avg_mb = if ($m.AvgMb -gt 0) { [math]::Round($m.AvgMb, 1) } else { '' }; $row.peak_mb = if ($m.PeakMb -gt 0) { [math]::Round($m.PeakMb, 1) } else { '' }; $row.hit_memory_cap = $m.HitCap
    $row.load_before = [math]::Round($m.LoadBefore, 2); $row.load_after = [math]::Round($m.LoadAfter, 2); $row.contested = $m.Contested
    foreach ($e in $m.SetupErrors) {
        Add-Note $row "SETUP ERROR: $e"
        $failures.Add("$($row.grammar) / $($row.engine) / $($row.row): $e")
    }
}

function Invoke-PanGloss($g, [string]$grammarFile, [string]$wordsFile, [string]$tag, [string]$kind, [string]$comparatorKind, [int]$wordCount, [string]$notePrefix = '') {
    $dir = Join-Path $OutDir $g.Name
    $tsv = Join-Path $dir "pangloss-$tag.tsv"
    $row = New-Row $g 'PanGloss' $PanGlossVersion $kind $comparatorKind
    if ($notePrefix) { $row.note = $notePrefix }
    Wait-Unloaded "$($g.Name) PanGloss $tag" | Out-Null
    $script:first = $false
    $perWord = $limitMs + 60000
    $m = Invoke-Measured -Exe $pgExe -Arguments @('batch', $grammarFile, $wordsFile, '--out', $tsv, '--threads', "$script:CpusEffective", '--word-timeout-ms', "$perWord") `
        -StdoutFile (Join-Path $dir "pangloss-$tag.stdout") -StderrFile (Join-Path $dir "pangloss-$tag.stderr") -KillAfterMs $limitMs
    Set-Measured $row $m
    Set-ParseTime $row (Read-LoadTime (Join-Path $dir "pangloss-$tag.stderr"))
    $attempted = 0; $finished = 0; $errored = 0; $parses = 0L
    if (Test-Path $tsv) {
        foreach ($line in [IO.File]::ReadLines($tsv)) {
            $f = $line.Split("`t")
            if ($f.Count -lt 5) { continue }
            $attempted++
            if ($f[3] -eq 'ok') {
                $finished++
                if ($f[4] -ne '-') { $parses += $f[4].Split(';').Count }
            } elseif ($f[3] -notin 'TIMEOUT', 'CAP', 'MEMCAP', 'SKIPPED') { $errored++ }
        }
    }
    $row.words_total = $wordCount; $row.words_attempted = $attempted; $row.words_finished = $finished; $row.words_errored = $errored; $row.parses = $parses
    if ($m.ExitCode -ne 0 -and -not $m.StoppedAtLimit -and -not $m.HitCap) { Add-Note $row "pangloss exit $($m.ExitCode): see $($g.Name)/pangloss-$tag.stderr" }
    Add-Row $row
}

# ---------------------------------------------------------------- run
function Invoke-BaselineGrammar($g, [string]$dir, $words, $hcXml, $skipNote) {
    # Machine's row is the stored one; PanGloss runs on the words Machine attempted (the matched row when Machine stopped
    # at the limit or hit the cap, else the all-words row), and the two are joined word by word.
    $entry = $baselineEntries[$g.Name]
    $row = [ordered]@{}
    foreach ($kv in (ConvertTo-BaselineRow $entry).GetEnumerator()) { $row[$kv.Key] = $kv.Value }
    $cmpRow = Add-Row $row
    if (-not $hcXml) { $f = "$($g.Name): $skipNote"; $failures.Add($f); Write-Host "ERROR in $f" -ForegroundColor Red; return }
    $attempted = [int]$entry.wordsAttempted
    $limited = ("$($cmpRow.stopped_at_limit)" -eq 'True') -or ("$($cmpRow.hit_memory_cap)" -eq 'True')
    $mw = Join-Path $dir 'words-matched.txt'
    $pgWords = if ($limited) { $mw } else { Join-Path $dir 'words.txt' }
    if ($limited) { [IO.File]::WriteAllText($mw, ((@($words | Select-Object -First $attempted) -join "`n") + "`n"), [Text.UTF8Encoding]::new($false)) }
    $tag = if ($limited) { 'matched' } else { 'all' }
    $prefix = if ($limited) { "matched to the $attempted words HermitCrab attempted" } else { '' }
    if ("$($cmpRow.hit_memory_cap)" -eq 'True') { $prefix += '; cap hit: no speed claim' }
    $pgRow = Invoke-PanGloss $g $hcXml $pgWords $tag $(if ($limited) { 'matched' } else { 'all-words' }) 'hermitcrab' $attempted $prefix
    $tsv = Join-Path $dir "pangloss-$tag.tsv"
    $machine = Read-BaselineWords $Baseline $entry
    if ($machine.Count -eq 0 -or -not (Test-Path -LiteralPath $tsv)) { Add-Note $pgRow 'no word-by-word join: the baseline has no per-word file for this grammar or PanGloss wrote no TSV'; Write-Results; return }
    $j = Join-BaselineWords $machine $tsv
    $out = Join-Path $dir 'join.tsv'
    $lines = @("index`tmachine_parses`tmachine_ms`tpangloss_status`tpangloss_parses`tpangloss_ms") + @($j.Rows | ForEach-Object { "$($_.Index)`t$($_.MachineParses)`t$($_.MachineMs)`t$($_.PanGlossStatus)`t$($_.PanGlossParses)`t$($_.PanGlossMs)" })
    [IO.File]::WriteAllText($out, (($lines -join "`n") + "`n"), [Text.UTF8Encoding]::new($false))
    Add-Note $pgRow "join with the baseline ($($g.Name)/join.tsv): $($j.Compared) of $($j.Words) words finished by PanGloss; same parse count on $($j.Same), Machine more on $($j.MachineMore), PanGloss more on $($j.PanGlossMore)"
    Write-Results
}

function Invoke-Grammar($g) {
    $dir = Join-Path $OutDir $g.Name
    New-Item -ItemType Directory -Force $dir | Out-Null
    $words = Read-WordsFile $g.Words
    if ($MaxWords -gt 0) { $words = @($words | Select-Object -First $MaxWords) }
    $wordsFile = Join-Path $dir 'words.txt'
    [IO.File]::WriteAllText($wordsFile, (($words -join "`n") + "`n"), [Text.UTF8Encoding]::new($false))
    Write-Host "== $($g.Name): $($words.Count) words, comparator $($g.Comparator)"

    # HermitCrab XML: given, or projected from the .fwdata by FieldWorks' own loader (not by PanGloss).
    $hcXml = $null
    $skipNote = $null
    if ($g.Project -like '*.xml') { $hcXml = $g.Project }
    elseif ($g.Comparator -eq 'hermitcrab') {
        $hcXml = Join-Path $OutDir "hcxml/$($g.Name).hc.xml"
        New-Item -ItemType Directory -Force (Split-Path $hcXml) | Out-Null
        if (-not (Test-Path $hcXml)) {
            if ($HcProjectDll -and -not $onWindows) {
                $env:DOTNET_ROLL_FORWARD = 'Major'  # hc-project targets net8; this lets a newer runtime run it
                & dotnet $HcProjectDll project $g.Project $hcXml --name $g.Name
                if ($LASTEXITCODE -ne 0) { $skipNote = "hc-project failed (exit $LASTEXITCODE) on $($g.Project)"; $hcXml = $null }
            } elseif ($XampleProjector -and $onWindows) {
                $pdir = Join-Path $OutDir "hcxml/$($g.Name)-projection"
                & $XampleProjector project --project $g.Project --out-dir $pdir --database $g.Name
                if ($LASTEXITCODE -eq 0) { Copy-Item (Join-Path $pdir "$($g.Name).hc.xml") $hcXml } else { $skipNote = "XampleProjector project failed (exit $LASTEXITCODE)"; $hcXml = $null }
            } else {
                $skipNote = 'a .fwdata needs HermitCrab XML: pass -HcProjectDll (Linux, fpc tools/hc-project) or -XampleProjector (Windows), or list the grammar as .xml'
                $hcXml = $null
            }
        }
    }

    $cmpRow = $null
    $matchedWords = 0
    if ($PanGlossOnly) {
        Invoke-BaselineGrammar $g $dir $words $hcXml $skipNote
        return
    }
    if ($g.Comparator -eq 'hermitcrab') {
        $row = New-Row $g 'HermitCrab' $MachineVersion 'comparator' 'hermitcrab'
        $row.words_total = $words.Count
        if (-not $hcXml) {
            $row.note = "skipped: $skipNote"
            [void](Add-Row $row)
        } else {
            Wait-Unloaded "$($g.Name) HermitCrab" | Out-Null
            $script:first = $false
            $resultJson = Join-Path $dir 'hc-result.json'
            if (Test-Path $resultJson) { Remove-Item $resultJson }
            $m = Invoke-Measured -Exe 'dotnet' -Arguments @($hcRunnerDll, $hcXml, $wordsFile, '--cpus', "$script:CpusEffective", '--limit-ms', "$limitMs", '--result', $resultJson, '--words-out', (Join-Path $dir 'hc-words.tsv')) `
                -StdoutFile (Join-Path $dir 'hc.stdout') -StderrFile (Join-Path $dir 'hc.stderr') -KillAfterMs ($limitMs + 30000) `
                -Environment @{ DOTNET_gcServer = '0'; DOTNET_TieredPGO = '1' }
            Set-Measured $row $m
            if (Test-Path $resultJson) {
                $r = Get-Content -Raw $resultJson | ConvertFrom-Json
                $row.words_total = $r.words_total; $row.words_attempted = $r.words_attempted; $row.words_finished = $r.words_finished; $row.parses = $r.parses
                $row.words_errored = $r.words_errored
                $row.gc_ms = $r.gc_pause_ms
                # A cap hit during load never reached parsing, so it has no parse time.
                if (-not ($r.PSObject.Properties['oom_phase'] -and $r.oom_phase -eq 'load')) { Set-ParseTime $row $r.load_ms }
                $row.final = ($m.ExitCode -eq 0) -and ($r.final -eq $true) -and -not $m.StoppedAtLimit -and -not $m.HitCap
                Add-Note $row "GC collections gen0/1/2: $($r.gc_gen0)/$($r.gc_gen1)/$($r.gc_gen2)"
                if ($r.final -ne $true) { Add-Note $row 'result is a non-final snapshot: the runner did not end cleanly' }
                if ($r.PSObject.Properties['crashed'] -and $r.crashed) { Add-Note $row 'the runner crashed outside a parse (exit 4)' }
                if ([int]$r.words_errored -gt 0) { Add-Note $row "$($r.words_errored) words errored (the parse threw); they are not finished" }
                $oomReported = ($r.PSObject.Properties['oom'] -and $r.oom)
                if ($oomReported -and -not $m.HitCap) { $m.HitCap = $true; $row.hit_memory_cap = $true; $row.final = $false }
                $overLimit = ([int64]$m.WallMs -gt $limitMs) -and ([int64]$r.words_finished + [int64]$r.words_errored -lt [int64]$r.words_total)
                $row.stopped_at_limit = (-not $m.HitCap) -and ([bool]$r.stopped_at_limit -or $m.StoppedAtLimit -or $overLimit)
                $matchedWords = [int]$r.words_attempted
            } else {
                Add-Note $row "hc-runner wrote no result (exit $($m.ExitCode)): see $($g.Name)/hc.stderr"
                if ($m.HitCap) { $row.words_attempted = 0; $row.words_finished = 0 }
                $row.stopped_at_limit = (-not $m.HitCap) -and ([int64]$m.WallMs -gt $limitMs)
                $row.final = $false
            }
            if ($m.HitCap) {
                $why = if ($m.OomKills -gt 0) { 'the kernel OOM-killed the process (cgroup oom_kill)' } elseif ($m.ExitCode -eq 3) { 'HermitCrab threw OutOfMemoryException (the .NET heap limit follows the memory cap)' } else { "exit $($m.ExitCode)" }
                $row.note = "MEMORY CAP HIT ($MemoryCapGB GB): $why; " + $row.note
                if (-not (Test-Path $resultJson) -or [int]$row.words_finished -eq 0) { $row.words_finished = 0 }
            }
            $cmpRow = Add-Row $row
        }
    } else {
        $row = New-Row $g 'XAmple' 'FieldWorks 9 xample.dll' 'comparator' 'xample'
        $row.words_total = $words.Count
        if (-not $onWindows) { $row.note = 'skipped: XAmple runs only on Windows (tools/xample-projector parse)' }
        elseif (-not $XampleProjector) { $row.note = 'skipped: pass -XampleProjector <XampleProjector.exe>' }
        elseif ($g.Project -like '*.xml') { $row.note = 'skipped: XAmple needs a .fwdata project, not HermitCrab XML' }
        else {
            $pdir = Join-Path $dir 'xample-files'
            & $XampleProjector project --project $g.Project --out-dir $pdir --database $g.Name
            if ($LASTEXITCODE -ne 0) { $row.note = "skipped: XampleProjector project failed (exit $LASTEXITCODE)" }
            else {
                Wait-Unloaded "$($g.Name) XAmple" | Out-Null
                $script:first = $false
                $outJson = Join-Path $dir 'xample-parse.json'
                if (Test-Path $outJson) { Remove-Item $outJson }
                $m = Invoke-Measured -Exe $XampleProjector -Arguments @('parse', '--project', $g.Project, '--project-dir', $pdir, '--database', $g.Name, '--words', $wordsFile, '--out', $outJson) `
                    -StdoutFile (Join-Path $dir 'xample.stdout') -StderrFile (Join-Path $dir 'xample.stderr') -KillAfterMs $limitMs
                Set-Measured $row $m
                Set-ParseTime $row (Read-LoadTime (Join-Path $dir 'xample.stderr'))
                $row.cpus = 1
                if ($row.parse_ms -eq '') { Add-Note $row 'no load time reported: rebuild XampleProjector from this checkout; no speed claim' }
                if ((Test-Path $outJson) -and -not $m.StoppedAtLimit -and $m.ExitCode -eq 0) {
                    $j = Get-Content -Raw $outJson | ConvertFrom-Json
                    $row.words_attempted = @($j.words).Count; $row.words_finished = @($j.words).Count; $row.words_errored = 0
                    $row.parses = ($j.words | ForEach-Object { @($_.analyses).Count } | Measure-Object -Sum).Sum
                } else {
                    $row.final = $false
                    Add-Note $row "XAmple (single-threaded) wrote no complete result (exit $($m.ExitCode)$(if ($m.StoppedAtLimit) { ', stopped at the limit' })): words attempted are unknown, so there is no matched row"
                }
            }
        }
        $o = Add-Row $row
        $cmpRow = if ($row.wall_ms -ne '') { $o } else { $null }
    }

    # PanGloss on all words: the same HermitCrab XML the comparator read, else the project itself.
    $pgGrammar = if ($hcXml) { $hcXml } else { $g.Project }
    $cmpKind = $g.Comparator
    [void](Invoke-PanGloss $g $pgGrammar $wordsFile 'all' 'all-words' $cmpKind $words.Count)

    # Matched row: when the comparator stopped at the limit or hit the cap, PanGloss on exactly the words it attempted.
    # After a cap hit it shows what PanGloss did on the same words within the cap; it is never a speed claim.
    if ($cmpRow -and ($cmpRow.stopped_at_limit -eq $true -or $cmpRow.hit_memory_cap -eq $true) -and $matchedWords -gt 0) {
        $mw = Join-Path $dir 'words-matched.txt'
        [IO.File]::WriteAllText($mw, ((@($words | Select-Object -First $matchedWords) -join "`n") + "`n"), [Text.UTF8Encoding]::new($false))
        $prefix = ("matched to the {0} words {1} attempted" -f $matchedWords, $cmpRow.engine)
        if ($cmpRow.hit_memory_cap -eq $true) { $prefix += '; cap hit: no speed claim' }
        [void](Invoke-PanGloss $g $pgGrammar $mw 'matched' 'matched' $cmpKind $matchedWords $prefix)
    }
}

try {
    foreach ($g in $grammarList) {
        try { Invoke-Grammar $g }
        catch {
            $msg = $_.Exception.Message
            $failures.Add("$($g.Name): $msg")
            $err = New-Row $g 'run' '' 'error' $g.Comparator
            $err.note = "ERROR, the grammar did not complete: $msg"
            [void](Add-Row $err)
            Write-Host "ERROR in $($g.Name): $msg" -ForegroundColor Red
            if ($msg -like 'Machine still loaded*') { break }
        }
    }
} finally {
    if ($stileLeased) { & stile admit --release --hold-pid $PID *> $null }
}

Write-Results
Write-Host ''
Write-Host (Format-Results)
Write-Host "Wrote $csv and $mdPath"
if ($failures.Count) { Write-Host "$($failures.Count) error(s), see the Errors section above." -ForegroundColor Red; exit 1 }
