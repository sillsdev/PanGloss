#!/usr/bin/env pwsh
#Requires -Version 7
<#
.SYNOPSIS
  Times a published SIL.Machine HermitCrab (NuGet) or XAmple against a published PanGloss release, in wall-clock time.

.DESCRIPTION
  Per grammar: the comparator first (HermitCrab or XAmple, never both), then PanGloss on all words, then, when the
  comparator did not finish inside -TimeLimit, a "matched" PanGloss row on exactly the words the comparator attempted.
  After HermitCrab, a "parse-only" row repeats those words to measure PanGloss's processor time for parsing them; only
  that row feeds the "at least N x" figure. Both engines run on the same CPU set under the same memory cap.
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
.PARAMETER MatchBaseline
  Measure Machine afresh and refuse the speed figure unless it tries the whole list and gets the same per-word parse counts
  as the stored baseline row. Not with -PanGlossOnly or -MaxWords.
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
    [switch]$MatchBaseline,
    [string]$Baseline = (Join-Path $PSScriptRoot 'baseline'),
    [switch]$PredictOnly
)
Set-StrictMode -Version 3
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'claim.ps1')
. (Join-Path $PSScriptRoot 'baseline.ps1')
. (Join-Path $PSScriptRoot 'measure.ps1')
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

# Prediction: every grammar hits its limit in the comparator and in PanGloss on all words, the matched words and the
# five parse-only runs.
$n = @($grammarList).Count
$cmpTotal = if ($PanGlossOnly) { 0 } else { $limitMs * $n }
$pgRuns = if ($PanGlossOnly) { 6 } else { 7 }
$pgTotal = $limitMs * $n * $pgRuns
Write-Host "Predicted maximum total time, every grammar hitting its $TimeLimit limit (excludes waiting for an unloaded machine, downloads and builds):"
Write-Host ("  comparator (HermitCrab/XAmple): {0} grammars x {1} = {2}" -f $n, $TimeLimit, (Format-Duration $cmpTotal))
Write-Host ("  PanGloss ({0}):  {1} grammars x {2} x {3} = {4}" -f $(if ($PanGlossOnly) { 'matched, parse-only x5' } else { 'all words, matched, parse-only x5' }), $n, $pgRuns, $TimeLimit, (Format-Duration $pgTotal))
Write-Host ("  total: {0}" -f (Format-Duration ($cmpTotal + $pgTotal)))
if ($PredictOnly) { return }

New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$toolsDir = Join-Path $OutDir 'tools'
New-Item -ItemType Directory -Force $toolsDir | Out-Null

