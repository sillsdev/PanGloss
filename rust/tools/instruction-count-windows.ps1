<#
  .DESCRIPTION
  Retired instructions of the parse from the Windows hardware counters, for two `pangloss.exe` (released or built) over one
  grammar and word list: a check that callgrind (instruction-count.ps1) still holds on Windows, not the measure that decides
  (ADR 0029). The parse is the whole run minus an empty-word-list run of the same binary in the same round, because the binaries
  print no phase marks; kernel time of the process is included. Each round runs both sides at `--threads 1`, pinned to one CPU,
  inside one WPR trace with the instruction counter on every context switch, and mimalloc's time-based purge off.
  Every trace also counts a loop of known length and the run is refused if it reads more than 1% off.
  Also refuses (exit 2): not Windows x86_64, the PMC tasks or profile missing or different, another WPR session, a task or run
  that failed, a trace that lost events or missed a process, words that differ in status or signature, a SKIPPED word, a TAB in
  the list, and a grammar load above -MaxLoadRatio times the parse (its noise would decide the figure). No word text is printed
  or kept. Needs python on PATH; needs no elevation once the tasks exist. A binary compared with itself reads about 0%.

  -Install registers, once per machine and from an elevated shell, the two tasks under \PanGloss\ that hold wpr.exe (which needs
  elevation) and copies the profile to C:\ProgramData\PanGlossPmc.

  Usage: pwsh -NoProfile -File rust/tools/instruction-count-windows.ps1 -Before <pangloss.exe> -After <pangloss.exe>
         -Grammar <grammar> -Words <words.txt> [-WorkCap <n>] [-WordMemCapMib <n>] [-Rounds <n>] [-Cpu <n>] [-MaxLoadRatio <x>]
         pwsh -NoProfile -File rust/tools/instruction-count-windows.ps1 -Install
#>
[CmdletBinding()]
param([string]$Before, [string]$After, [string]$Grammar, [string]$Words, [string]$WorkCap, [string]$WordMemCapMib,
    [int]$Rounds = 5, [int]$Cpu = 4, [double]$MaxLoadRatio = 8, [switch]$Install)
$ErrorActionPreference = 'Stop'
# The word list, reading and spread checks. Its parameters are passed on because dot-sourcing would otherwise blank ours.
. "$PSScriptRoot\instruction-count.ps1" -Before $Before -After $After -Grammar $Grammar -Words $Words -WorkCap $WorkCap -WordMemCapMib $WordMemCapMib

$PmcDir = 'C:\ProgramData\PanGlossPmc'
$PmcTaskPath = '\PanGloss\'
$PmcProfile = Join-Path $PSScriptRoot 'instruction-count-windows.wprp'
$KnownLoopLengths = [long]1000000000, [long]3000000000