# Memory cap method: outer cgroup if already capped, else stile run --memory-max on Linux when stile is on PATH.
if ($onWindows) {
    $script:CapMethod = 'Windows Job Object (JOB_OBJECT_LIMIT_JOB_MEMORY, a commit limit)'
    $script:OuterCgroupEvents = ''
} else {
    $capInfo = Resolve-LinuxCapMethod -CapBytes ([int64]($MemoryCapGB * 1GB))
    $script:CapMethod = $capInfo.Method
    $script:OuterCgroupEvents = if ($capInfo.OuterCgroup) { $capInfo.OuterCgroup.EventsFile } else { '' }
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
if ($PanGlossOnly -and $MatchBaseline) { throw '-MatchBaseline measures Machine; -PanGlossOnly does not.' }
if ($PanGlossOnly -or $MatchBaseline) {
    $mode = if ($PanGlossOnly) { '-PanGlossOnly' } else { '-MatchBaseline' }
    if ($MaxWords -gt 0) { throw "$mode cannot be used with -MaxWords: the stored Machine result is for the full word list." }
    $baselineData = Read-Baseline $Baseline
    foreach ($g in $grammarList) {
        if ($g.Comparator -ne 'hermitcrab') { throw "${mode}: '$($g.Name)' is compared with $($g.Comparator); the stored baseline holds HermitCrab only." }
        $entry = Find-BaselineEntry $baselineData $MachineVersion $g.Name
        Test-BaselineEntry $entry (Get-FileSha256 $g.Project) (Read-WordsFile $g.Words)
        $baselineEntries[$g.Name] = $entry
    }
    if ($PanGlossOnly) { Write-Host "Machine results come from the stored baseline $Baseline (not re-measured)." }
}

$arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
$asset = if ($onWindows) { "pangloss-win-$arch.exe" } elseif ($IsMacOS) { "pangloss-osx-$arch" } else { "pangloss-linux-$arch" }
$pgDir = Join-Path $toolsDir "pangloss-$PanGlossVersion"
$pgExe = Join-Path $pgDir $asset
if (-not (Test-Path $pgExe)) {
    New-Item -ItemType Directory -Force $pgDir | Out-Null
    $release = Invoke-RestMethod "https://api.github.com/repos/sillsdev/PanGloss/releases/tags/$PanGlossVersion"
    $want = Get-ReleaseAssetSha256 $release $asset
    Invoke-WebRequest "https://github.com/sillsdev/PanGloss/releases/download/$PanGlossVersion/$asset" -OutFile $pgExe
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
    [void]$md.AppendLine('Wall time includes grammar load; parse ms is the engine''s own parse clock (HermitCrab; PanGloss on the parse-only row), else wall minus load, which includes process start, output writing and teardown. Speed-ups use parse ms; the time limit applies to wall. Load before/after is how many cores other processes kept busy; contested = it rose by more than ' + $ContestedCores.ToString($inv) + ' during the row. Errored = words whose parse threw; they are never finished.')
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
    [void]$md.AppendLine('Elapsed time spent parsing, load left out, on the words the comparator tried, with the same cores for both. A figure appears only when claim.ps1 (Get-SpeedFigure) accepts the pair; otherwise "no claim" and the reason.')
    [void]$md.AppendLine()
    foreach ($g in $grammarList) {
        $mine = @($rows | Where-Object { $_.grammar -eq $g.Name })
        if ($mine.Count -eq 0) { continue }
        $cmp = $mine | Where-Object { $_.row -eq 'comparator' } | Select-Object -First 1
        $po = $mine | Where-Object { $_.row -eq 'parse-only' } | Select-Object -First 1
        $contested = @($mine | Where-Object { $_.contested -eq $true }).Count -gt 0
        $flag = if ($contested) { ' (contested: the machine was not quiet)' } else { '' }
        $figure = Get-SpeedFigure $cmp $po
        if (-not $figure.Claim) { [void]$md.AppendLine("- $($g.Name): no claim ($($figure.Reason))$flag"); continue }
        $least = if ($figure.AtLeast) { 'at least ' } else { '' }
        [void]$md.AppendLine("- $($g.Name): on the same $($cmp.words_attempted) words PanGloss is **$least$(Format-Factor $figure.Factor)** faster at parsing ($($cmp.engine) $(Format-Time $cmp.parse_ms), PanGloss $(Format-Time $po.parse_ms) elapsed)$flag")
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
        load_before = ''; load_after = ''; contested = ''; cpu_ms = ''; words_gave_up = ''; runs = ''; parse_spread = ''; refused = ''; note = ''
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
    $row.cpu_ms = [math]::Round($m.CpuMs)
    $row.load_before = [math]::Round($m.LoadBefore, 2); $row.load_after = [math]::Round($m.LoadAfter, 2); $row.contested = $m.Contested
    foreach ($e in $m.SetupErrors) {
        Add-Note $row "SETUP ERROR: $e"
        $failures.Add("$($row.grammar) / $($row.engine) / $($row.row): $e")
    }
}

function Invoke-PanGloss($g, [string]$grammarFile, [string]$wordsFile, [string]$tag, [string]$kind, [string]$comparatorKind, [int]$wordCount, [string]$notePrefix = '', [string[]]$extraArgs = @(), [switch]$NoRow, [int]$threads = $script:CpusEffective) {
    # $threads is both PanGloss's thread count and the size of its CPU set; the row records it.
    $dir = Join-Path $OutDir $g.Name
    $tsv = Join-Path $dir "pangloss-$tag.tsv"
    $row = New-Row $g 'PanGloss' $PanGlossVersion $kind $comparatorKind
    $row.cpus = $threads
    if ($notePrefix) { $row.note = $notePrefix }
    Wait-Unloaded "$($g.Name) PanGloss $tag" | Out-Null
    $script:first = $false
    $perWord = $limitMs + 60000
    $hasMaxWords = @($extraArgs | Where-Object { $_ -eq '--max-words' -or $_ -like '--max-words=*' }).Count -gt 0
    $maxWordsArgs = if ($hasMaxWords) { @() } else { @('--max-words', 'all') }
    $m = Invoke-Measured -Exe $pgExe -Arguments (@('batch', $grammarFile, $wordsFile, '--out', $tsv) + $maxWordsArgs + @('--threads', "$threads", '--word-timeout-ms', "$perWord") + $extraArgs) `
        -StdoutFile (Join-Path $dir "pangloss-$tag.stdout") -StderrFile (Join-Path $dir "pangloss-$tag.stderr") -KillAfterMs $limitMs `
        -Cpus $threads -MemoryCapGB $MemoryCapGB -CapMethod $script:CapMethod -OuterCgroupEvents $script:OuterCgroupEvents -ContestedCores $ContestedCores
    Set-Measured $row $m
    Set-ParseTime $row (Read-LoadTime (Join-Path $dir "pangloss-$tag.stderr"))
    $attempted = 0; $finished = 0; $errored = 0; $gaveUp = 0; $parses = 0L; $notCompared = 0
    if (Test-Path $tsv) {
        foreach ($line in [IO.File]::ReadLines($tsv)) {
            $f = $line.Split("`t")
            if ($f.Count -lt 5) { continue }
            # Nobody parsed these words, so they are neither attempted nor errored.
            if ($f[3] -in 'SCREENED', 'NOTPARSED') { $notCompared++; continue }
            $attempted++
            if ($f[3] -eq 'ok') {
                $finished++
                if ($f[4] -ne '-') { $parses += $f[4].Split(';').Count }
            } elseif ($f[3] -in 'TIMEOUT', 'CAP', 'MEMCAP') { $gaveUp++ }
            elseif ($f[3] -ne 'SKIPPED') { $errored++ }
        }
    }
    $row.words_total = $wordCount; $row.words_attempted = $attempted; $row.words_finished = $finished; $row.words_errored = $errored; $row.words_gave_up = $gaveUp; $row.parses = $parses
    if ($notCompared) {
        Add-Note $row "not compared: $notCompared"
        if (-not $attempted) { $failures.Add("$($g.Name) / PanGloss / ${kind}: no word was parsed (not compared: $notCompared)") }
    }
    if ($m.ExitCode -ne 0 -and -not $m.StoppedAtLimit -and -not $m.HitCap) { Add-Note $row "pangloss exit $($m.ExitCode): see $($g.Name)/pangloss-$tag.stderr" }
    if ($NoRow) { return $row }
    Add-Row $row
}

function Write-WordsFile([string]$path, $list) {
    [IO.File]::WriteAllText($path, (($list -join "`n") + "`n"), [Text.UTF8Encoding]::new($false))
}

function Read-ParseElapsed([string]$stderrFile) {
    # PanGloss prints 'PARSEELAPSED ... elapsed_ms=N' on stderr: the parse phase alone, without loading.
    $hit = Select-String -LiteralPath $stderrFile -Pattern '^PARSEELAPSED\t.*\belapsed_ms=([\d.]+)' | Select-Object -First 1
    if ($hit) { [double]::Parse($hit.Matches[0].Groups[1].Value, $inv) }
}

function Invoke-ParseOnly($g, [string]$grammarFile, $words, [int]$k, $cmpRow) {
    # The parse-only row: one pass over the $k words HermitCrab tried, on as many cores as HermitCrab had. parse_ms is the
    # median elapsed parse time of the runs; the other cells are that run's.
    $dir = Join-Path $OutDir $g.Name
    $cores = [int]$cmpRow.cpus
    $file = Join-Path $dir 'words-parse-only.txt'
    Write-WordsFile $file @($words | Select-Object -First $k)
    $runs = [System.Collections.Generic.List[object]]::new()
    $wanted = $script:MeasureRuns
    while ($runs.Count -lt $wanted) {
        $row = Invoke-PanGloss $g $grammarFile $file 'parse-only' 'parse-only' 'hermitcrab' $k -NoRow -threads $cores
        $ms = Read-ParseElapsed (Join-Path $dir 'pangloss-parse-only.stderr')
        if ($row.final -ne $true -or $null -eq $ms) { break }
        $runs.Add([pscustomobject]@{ Row = $row; Ms = $ms })
        if ($runs.Count -eq 1 -and $ms -gt $script:SingleRunMs) { $wanted = 1 }
    }
    if ($runs.Count -eq $wanted) {
        $sorted = @($runs | Sort-Object Ms)
        $median = $sorted[[math]::Floor($sorted.Count / 2)]
        $row = $median.Row
        $row.parse_ms = $median.Ms
        $row.runs = $runs.Count
        $row.parse_spread = if ($median.Ms -gt 0) { [math]::Round(($sorted[-1].Ms - $sorted[0].Ms) / $median.Ms, 3) } else { '' }
        Add-Note $row "one pass over the $k words HermitCrab tried on $cores cores; parse ms is the median elapsed parse time of $($runs.Count) run(s): $(($runs | ForEach-Object { $_.Ms.ToString($inv) }) -join ', '); cpu ms is that run's processor time, loading included"
    } else {
        $row.parse_ms = ''
        Add-Note $row "a parse-only run did not end cleanly or reported no parse time: see $($g.Name)/pangloss-parse-only.stderr"
    }
    [void](Add-Row $row)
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
    $pgRow = Invoke-PanGloss $g $hcXml $pgWords $tag $(if ($limited) { 'matched' } else { 'all-words' }) 'hermitcrab' $attempted $prefix
    $tsv = Join-Path $dir "pangloss-$tag.tsv"
    $machine = @(Read-BaselineWords $Baseline $entry)
    if ($attempted -gt 0) { Invoke-ParseOnly $g $hcXml $words $attempted $cmpRow }
    if ($machine.Count -eq 0 -or -not (Test-Path -LiteralPath $tsv)) { Add-Note $pgRow 'no word-by-word join: the baseline has no per-word file for this grammar or PanGloss wrote no TSV'; Write-Results; return }
    $j = Join-BaselineWords $machine $tsv
    $out = Join-Path $dir 'join.tsv'
    $lines = @("index`tmachine_status`tmachine_parses`tmachine_ms`tpangloss_status`tpangloss_parses`tpangloss_ms") + @($j.Rows | ForEach-Object { "$($_.Index)`t$($_.MachineStatus)`t$($_.MachineParses)`t$($_.MachineMs)`t$($_.PanGlossStatus)`t$($_.PanGlossParses)`t$($_.PanGlossMs)" })
    [IO.File]::WriteAllText($out, (($lines -join "`n") + "`n"), [Text.UTF8Encoding]::new($false))
    $machineSkip = if ($j.MachineUnfinished -or $j.MachineErrored) { " (Machine unfinished: $($j.MachineUnfinished), errored: $($j.MachineErrored))" } else { '' }
    Add-Note $pgRow "join with the baseline ($($g.Name)/join.tsv): $($j.Compared) of $($j.Words) words finished by both$machineSkip; same parse count on $($j.Same), Machine more on $($j.MachineMore), PanGloss more on $($j.PanGlossMore)"
    Write-Results
}

function Invoke-Grammar($g) {
    $dir = Join-Path $OutDir $g.Name
    New-Item -ItemType Directory -Force $dir | Out-Null
    $words = @(Read-WordsFile $g.Words)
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
            Remove-Item (Join-Path $dir 'hc-words.tsv') -ErrorAction SilentlyContinue
            $m = Invoke-Measured -Exe 'dotnet' -Arguments @($hcRunnerDll, $hcXml, $wordsFile, '--cpus', "$script:CpusEffective", '--limit-ms', "$limitMs", '--result', $resultJson, '--words-out', (Join-Path $dir 'hc-words.tsv')) `
                -StdoutFile (Join-Path $dir 'hc.stdout') -StderrFile (Join-Path $dir 'hc.stderr') -KillAfterMs ($limitMs + 30000) `
                -Environment @{ DOTNET_gcServer = '0'; DOTNET_TieredPGO = '1' } `
                -Cpus $script:CpusEffective -MemoryCapGB $MemoryCapGB -CapMethod $script:CapMethod -OuterCgroupEvents $script:OuterCgroupEvents -ContestedCores $ContestedCores
            Set-Measured $row $m
            if (Test-Path $resultJson) {
                $r = Get-Content -Raw $resultJson | ConvertFrom-Json
                $row.words_total = $r.words_total; $row.words_attempted = $r.words_attempted; $row.words_finished = $r.words_finished; $row.parses = $r.parses
                $row.words_errored = $r.words_errored
                $row.gc_ms = $r.gc_pause_ms
                # A cap hit during load never reached parsing, so it has no parse time.
                # The runner's own parse clock: the process's start and exit are not parsing.
                if (-not ($r.PSObject.Properties['oom_phase'] -and $r.oom_phase -eq 'load')) { $row.load_ms = $r.load_ms; $row.parse_ms = $r.parse_ms }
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
            if ($MatchBaseline) {
                $row.refused = Get-FreshRefusal $baselineEntries[$g.Name] $Baseline $row (Join-Path $dir 'hc-words.tsv')
                if ($row.refused) { Add-Note $row "refused: $($row.refused)" }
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
                    -StdoutFile (Join-Path $dir 'xample.stdout') -StderrFile (Join-Path $dir 'xample.stderr') -KillAfterMs $limitMs `
                    -Cpus $script:CpusEffective -MemoryCapGB $MemoryCapGB -CapMethod $script:CapMethod -OuterCgroupEvents $script:OuterCgroupEvents -ContestedCores $ContestedCores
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
    # After a cap hit it shows what PanGloss did on the same words within the cap.
    if ($cmpRow -and ($cmpRow.stopped_at_limit -eq $true -or $cmpRow.hit_memory_cap -eq $true) -and $matchedWords -gt 0) {
        $mw = Join-Path $dir 'words-matched.txt'
        [IO.File]::WriteAllText($mw, ((@($words | Select-Object -First $matchedWords) -join "`n") + "`n"), [Text.UTF8Encoding]::new($false))
        $prefix = ("matched to the {0} words {1} attempted" -f $matchedWords, $cmpRow.engine)
        [void](Invoke-PanGloss $g $pgGrammar $mw 'matched' 'matched' $cmpKind $matchedWords $prefix)
    }

    if ($cmpRow -and $cmpKind -eq 'hermitcrab' -and $matchedWords -gt 0) {
        Invoke-ParseOnly $g $pgGrammar $words $matchedWords $cmpRow
    }
}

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

Write-Results
Write-Host ''
Write-Host (Format-Results)
Write-Host "Wrote $csv and $mdPath"
if ($failures.Count) { Write-Host "$($failures.Count) error(s), see the Errors section above." -ForegroundColor Red; exit 1 }