function Get-PmcTaskSpecs {
    @(
        [PSCustomObject]@{ Name = 'PanGloss PMC Start'; Arguments = "-start `"$PmcDir\pg.wprp!PG`" -filemode" }
        [PSCustomObject]@{ Name = 'PanGloss PMC Stop'; Arguments = "-stop `"$PmcDir\current.etl`" -skipPdbGen" }
    )
}

function Get-PmcSetupProblem {
    # $null when the registered tasks and the installed profile are the ones this tool reads, otherwise why not.
    param([AllowEmptyCollection()][object[]]$Tasks = @(), [AllowEmptyString()][AllowNull()][string]$Installed, [Parameter(Mandatory)][string]$Expected)
    $how = 'run -Install from an elevated shell'
    foreach ($spec in Get-PmcTaskSpecs) {
        $task = @($Tasks | Where-Object Name -eq $spec.Name) | Select-Object -First 1
        if (-not $task) { return "scheduled task '$($spec.Name)' is not registered or not visible to this user; $how" }
        if ($task.Arguments -ne $spec.Arguments) { return "scheduled task '$($spec.Name)' runs '$($task.Arguments)', expected '$($spec.Arguments)'; $how" }
    }
    if (-not $Installed) { return "the trace profile $PmcDir\pg.wprp is missing or unreadable; $how" }
    if ($Installed.Replace("`r", '').Trim() -cne $Expected.Replace("`r", '').Trim()) { return "the installed trace profile differs from instruction-count-windows.wprp; $how" }
    return $null
}

function Get-TraceProblem {
    # $Report is what `instruction-count-windows.py read` prints; $Pids are the processes whose counts are used.
    param([Parameter(Mandatory)]$Report, [Parameter(Mandatory)][int[]]$Pids)
    if (@($Pids | Sort-Object -Unique).Count -ne $Pids.Count) { return 'two runs had the same process id, so their instructions would merge' }
    if ($Report.rc -ne 0) { return "reading the trace returned $($Report.rc)" }
    if ($Report.events_lost -gt 0 -or $Report.buffers_lost -gt 0) { return "the trace lost events ($($Report.events_lost) events, $($Report.buffers_lost) buffers)" }
    if ($Report.callback_errors -gt 0) { return "$($Report.callback_errors) trace event(s) could not be processed" }
    if ($Report.switches -le 0 -or $Report.counters -lt 1) { return 'the hardware counter is not available: no context switch in the trace carries a count' }
    if ($Report.counters -ne 1) { return "the trace records $($Report.counters) counters per switch, expected one" }
    if ($Report.gaps_on_target -gt 0) { return "$($Report.gaps_on_target) context-switch gap(s) touched a measured process" }
    $missed = @($Pids | Where-Object { [double]$Report.instructions."$_" -le 0 }).Count
    if ($missed -gt 0) { return "no instructions for $missed measured process(es)" }
    return $null
}

function Get-KnownLoopProblem {
    # The difference of the two lengths cancels the interpreter's own instructions and must be 2 per extra iteration.
    param([Parameter(Mandatory)][double]$Short, [Parameter(Mandatory)][double]$Long)
    $expected = 2 * ($KnownLoopLengths[1] - $KnownLoopLengths[0])
    $off = 100 * (($Long - $Short) - $expected) / $expected
    if ([Math]::Abs($off) -gt 1) { return ('the counter does not count instructions: the known loop reads {0:+0.00;-0.00}% off' -f $off) }
    return $null
}

function Get-NetCounts {
    # Per round, the parse: full run minus empty-list run. Throws where the difference cannot carry a figure.
    param([Parameter(Mandatory)][double[]]$Full, [Parameter(Mandatory)][double[]]$Empty, [double]$MaxRatio)
    $net = [double[]]@(for ($i = 0; $i -lt $Full.Count; $i++) { $Full[$i] - $Empty[$i] })
    if (($net | Measure-Object -Minimum).Minimum -le 0) { throw 'a full run counted no more than its empty-list run, so there is no parse to report' }
    $ratio = ($Empty | Measure-Object -Average).Average / ($net | Measure-Object -Average).Average
    if ($ratio -gt $MaxRatio) { throw ('the grammar load is {0:0.0} times the parse, above -MaxLoadRatio {1}: give more or heavier words' -f $ratio, $MaxRatio) }
    return , $net
}

function Invoke-PmcTask([string]$Name, [int]$TimeoutSec) {
    $since = (Get-ScheduledTaskInfo -TaskPath $PmcTaskPath -TaskName $Name).LastRunTime
    try { Start-ScheduledTask -TaskPath $PmcTaskPath -TaskName $Name }
    catch { throw "this user may not start the task '$Name': $($_.Exception.Message)" }
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 500
        $state = (Get-ScheduledTask -TaskPath $PmcTaskPath -TaskName $Name).State
        $info = Get-ScheduledTaskInfo -TaskPath $PmcTaskPath -TaskName $Name
        if ($state -ne 'Running' -and $info.LastRunTime -gt $since) {
            if ($info.LastTaskResult -ne 0) { throw ("'$Name' failed with result 0x{0:X}; the hardware counter may not be available" -f $info.LastTaskResult) }
            return
        }
    }
    throw "'$Name' did not finish within $TimeoutSec s"
}

function Install-PmcPath {
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    if (-not $admin) { throw '-Install needs an elevated shell' }
    $user = "$env:USERDOMAIN\$env:USERNAME"
    New-Item -ItemType Directory -Force -Path $PmcDir | Out-Null
    # The tasks run elevated on what this folder holds, so only administrators may write it.
    $acl = New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($rule in @(@('NT AUTHORITY\SYSTEM', 'FullControl'), @('BUILTIN\Administrators', 'FullControl'), @($user, 'ReadAndExecute'))) {
        $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($rule[0], $rule[1], 'ContainerInherit, ObjectInherit', 'None', 'Allow')))
    }
    Set-Acl -Path $PmcDir -AclObject $acl
    Copy-Item -LiteralPath $PmcProfile -Destination "$PmcDir\pg.wprp" -Force
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit (New-TimeSpan -Minutes 30) -MultipleInstances IgnoreNew -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    foreach ($spec in Get-PmcTaskSpecs) {
        $action = New-ScheduledTaskAction -Execute "$env:WINDIR\System32\wpr.exe" -Argument $spec.Arguments -WorkingDirectory $PmcDir
        Register-ScheduledTask -TaskPath $PmcTaskPath -TaskName $spec.Name -Action $action -Principal $principal -Settings $settings -Force | Out-Null
        Write-Host "registered $PmcTaskPath$($spec.Name) for $user"
    }
}

if ($MyInvocation.InvocationName -eq '.') { return }

$work = $null
$lock = $null
$purge = $env:MIMALLOC_PURGE_DELAY
$procs = [Collections.Generic.List[object]]::new()
try {
    if (-not $IsWindows) { throw 'the hardware counters need Windows; on Linux and WSL use instruction-count.ps1' }
    if ($Install) { Install-PmcPath; exit 0 }
    $arch = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture
    if ("$arch" -ne 'X64') { throw "unsupported architecture $arch`: the known loop that proves the counter is x86_64" }
    foreach ($name in 'Before', 'After', 'Grammar', 'Words') {
        $path = Get-Variable $name -ValueOnly
        if (-not $path -or -not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "-$name is not a file: '$path'" }
        # ProviderPath, not Path: a UNC path carries a provider prefix the binaries cannot open.
        Set-Variable $name (Resolve-Path -LiteralPath $path).ProviderPath
    }
    if ($Rounds -lt 2) { throw '-Rounds is at least 2' }
    if ($Cpu -lt 0 -or $Cpu -ge [Environment]::ProcessorCount) { throw "-Cpu $Cpu is not one of the $([Environment]::ProcessorCount) logical processors" }
    $python = (Get-Command python -ErrorAction SilentlyContinue).Source
    if (-not $python) { throw 'python is not on PATH; it reads the trace' }
    $lines = [IO.File]::ReadAllLines($Words)
    $problem = Get-WordListProblem -Lines $lines
    if ($problem) { throw $problem }
    $wordCount = @($lines | Where-Object { $_.Trim() }).Count
    if ($wordCount -eq 0) { throw 'the word list is empty' }

    $tasks = @(Get-ScheduledTask -TaskPath $PmcTaskPath -ErrorAction SilentlyContinue | ForEach-Object { [PSCustomObject]@{ Name = $_.TaskName; Arguments = $_.Actions[0].Arguments } })
    $installed = try { [IO.File]::ReadAllText("$PmcDir\pg.wprp") } catch { '' }
    $problem = Get-PmcSetupProblem -Tasks $tasks -Installed $installed -Expected ([IO.File]::ReadAllText($PmcProfile))
    if ($problem) { throw $problem }
    # One trace per machine: stopping the tasks under another run would cut its trace.
    $lock = [Threading.Mutex]::new($false, 'Global\PanGlossInstructionCompare')
    $held = $false
    try { $held = $lock.WaitOne(0) } catch [Threading.AbandonedMutexException] { $held = $true }
    if (-not $held) { $lock.Dispose(); $lock = $null; throw 'another instruction count holds the machine-wide lock' }
    $sessions = @(& logman.exe query -ets 2>&1 | ForEach-Object { "$_" })
    if ($LASTEXITCODE -ne 0) { throw "could not list trace sessions (logman exit $LASTEXITCODE), so a live WPR session cannot be ruled out" }
    if (@($sessions | Where-Object { $_ -match 'WPR_initiated|WPR System Collector|NT Kernel Logger' }).Count -gt 0) {
        throw 'a WPR session is already active; it may be another trace, so this tool will not cancel it (elevated: wpr.exe -cancel)'
    }

    $work = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) "instruction-count-windows-$([guid]::NewGuid().ToString('N'))")).FullName
    $empty = Join-Path $work 'empty.txt'
    [IO.File]::WriteAllText($empty, '')
    $caps = @()
    if ($WorkCap) { $caps += '--work-cap', $WorkCap }
    if ($WordMemCapMib) { $caps += '--word-mem-cap-mib', $WordMemCapMib }
    $script = "$PSScriptRoot\instruction-count-windows.py"

    function Start-Pinned([string]$Exe, [string[]]$Arguments, [string]$Stem) {
        $p = Start-Process -FilePath $Exe -ArgumentList (($Arguments | ForEach-Object { "`"$_`"" }) -join ' ') -NoNewWindow -PassThru `
            -RedirectStandardOutput "$Stem.out" -RedirectStandardError "$Stem.err"
        # Holding the handle until the trace stops keeps Windows from giving this pid to another process inside it.
        $null = $p.Handle
        $procs.Add($p)
        try { $p.ProcessorAffinity = [IntPtr]([long]1 -shl $Cpu) } catch { if (-not $p.HasExited) { throw "could not pin a run to CPU $Cpu`: $($_.Exception.Message)" } }
        $p.WaitForExit()
        if ($p.ExitCode -ne 0) { throw "the run '$(Split-Path $Stem -Leaf)' exited with code $($p.ExitCode)" }
        return $p.Id
    }

    # Equal-length neutral run names, as in instruction-count.ps1.
    $sides = @{ sideA = $Before; sideB = $After }
    $runs = [Collections.Generic.List[object]]::new()
    $loopPids = @()
    $env:MIMALLOC_PURGE_DELAY = '-1'
    $started = Get-Date
    Invoke-PmcTask 'PanGloss PMC Start' 60
    try {
        foreach ($n in $KnownLoopLengths) { $loopPids += Start-Pinned $python @('-I', $script, 'loop', "$n") (Join-Path $work "loop-$n") }
        foreach ($round in 1..$Rounds) {
            foreach ($side in $(if ($round % 2) { 'sideA', 'sideB' } else { 'sideB', 'sideA' })) {
                foreach ($kind in 'none', 'full') {
                    $stem = Join-Path $work "r$round-$side-$kind"
                    $list = if ($kind -eq 'full') { $Words } else { $empty }
                    $id = Start-Pinned $sides[$side] (@('batch', $Grammar, $list, '--out', "$stem.tsv", '--max-words', 'all', '--threads', '1', '--no-flush') + $caps) $stem
                    $runs.Add([PSCustomObject]@{ Round = $round; Side = $side; Kind = $kind; Stem = $stem; Id = $id })
                }
            }
        }
    } finally {
        Invoke-PmcTask 'PanGloss PMC Stop' 900
    }

    $first = $null
    foreach ($run in $runs | Where-Object Kind -eq 'full') {
        $readings = @(Get-Readings -Lines ([IO.File]::ReadAllLines("$($run.Stem).tsv")))
        if ($null -eq $first) { $first = $readings }
        $problem = Get-ReadingsProblem -First $first -Other $readings -WordCount $wordCount
        if ($problem) { throw "round $($run.Round), $($run.Side): $problem" }
    }
    $trace = Get-Item -LiteralPath "$PmcDir\current.etl"
    if ($trace.LastWriteTime -lt $started) { throw 'the trace was not rewritten by this run' }
    $copy = Join-Path $work 'trace.etl'
    Copy-Item -LiteralPath $trace.FullName -Destination $copy
    $pids = [int[]](@($loopPids) + @($runs | ForEach-Object Id))
    $json = & $python -I $script read $copy @pids
    if ($LASTEXITCODE -ne 0) { throw "reading the trace failed with exit code $LASTEXITCODE" }
    $report = $json | ConvertFrom-Json
    $problem = Get-TraceProblem -Report $report -Pids $pids
    if ($problem) { throw $problem }
    $short = [double]$report.instructions."$($loopPids[0])"
    $long = [double]$report.instructions."$($loopPids[1])"
    $problem = Get-KnownLoopProblem -Short $short -Long $long
    if ($problem) { throw $problem }

    Write-Host ('counter check: a loop of 4,000,000,000 instructions read {0:N0}; CPU {1}, no events lost' -f ($long - $short), $Cpu)
    Write-Host "parse = whole run minus an empty-word-list run of the same binary in the same round (the binaries print no phase marks)"
    $net = @{}
    foreach ($side in 'sideA', 'sideB') {
        $label = if ($side -eq 'sideA') { 'before' } else { 'after' }
        $counts = @{}
        foreach ($kind in 'full', 'none') {
            $counts[$kind] = [double[]]@($runs | Where-Object { $_.Side -eq $side -and $_.Kind -eq $kind } | Sort-Object Round | ForEach-Object { $report.instructions."$($_.Id)" })
        }
        $net[$side] = Get-NetCounts -Full $counts.full -Empty $counts.none -MaxRatio $MaxLoadRatio
        Write-Host ("{0,-6} parse {1} (rounds {2:0.00}% apart); load {3:N0}" -f $label, (($net[$side] | ForEach-Object { '{0:N0}' -f $_ }) -join ' | '),
            (Get-RoundSpread -Counts $net[$side]), ($counts.none | Measure-Object -Average).Average)
    }
    $perRound = @(for ($i = 0; $i -lt $Rounds; $i++) { 100 * ($net.sideB[$i] - $net.sideA[$i]) / $net.sideA[$i] }) | Measure-Object -Minimum -Maximum
    $a = ($net.sideA | Measure-Object -Average).Average
    $b = ($net.sideB | Measure-Object -Average).Average
    Write-Host ("change {0:+0.00;-0.00;0.00}% over $wordCount word(s), after against before (single rounds {1:+0.00;-0.00;0.00}% to {2:+0.00;-0.00;0.00}%)" -f (100 * ($b - $a) / $a), $perRound.Minimum, $perRound.Maximum)
    $code = 0
} catch {
    Write-Host "instruction-count-windows REFUSED: $($_.Exception.Message)"
    $code = 2
} finally {
    $env:MIMALLOC_PURGE_DELAY = $purge
    foreach ($p in $procs) { $p.Dispose() }
    if ($lock) { $lock.ReleaseMutex(); $lock.Dispose() }
    # The directory holds word text and the trace copy.
    if ($work) { Remove-Item -LiteralPath $work -Recurse -Force }
}
exit $code
