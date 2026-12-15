# Pure logic for instruction-compare.ps1: nothing here starts a process or touches a trace, so rust/tools/tests/instruction-compare.tests.ps1 can cover it.

function Read-BatchSignatures {
    # idx -> "status<TAB>signature" for every result row of a batch TSV; the word column is never kept.
    param([Parameter(Mandatory)][string]$Path)
    $rows = @{}
    foreach ($line in [System.IO.File]::ReadAllLines($Path)) {
        $f = $line.Split("`t")
        if ($f.Count -lt 5 -or $f[2] -eq 'STARTED') { continue }
        $idx = 0
        if (-not [int]::TryParse($f[0], [ref]$idx)) { throw "a result row has a non-numeric index field (row $($rows.Count + 1)); batch output is not in the expected format" }
        $rows[$idx] = "$($f[3])`t$($f[4])"
    }
    return $rows
}

function Compare-BatchSignatures {
    # How many word indices differ in status or signature, counting an index present on one side only.
    param([Parameter(Mandatory)][hashtable]$Before, [Parameter(Mandatory)][hashtable]$After)
    $keys = @($Before.Keys) + @($After.Keys) | Sort-Object -Unique
    $differ = 0
    foreach ($k in $keys) {
        if (-not $Before.ContainsKey($k) -or -not $After.ContainsKey($k) -or $Before[$k] -ne $After[$k]) { $differ++ }
    }
    return [PSCustomObject]@{ Words = @($keys).Count; Differ = $differ }
}

function Get-NetInstructions {
    # Each round's full run minus the same round's empty-list run on that side, so start-up noise stays in the per-round spread the test sees.
    param([Parameter(Mandatory)][double[]]$Full, [Parameter(Mandatory)][double[]]$Empty)
    if ($Full.Count -ne $Empty.Count) { throw "each round needs one empty-list run per full run ($($Full.Count) full, $($Empty.Count) empty)" }
    return [double[]]@(for ($i = 0; $i -lt $Full.Count; $i++) { $Full[$i] - $Empty[$i] })
}

function Get-LogGamma {
    # Lanczos approximation (g = 7, n = 9), accurate to about 15 digits for x > 0.
    param([Parameter(Mandatory)][double]$X)
    $c = @(0.99999999999980993, 676.5203681218851, -1259.1392167224028, 771.32342877765313, -176.61502916214059,
        12.507343278686905, -0.13857109526572012, 9.9843695780195716e-6, 1.5056327351493116e-7)
    if ($X -lt 0.5) { return [Math]::Log([Math]::PI / [Math]::Abs([Math]::Sin([Math]::PI * $X))) - (Get-LogGamma (1.0 - $X)) }
    $x1 = $X - 1.0
    $sum = $c[0]
    for ($i = 1; $i -lt 9; $i++) { $sum += $c[$i] / ($x1 + $i) }
    $tt = $x1 + 7.5
    return 0.5 * [Math]::Log(2 * [Math]::PI) + ($x1 + 0.5) * [Math]::Log($tt) - $tt + [Math]::Log($sum)
}

function Get-RegularizedBeta {
    # I_x(a, b) by Lentz's continued fraction, using the symmetry I_x(a,b) = 1 - I_(1-x)(b,a) where the fraction converges slowly.
    param([Parameter(Mandatory)][double]$X, [Parameter(Mandatory)][double]$A, [Parameter(Mandatory)][double]$B)
    if ($X -le 0) { return 0.0 }
    if ($X -ge 1) { return 1.0 }
    if ($X -gt ($A + 1.0) / ($A + $B + 2.0)) { return 1.0 - (Get-RegularizedBeta (1.0 - $X) $B $A) }
    $front = [Math]::Exp((Get-LogGamma ($A + $B)) - (Get-LogGamma $A) - (Get-LogGamma $B) + $A * [Math]::Log($X) + $B * [Math]::Log(1.0 - $X)) / $A
    $tiny = 1e-300
    $f = 1.0; $cc = 1.0; $d = 0.0
    for ($i = 0; $i -le 400; $i++) {
        $m = [Math]::Floor($i / 2)
        if ($i -eq 0) { $num = 1.0 }
        elseif ($i % 2 -eq 0) { $num = ($m * ($B - $m) * $X) / (($A + 2.0 * $m - 1.0) * ($A + 2.0 * $m)) }
        else { $num = - (($A + $m) * ($A + $B + $m) * $X) / (($A + 2.0 * $m) * ($A + 2.0 * $m + 1.0)) }
        $d = 1.0 + $num * $d
        if ([Math]::Abs($d) -lt $tiny) { $d = $tiny }
        $d = 1.0 / $d
        $cc = 1.0 + $num / $cc
        if ([Math]::Abs($cc) -lt $tiny) { $cc = $tiny }
        $step = $cc * $d
        $f *= $step
        if ([Math]::Abs(1.0 - $step) -lt 1e-14) { return $front * ($f - 1.0) }
    }
    throw "the incomplete beta function did not converge (x=$X, a=$A, b=$B)"
}

function Get-StudentTCritical {
    # Two-sided critical t for degrees of freedom $Df (fractional allowed): the t whose two tails together hold 1 - Confidence.
    param([Parameter(Mandatory)][double]$Df, [double]$Confidence = 0.95)
    if ($Df -le 0 -or [double]::IsNaN($Df)) { throw "degrees of freedom must be positive (got $Df)" }
    $alpha = 1.0 - $Confidence
    $lo = 0.0; $hi = 1.0
    while ((Get-RegularizedBeta ($Df / ($Df + $hi * $hi)) ($Df / 2.0) 0.5) -gt $alpha) { $hi *= 2.0; if ($hi -gt 1e7) { throw "no critical t below 1e7 for df $Df" } }
    for ($i = 0; $i -lt 200 -and ($hi - $lo) -gt 1e-12 * $hi; $i++) {
        $mid = ($lo + $hi) / 2.0
        if ((Get-RegularizedBeta ($Df / ($Df + $mid * $mid)) ($Df / 2.0) 0.5) -gt $alpha) { $lo = $mid } else { $hi = $mid }
    }
    return ($lo + $hi) / 2.0
}

function Get-WelchInterval {
    # Welch's t interval for mean(After) - mean(Before), in percent of mean(Before); before is treated as the fixed reference level.
    param([Parameter(Mandatory)][double[]]$Before, [Parameter(Mandatory)][double[]]$After, [double]$Confidence = 0.95)
    $nb = $Before.Count; $na = $After.Count
    if ($nb -lt 2 -or $na -lt 2) { throw 'each side needs at least 2 values for a variance' }
    $mb = ($Before | Measure-Object -Average).Average
    $ma = ($After | Measure-Object -Average).Average
    $vb = (($Before | ForEach-Object { ($_ - $mb) * ($_ - $mb) } | Measure-Object -Sum).Sum) / ($nb - 1)
    $va = (($After | ForEach-Object { ($_ - $ma) * ($_ - $ma) } | Measure-Object -Sum).Sum) / ($na - 1)
    $sb = $vb / $nb; $sa = $va / $na
    $se = [Math]::Sqrt($sb + $sa)
    # Both sides without spread (pinned callgrind repeats): the difference is exact, so the interval is a point and df is unbounded.
    if ($se -eq 0) { $df = [double]::PositiveInfinity; $tc = 0.0 }
    else {
        $df = ($sb + $sa) * ($sb + $sa) / ($sb * $sb / ($nb - 1) + $sa * $sa / ($na - 1))
        $tc = Get-StudentTCritical -Df $df -Confidence $Confidence
    }
    $scale = 100.0 / $mb
    $delta = ($ma - $mb) * $scale
    $half = $tc * $se * $scale
    return [PSCustomObject]@{ DeltaPercent = $delta; LowPercent = $delta - $half; HighPercent = $delta + $half; Df = $df; TCritical = $tc; StdErrPercent = $se * $scale }
}

function Get-VerdictFromInterval {
    # GO and regression need the interval to exclude zero and the point change to reach the minimum effect; no change needs the whole interval inside it.
    param([Parameter(Mandatory)][double]$DeltaPercent, [Parameter(Mandatory)][double]$LowPercent, [Parameter(Mandatory)][double]$HighPercent, [double]$MinPercent = 0.5)
    if ($HighPercent -lt 0 -and $DeltaPercent -le -$MinPercent) { return 'GO' }
    if ($LowPercent -gt 0 -and $DeltaPercent -ge $MinPercent) { return 'NO-GO (regression)' }
    if ($LowPercent -gt -$MinPercent -and $HighPercent -lt $MinPercent) { return 'NO-GO (no change)' }
    return 'INCONCLUSIVE'
}

function Get-InstructionVerdict {
    # $BeforeNet / $AfterNet are per-round parse counts (full minus that round's empty run); see Get-NetInstructions.
    param(
        [Parameter(Mandatory)][double[]]$BeforeNet,
        [Parameter(Mandatory)][double[]]$AfterNet,
        [Parameter(Mandatory)][int]$DifferingWords,
        [double]$MinPercent = 0.5,
        [double]$Confidence = 0.95,
        [string]$Problem = ''
    )
    $refuse = { param($why) [PSCustomObject]@{ Refused = $true; Reason = $why; Verdict = 'REFUSED'; DeltaPercent = $null; LowPercent = $null; HighPercent = $null; Df = $null } }
    if ($Problem) { return & $refuse $Problem }
    if ($DifferingWords -gt 0) { return & $refuse "$DifferingWords word(s) differ in status or signature between the binaries; an instruction count compares only identical parses" }
    if ($BeforeNet.Count -lt 2 -or $AfterNet.Count -lt 2) { return & $refuse 'each side needs at least 2 measured runs to estimate run-to-run variance' }
    if (@($BeforeNet + $AfterNet | Where-Object { $_ -le 0 }).Count -gt 0) { return & $refuse 'a run counted no instructions beyond its round''s empty-list run, so its parse count is meaningless' }
    $ci = Get-WelchInterval -Before $BeforeNet -After $AfterNet -Confidence $Confidence
    $verdict = Get-VerdictFromInterval -DeltaPercent $ci.DeltaPercent -LowPercent $ci.LowPercent -HighPercent $ci.HighPercent -MinPercent $MinPercent
    return [PSCustomObject]@{ Refused = $false; Reason = $null; Verdict = $verdict; DeltaPercent = $ci.DeltaPercent; LowPercent = $ci.LowPercent; HighPercent = $ci.HighPercent; Df = $ci.Df }
}

function Assert-PmcTasksPresent {
    param([string[]]$Found = @(), [string[]]$Required = @('PanGloss PMC Start', 'PanGloss PMC Stop'), [string]$TaskPath = '\PanGloss\')
    $missing = @($Required | Where-Object { $Found -notcontains $_ })
    if ($missing.Count -gt 0) {
        throw "PMC scheduled task(s) absent under ${TaskPath}: $($missing -join ', '). Without them no instruction count exists; an administrator installs them with rust/tools/pmc-setup.ps1 -Install, and this tool will not fall back to wall time or work_steps."
    }
}

function Invoke-PmcTask {
    # Runs one PMC scheduled task and waits for it to finish; throws on a nonzero result or a timeout.
    param([Parameter(Mandatory)][string]$Name, [Parameter(Mandatory)][int]$TimeoutSec, [string]$TaskPath = '\PanGloss\')
    $before = (Get-ScheduledTaskInfo -TaskPath $TaskPath -TaskName $Name).LastRunTime
    Start-ScheduledTask -TaskPath $TaskPath -TaskName $Name
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 500
        $state = (Get-ScheduledTask -TaskPath $TaskPath -TaskName $Name).State
        $info = Get-ScheduledTaskInfo -TaskPath $TaskPath -TaskName $Name
        if ($state -ne 'Running' -and $info.LastRunTime -gt $before) {
            if ($info.LastTaskResult -ne 0) { throw "$Name failed: result 0x$('{0:X}' -f $info.LastTaskResult)" }
            return
        }
    }
    throw "$Name did not finish within $TimeoutSec s"
}

function Get-WprTempTraces {
    # File-mode WPR writes its trace to a temp file until the Stop task moves it; a killed run leaves it behind (13 GB once).
    param([string[]]$Dirs = @($env:TEMP, $env:TMP, 'H:\temp') )
    @($Dirs | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -Unique |
        ForEach-Object { Get-ChildItem -LiteralPath $_ -Filter 'WPR_initiated_*.etl' -File -ErrorAction SilentlyContinue } |
        ForEach-Object { "$($_.FullName) ($([Math]::Round($_.Length / 1MB)) MB)" })
}

function Assert-NoActiveWprSession {
    # Refuses on a live WPR session and never cancels it, because it may be another run's trace.
    param([string[]]$Listing = @(), [string[]]$TempTraces = @())
    $sessions = @($Listing | Where-Object { $_ -match 'WPR_initiated|WPR System Collector|NT Kernel Logger' } | ForEach-Object { $_.Trim() })
    if ($sessions.Count -eq 0) { return }
    $msg = "a WPR session is already active: $($sessions -join ' | '). It may be another run's live trace, so this tool will not cancel it. If you are sure nothing uses it, an elevated shell cancels it with: wpr.exe -cancel"
    if ($TempTraces.Count -gt 0) { $msg += ". Leftover temp trace file(s) to delete after cancelling: $($TempTraces -join '; ')" }
    throw $msg
}

function Invoke-PmcCollection {
    # Stop runs after any exception or Ctrl+C once Start was attempted, so no WPR session is left recording.
    param([Parameter(Mandatory)][scriptblock]$Start, [Parameter(Mandatory)][scriptblock]$Stop, [Parameter(Mandatory)][scriptblock]$Body)
    $runError = $null
    try {
        & $Start
        & $Body
    } catch {
        $runError = $_
        throw
    } finally {
        try { & $Stop } catch {
            if ($runError) { throw "$($runError.Exception.Message); additionally the PMC Stop task failed: $($_.Exception.Message)" }
            throw
        }
    }
}

function Get-MarkCandidateThreads {
    # The threads instruction_compare_etl.py counts as phase-mark candidates: other than the busiest, a total in its 51M to 69M band. Index is the position in creation order.
    param([Parameter(Mandatory)][AllowEmptyCollection()][double[]]$ThreadInstructions, [double]$Min = 51e6, [double]$Max = 69e6)
    if ($ThreadInstructions.Count -eq 0) { return @() }
    $busiest = [array]::IndexOf($ThreadInstructions, ($ThreadInstructions | Measure-Object -Maximum).Maximum)
    return @(0..($ThreadInstructions.Count - 1) | Where-Object { $_ -ne $busiest -and $ThreadInstructions[$_] -ge $Min -and $ThreadInstructions[$_] -le $Max } | ForEach-Object { [PSCustomObject]@{ Index = $_; Instructions = $ThreadInstructions[$_] } })
}

function Assert-TraceIntact {
    # $Report is the JSON object instruction_compare_etl.py prints; $Pids are the processes whose counts are used.
    param([Parameter(Mandatory)]$Report, [Parameter(Mandatory)][int[]]$Pids, [switch]$RequirePhase)
    if ($Report.rc -ne 0) { throw "trace processing returned $($Report.rc); the trace is unreadable" }
    if ($Report.events_lost -gt 0 -or $Report.buffers_lost -gt 0) {
        throw "trace lost events ($($Report.events_lost) events, $($Report.buffers_lost) buffers); the counts would be short by an unknown amount"
    }
    if ($Report.callback_errors -gt 0) { throw "$($Report.callback_errors) trace event(s) failed to process; the counts would be short by an unknown amount" }
    if ($Report.switches -le 0 -or $Report.counters -lt 1) { throw 'trace carries no counter values on context switches; the PMC tasks did not record hardware counters' }
    if ($Report.counters -ne 1) { throw "trace records $($Report.counters) counters per switch; the reader takes only the first, which need not be InstructionRetired. pg.wprp must name exactly one counter" }
    if ($Report.gaps_on_target -gt 0) { throw "$($Report.gaps_on_target) context-switch gap(s) touched a measured process; its instruction count is incomplete" }
    foreach ($p in $Pids) {
        if ([double]$Report.instructions."$p" -le 0) { throw "no instructions attributed to measured pid $p; the trace missed the process" }
        if ($RequirePhase) {
            if ([int]$Report.phase."$p" -ne 2) {
                $cands = @(Get-MarkCandidateThreads -ThreadInstructions ([double[]]@($Report.thread_instructions."$p")))
                $named = if ($cands.Count -eq 2) { 'two candidate threads were found but the phase did not run through them in order' }
                    else { "$($cands.Count) candidate thread(s) in the marker band: " + $(if ($cands.Count -eq 0) { 'none' } else { (($cands | ForEach-Object { "thread #$($_.Index) ($('{0:N0}' -f $_.Instructions) instructions)" }) -join ', ') }) + '; a parse thread that lands in the band is indistinguishable by size' }
                throw "pid $p did not run both phase marks (reached phase $($Report.phase."$p") of 2; thread totals $(@($Report.thread_instructions."$p") -join ', ')); the parse phase cannot be cut from the load. The reader needs exactly two threads of 51M to 69M instructions besides the busiest; $named. Is the binary's batch --phase-marks working, and is the word list a plain one-word-per-line list (batch skips a line holding a TAB, so the run parses nothing)?"
            }
            if ([double]$Report.parse_instructions."$p" -le 0) { throw "no instructions attributed to the parse phase of pid $p" }
        }
    }
}

function Get-LoadRatioProblem {
    # Subtraction only: the parse count is a small difference of two large runs, so when the start-up is many times the parse its noise decides the verdict. $null when the ratio is acceptable.
    param([Parameter(Mandatory)][double]$Startup, [Parameter(Mandatory)][double]$Parse, [double]$MaxRatio = 4)
    if ($Parse -le 0) { return "the parse count ($('{0:N0}' -f $Parse)) is not positive beside a start-up of $('{0:N0}' -f $Startup) instructions" }
    $ratio = $Startup / $Parse
    if ($ratio -gt $MaxRatio) { return ('grammar load is {0:0.0} times the parse ({1:N0} against {2:N0} instructions); above {3:0.#} times the start-up noise decides the figure and the subtraction cannot resolve a change. Use binaries that list batch --phase-marks (PMC) or run callgrind, which count the parse directly' -f $ratio, $Startup, $Parse, $MaxRatio) }
    return $null
}

function Get-CallgrindParseArguments {
    # parse_word_run is the body every parse path runs and is too large to inline; the thin parse_word_opts wrapper is inlined by fat LTO, so toggling on it collects nothing.
    return @('--collect-atstart=no', '--toggle-collect=*parse_word_run*')
}

function Get-CallgrindPinEnvironment {
    # Instruction counts must not depend on wall time: mimalloc purges freed arenas once a clock delay passes, and callgrind's slowdown moves that point (one binary varied 0.006% between identical runs; -1 never purges).
    param([Parameter(Mandatory)][string]$Shim)
    return [ordered]@{ LD_PRELOAD = $Shim; MIMALLOC_PURGE_DELAY = '-1' }
}

function Invoke-WithEnvironment {
    # Runs $Body with the given environment variables set and restores the previous values (or removes them) afterwards.
    param([Parameter(Mandatory)][System.Collections.IDictionary]$Environment, [Parameter(Mandatory)][scriptblock]$Body)
    $saved = @{}
    foreach ($k in $Environment.Keys) { $saved[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $Environment[$k]) }
    try { & $Body } finally { foreach ($k in $saved.Keys) { [Environment]::SetEnvironmentVariable($k, $(if ($null -eq $saved[$k]) { [NullString]::Value } else { $saved[$k] })) } }
}

function Get-CallgrindTotal {
    param([Parameter(Mandatory)][AllowEmptyString()][string[]]$Lines)
    $summary = $null
    foreach ($line in $Lines) {
        if ($line -like 'totals:*') { return [double](($line -split '\s+')[1]) }
        if ($line -like 'summary:*' -and $null -eq $summary) { $summary = [double](($line -split '\s+')[1]) }
    }
    if ($null -eq $summary) { throw 'callgrind output has neither a totals nor a summary line' }
    return $summary
}

function ConvertTo-ArgumentString {
    param([Parameter(Mandatory)][string[]]$Arguments)
    return ($Arguments | ForEach-Object { if ($_ -match '[\s"]') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ } }) -join ' '
}

function New-MeasurementPlan {
    # Alternating order: round 1 runs Before first, round 2 After first, and so on; each side runs an empty-list and a full-list job per round, or only the full-list job when the parse phase is counted directly.
    param([Parameter(Mandatory)][int]$Repeats, [switch]$NoStartup)
    $plan = @()
    for ($round = 1; $round -le $Repeats; $round++) {
        $sides = if ($round % 2 -eq 1) { @('before', 'after') } else { @('after', 'before') }
        foreach ($side in $sides) {
            foreach ($kind in $(if ($NoStartup) { @('full') } else { @('empty', 'full') })) { $plan += [PSCustomObject]@{ Round = $round; Side = $side; Kind = $kind } }
        }
    }
    return $plan
}

function Get-RunTag {
    # Neutral, equal-length side labels: 'before'/'after' in the output path biased a self-comparison about 1% (docs/design/parse-cost.md).
    param([Parameter(Mandatory)][int]$Grammar, [Parameter(Mandatory)][int]$Round, [Parameter(Mandatory)][ValidateSet('before', 'after')][string]$Side, [Parameter(Mandatory)][string]$Kind)
    $label = @{ before = 'sideA'; after = 'sideB' }[$Side]
    return "g$Grammar-r$Round-$label-$Kind"
}

function Assert-DistinctPids {
    param([Parameter(Mandatory)][int[]]$Pids)
    $dup = @($Pids | Group-Object | Where-Object Count -gt 1)
    if ($dup.Count -gt 0) { throw "$($dup.Count) process id(s) were used by more than one run; their instructions would merge in the trace" }
}

function Get-ComparabilityProblem {
    # $null when the two result sets are comparable, otherwise the reason they are not.
    param([int]$Words, [int]$SkippedBefore, [int]$SkippedAfter, [int]$RowsBefore, [int]$RowsAfter, [int]$InputWords)
    if ($Words -eq 0) { return 'no words were compared' }
    if ($SkippedBefore + $SkippedAfter -gt 0) { return "$($SkippedBefore + $SkippedAfter) result row(s) are SKIPPED, so those words were never parsed" }
    if ($RowsBefore -ne $InputWords -or $RowsAfter -ne $InputWords) { return "result rows ($RowsBefore before, $RowsAfter after) do not match the $InputWords input word(s)" }
    return $null
}

function Test-RepeatsIdentical {
    # Exact by default; RelativeTolerance is the allowed (max - min) / min, for callgrind runs whose pinned residue is not zero.
    param([Parameter(Mandatory)][double[]]$Values, [double]$RelativeTolerance = 0)
    if (@($Values | Select-Object -Unique).Count -le 1) { return $true }
    $min = ($Values | Measure-Object -Minimum).Minimum
    return $min -gt 0 -and (($Values | Measure-Object -Maximum).Maximum - $min) / $min -le $RelativeTolerance
}

function Get-VerdictExitCode {
    # 0 every grammar GO; 10 any NO-GO; 11 any INCONCLUSIVE (wins over 10: rerun with more repeats before reading the rest); 3 any refused (wins); 2 is reserved for whole-run refusals.
    param([Parameter(Mandatory)][string[]]$Verdicts)
    if ($Verdicts -contains 'REFUSED') { return 3 }
    if ($Verdicts -contains 'INCONCLUSIVE') { return 11 }
    if (@($Verdicts | Where-Object { $_ -ne 'GO' }).Count -gt 0) { return 10 }
    return 0
}
function Test-DescribesBatchFlag {
    # $DescribeJson: stdout of `pangloss --describe` ($null or unparsable for a binary without it); true when its batch command lists $Flag.
    param([AllowNull()][string]$DescribeJson, [Parameter(Mandatory)][string]$Flag)
    if (-not $DescribeJson) { return $false }
    try { $doc = $DescribeJson | ConvertFrom-Json } catch { return $false }
    $batch = @($doc.commands | Where-Object { $_.name -eq 'batch' }) | Select-Object -First 1
    return [bool]($batch -and @($batch.flags | Where-Object { $_.name -eq $Flag }).Count -gt 0)
}

function Test-DescribesCommand {
    # $DescribeJson: stdout of `pangloss --describe`; true when it lists a command called $Name.
    param([AllowNull()][string]$DescribeJson, [Parameter(Mandatory)][string]$Name)
    if (-not $DescribeJson) { return $false }
    try { $doc = $DescribeJson | ConvertFrom-Json } catch { return $false }
    return @($doc.commands | Where-Object { $_.name -eq $Name }).Count -gt 0
}

function Read-ScreenSignatures {
    # index -> the row without its wordform: outcome, reason and any query answers, as compact JSON; the wordform is never kept.
    param([Parameter(Mandatory)][string]$Path)
    $rows = @{}
    foreach ($line in [System.IO.File]::ReadAllLines($Path)) {
        if ($line.Trim() -eq '') { continue }
        $row = $line | ConvertFrom-Json
        if ($row.type -ne 'screen-row') { throw "a screen row has type '$($row.type)', not 'screen-row'; screen output is not in the expected format" }
        $idx = [int]$row.index
        $row.PSObject.Properties.Remove('wordform')
        $row.PSObject.Properties.Remove('index')
        $rows[$idx] = ($row | ConvertTo-Json -Compress -Depth 8)
    }
    return $rows
}

function Read-ScreenSummary {
    # The few summary fields a screen comparison reports: cascade build status, row counts, and each query's status.
    param([Parameter(Mandatory)][string]$Path)
    $doc = [System.IO.File]::ReadAllText($Path) | ConvertFrom-Json
    $build = "$($doc.build.status)"
    if ($doc.build.reason) { $build += " ($($doc.build.reason))" }
    $queries = ''
    if ($doc.queries) { $queries = (($doc.queries.PSObject.Properties | ForEach-Object { "$($_.Name)=$($_.Value.status)" }) -join ',') }
    $refusedQueries = @()
    if ($doc.queries) { $refusedQueries = @($doc.queries.PSObject.Properties | Where-Object { $_.Value.status -eq 'refused' } | ForEach-Object Name) }
    return [PSCustomObject]@{ Build = $build; BuildStatus = "$($doc.build.status)"; RefusedQueries = $refusedQueries; Yes = $doc.counts.yes; No = $doc.counts.no; Undecided = $doc.counts.undecided; Queries = $queries }
}

function Resolve-ScreenSet {
    # Missing named and gate grammars refuse; an optional one missing under `all` is skipped with a note.
    param([Parameter(Mandatory)]$Manifest, [Parameter(Mandatory)][string]$Root, [Parameter(Mandatory)][string[]]$Names)
    $entries = @($Manifest.entries)
    $wanted = @()
    foreach ($n in $Names) {
        if ($n -eq 'gate') { $wanted += @($entries | Where-Object { $_.gate } | ForEach-Object { [PSCustomObject]@{ Entry = $_; Implicit = $false } }) }
        elseif ($n -eq 'all') { $wanted += @($entries | ForEach-Object { [PSCustomObject]@{ Entry = $_; Implicit = -not $_.gate } }) }
        else {
            $hit = @($entries | Where-Object { $_.name -eq $n })
            if ($hit.Count -ne 1) { throw "unknown screen grammar '$n'; the set lists: $(($entries | ForEach-Object name) -join ', '), or gate, all" }
            $wanted += [PSCustomObject]@{ Entry = $hit[0]; Implicit = $false }
        }
    }
    $out = [PSCustomObject]@{ Grammars = @(); Words = @(); Queries = @(); Notes = @() }
    $seen = @{}
    foreach ($w in $wanted) {
        $e = $w.Entry
        if ($seen.ContainsKey($e.name)) { continue }
        $seen[$e.name] = $true
        $dir = Join-Path $Root $e.name
        $g = Join-Path $dir $e.grammar
        $t = Join-Path $dir $e.words
        $q = if ($e.queries) { Join-Path $dir $e.queries } else { '' }
        $missing = @(@($g, $t) + $(if ($q) { @($q) } else { @() }) | Where-Object { -not (Test-Path -LiteralPath $_ -PathType Leaf) })
        if ($missing.Count -gt 0) {
            if ($w.Implicit) { $out.Notes += "SKIPPED $($e.name): not under the root ($($missing -join ', '))"; continue }
            throw "screen grammar '$($e.name)' is not complete under the root: missing $($missing -join ', ')"
        }
        Assert-ScreenPins -Entry $e -Grammar $g -Words $t -Queries $q
        $out.Grammars += $g; $out.Words += $t; $out.Queries += $q
    }
    if ($out.Grammars.Count -eq 0) { throw 'the set resolved to no grammar' }
    return $out
}

function Assert-ScreenPins {
    # The files a figure was taken on are the manifest's pins: a changed grammar, word list or queries file makes two runs incomparable, so a mismatch refuses and there is no flag to ignore it.
    param([Parameter(Mandatory)]$Entry, [Parameter(Mandatory)][string]$Grammar, [Parameter(Mandatory)][string]$Words, [string]$Queries = '')
    $repin = "If the change is intended, re-pin it in the same PR: Get-FileHash -Algorithm SHA256 <file> and the non-blank line count of the word list, into rust/tools/instruction-compare/screen-grammars.json. Figures taken on different files are not comparable."
    $check = {
        param([string]$What, [string]$Path, $Pin)
        if (-not $Pin) { throw "screen grammar '$($Entry.name)' has no sha256 pin for its $What in screen-grammars.json. $repin" }
        $actual = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne "$Pin".ToLowerInvariant()) { throw "screen grammar '$($Entry.name)': the $What file does not match its pin (sha256 $actual, pinned $Pin): $Path. $repin" }
    }
    & $check 'grammar' $Grammar $Entry.grammar_sha256
    & $check 'word list' $Words $Entry.words_sha256
    if ($Queries) { & $check 'queries' $Queries $Entry.queries_sha256 }
    $count = @([IO.File]::ReadLines($Words) | Where-Object { $_.Trim() -ne '' }).Count
    if ($count -ne [int]$Entry.word_count) { throw "screen grammar '$($Entry.name)': the word list has $count word(s), pinned $($Entry.word_count): $Words. $repin" }
}

function Get-ScreenBuildProblem {
    # $Summaries: objects with Label and the fields of Read-ScreenSummary, one per run (full and one-word, both sides). A refused or stopped cascade build, or a refused query, is not a measurement: the cost is that of a refusal.
    param([Parameter(Mandatory)][AllowEmptyCollection()][object[]]$Summaries)
    foreach ($m in $Summaries) {
        if ($m.BuildStatus -ne 'built') { return "$($m.Label): cascade build is '$($m.Build)', not 'built'; a refused build is never a measurement (every word is undecided and the cost is that of the refusal). Fix the arguments (a binary before #1146 needs --guess=false) or the grammar" }
        if (@($m.RefusedQueries).Count -gt 0) { return "$($m.Label): quer$(if (@($m.RefusedQueries).Count -eq 1) { 'y' } else { 'ies' }) refused ($(@($m.RefusedQueries) -join ', ')); a refused query is never a measurement" }
    }
    return $null
}

function Get-ScreenDiffNote {
    # Names the fields that differ for the first few rows whose signatures differ (never the word); $Max rows.
    param([Parameter(Mandatory)][hashtable]$Before, [Parameter(Mandatory)][hashtable]$After, [int]$Max = 3)
    $lines = @()
    foreach ($k in (@($Before.Keys) + @($After.Keys) | Sort-Object -Unique)) {
        if ($lines.Count -ge $Max) { break }
        if (-not $Before.ContainsKey($k)) { $lines += "row $($k): only after"; continue }
        if (-not $After.ContainsKey($k)) { $lines += "row $($k): only before"; continue }
        if ($Before[$k] -eq $After[$k]) { continue }
        $b = $Before[$k] | ConvertFrom-Json; $a = $After[$k] | ConvertFrom-Json
        $names = @($b.PSObject.Properties.Name) + @($a.PSObject.Properties.Name) | Sort-Object -Unique
        $parts = @()
        foreach ($n in $names) {
            $bv = if ($b.PSObject.Properties[$n]) { $b.$n | ConvertTo-Json -Compress -Depth 8 } else { '(absent)' }
            $av = if ($a.PSObject.Properties[$n]) { $a.$n | ConvertTo-Json -Compress -Depth 8 } else { '(absent)' }
            if ($bv -ne $av) { $parts += "$n $bv -> $av" }
        }
        $lines += "row ${k}: $($parts -join '; ')"
    }
    return $lines
}

function Get-AmortisedCosts {
    # Per-round cost of one side at $Words words: that round's build+load (one-word run) plus $Words times that round's per-word. $Net is full minus one-word run, which covers the whole list, so per-word is $Net / $ListWords (the words in the measured list, repeats included). Arrays are in round order.
    param([Parameter(Mandatory)][double[]]$Start, [Parameter(Mandatory)][double[]]$Net, [Parameter(Mandatory)][int]$Words, [Parameter(Mandatory)][int]$ListWords)
    if ($ListWords -lt 1) { throw "the measured list has $ListWords word(s); per-word cost needs at least one" }
    if ($Start.Count -ne $Net.Count) { throw "build+load has $($Start.Count) round(s) and per-word $($Net.Count); the amortised cost pairs them by round" }
    return [double[]]@(0..($Start.Count - 1) | ForEach-Object { $Start[$_] + $Words * ($Net[$_] / $ListWords) })
}

function Get-BreakEvenWords {
    # Word count at which build+load and per-word changes cancel: $null unless they move in opposite directions (means of the rounds).
    param([Parameter(Mandatory)][double[]]$StartBefore, [Parameter(Mandatory)][double[]]$StartAfter, [Parameter(Mandatory)][double[]]$NetBefore, [Parameter(Mandatory)][double[]]$NetAfter, [Parameter(Mandatory)][int]$ListWords)
    $db = ($StartAfter | Measure-Object -Average).Average - ($StartBefore | Measure-Object -Average).Average
    $dw = (($NetAfter | Measure-Object -Average).Average - ($NetBefore | Measure-Object -Average).Average) / $ListWords
    if ($db -eq 0 -or $dw -eq 0 -or [Math]::Sign($db) -eq [Math]::Sign($dw)) { return $null }
    return -$db / $dw
}

function Get-AmortisedVerdict {
    # A screen change is judged on cost(N) = build+load + N x per-word (Welch on per-round values), not on each component.
    param(
        [Parameter(Mandatory)][double[]]$StartBefore, [Parameter(Mandatory)][double[]]$StartAfter,
        [Parameter(Mandatory)][double[]]$NetBefore, [Parameter(Mandatory)][double[]]$NetAfter,
        [Parameter(Mandatory)][int]$ListWords, [int]$Words = 1000, [Parameter(Mandatory)][int]$DifferingWords, [double]$MinPercent = 0.5, [string]$Problem = ''
    )
    $b = Get-AmortisedCosts -Start $StartBefore -Net $NetBefore -Words $Words -ListWords $ListWords
    $a = Get-AmortisedCosts -Start $StartAfter -Net $NetAfter -Words $Words -ListWords $ListWords
    $v = Get-InstructionVerdict -BeforeNet $b -AfterNet $a -DifferingWords $DifferingWords -MinPercent $MinPercent -Problem $Problem
    $v | Add-Member -NotePropertyName Before -NotePropertyValue $b -PassThru | Add-Member -NotePropertyName After -NotePropertyValue $a -PassThru
}

function Get-ScreenOverallVerdict {
    # REFUSED in any component (build status, row differences, pins, per-word share) comes first; otherwise the amortised verdict decides. The component verdicts are information.
    param([Parameter(Mandatory)][string[]]$Verdicts, [Parameter(Mandatory)][string]$Amortised)
    if ($Verdicts -contains 'REFUSED' -or $Amortised -eq 'REFUSED') { return 'REFUSED' }
    return $Amortised
}

function Get-PerWordShareProblem {
    # Per-word is a difference of two large runs. Below $MinPercent of the full run (the lower side), its noise decides the figure; $null when the share is enough or -WordRepeat raised it.
    param([Parameter(Mandatory)][double]$SharePercent, [double]$MinPercent = 10, [switch]$Repeated, [switch]$Requests, [string]$RaiseFlag = '-TypoCount')
    if ($SharePercent -ge $MinPercent) { return $null }
    $why = 'per-word is only {0:0.0}% of the full run (the one-word run is {1:0.0}%); below {2:0.#}% the build''s noise decides the per-word figure' -f $SharePercent, (100 - $SharePercent), $MinPercent
    # suggest: -WordRepeat is refused (a repeated request hits the verdict cache), so the figure is raised with more typos.
    if ($Requests) { return "$why. Rerun with a larger $RaiseFlag until per-word is at least $MinPercent% of the full run (-WordRepeat is not valid for suggest or stems: a repeated request hits the session's caches)" }
    if ($Repeated) { return "$why even with -WordRepeat; raise it" }
    return "$why. Rerun with -WordRepeat N (a word's cost does not depend on the words before it) until per-word is at least $MinPercent% of the full run"
}

function Find-FileLine {
    # The first line of a file for which -Predicate (given $_ as the line text) is true, as @{ Number; Text }, else $null. The reader is closed on the way out: a foreach over ReadLines that returns early leaves the handle to the finalizer, and Windows then refuses to delete or rewrite the file.
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][scriptblock]$Predicate)
    $e = [IO.File]::ReadLines($Path).GetEnumerator()
    try {
        $n = 0
        while ($e.MoveNext()) {
            $n++
            if (@(& $Predicate $e.Current)[0]) { return [PSCustomObject]@{ Number = $n; Text = $e.Current } }
        }
    } finally { $e.Dispose() }
    return $null
}

function Get-TabbedWordLine {
    # `pangloss batch` reads one word per line and does not split on TAB; a line holding one is skipped unparsed. Returns "line N" text for the first such line, else $null.
    param([Parameter(Mandatory)][string]$Path)
    $hit = Find-FileLine -Path $Path -Predicate { param($l) $l.Contains("`t") }
    if ($hit) { return "line $($hit.Number)" }
    return $null
}

function Read-BatchCompleteLine {
    # The counts `batch` prints on stderr: "batch complete: N words parsed (M skipped), ...". $null when the line is absent.
    param([Parameter(Mandatory)][string]$Path)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $null }
    $hit = Find-FileLine -Path $Path -Predicate { param($l) $l -match 'batch complete: (\d+) words parsed \((\d+) skipped\)' }
    if (-not $hit) { return $null }
    $null = $hit.Text -match 'batch complete: (\d+) words parsed \((\d+) skipped\)'
    return [PSCustomObject]@{ Parsed = [int]$Matches[1]; Skipped = [int]$Matches[2] }
}

function Get-BatchRunProblem {
    # A batch run that skipped any word, or parsed other than the list's size, measured nothing about parsing. $null when every run parsed the whole list.
    param([Parameter(Mandatory)][AllowEmptyCollection()][object[]]$Runs)
    foreach ($r in $Runs) {
        if ($null -eq $r.Counts) { return "$($r.Label): no 'batch complete: N words parsed (M skipped)' line on stderr, so the run cannot be shown to have parsed its list" }
        if ($r.Counts.Skipped -gt 0) { return "$($r.Label): batch skipped $($r.Counts.Skipped) word(s) (parsed $($r.Counts.Parsed)); a skipped word is read but never parsed, so its cost says nothing about parsing. A line holding a TAB is skipped: use cut -f1 on a word<TAB>count list" }
        if ($r.Counts.Parsed -ne $r.InputWords) { return "$($r.Label): batch parsed $($r.Counts.Parsed) word(s) but the list has $($r.InputWords)" }
    }
    return $null
}

# ---- -Command suggest: typo generation and answer comparison ----

if (-not ('PgTypo' -as [type])) {
    Add-Type -Language CSharp -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Text;

public sealed class PgTypoRng {
    private ulong s;
    public PgTypoRng(ulong seed) { s = seed; }
    public ulong Next() {
        unchecked {
            s += 0x9E3779B97F4A7C15UL;
            ulong z = s;
            z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9UL;
            z = (z ^ (z >> 27)) * 0x94D049BB133111EBUL;
            return z ^ (z >> 31);
        }
    }
    public int Below(int n) { return (int)(Next() % (ulong)n); }
}

public static class PgTypo {
    public static int[] CodePoints(string s) {
        var l = new List<int>();
        for (int i = 0; i < s.Length; i++) {
            int cp = char.ConvertToUtf32(s, i);
            if (char.IsHighSurrogate(s[i])) i++;
            l.Add(cp);
        }
        return l.ToArray();
    }
    public static string FromCodePoints(int[] a) {
        var sb = new StringBuilder();
        foreach (int c in a) sb.Append(char.ConvertFromUtf32(c));
        return sb.ToString();
    }
    public static int Osa(int[] a, int[] b) {
        var d = new int[a.Length + 1, b.Length + 1];
        for (int i = 0; i <= a.Length; i++) d[i, 0] = i;
        for (int j = 0; j <= b.Length; j++) d[0, j] = j;
        for (int i = 1; i <= a.Length; i++) {
            for (int j = 1; j <= b.Length; j++) {
                int cost = a[i - 1] != b[j - 1] ? 1 : 0;
                d[i, j] = Math.Min(Math.Min(d[i - 1, j] + 1, d[i, j - 1] + 1), d[i - 1, j - 1] + cost);
                if (i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1]) d[i, j] = Math.Min(d[i, j], d[i - 2, j - 2] + 1);
            }
        }
        return d[a.Length, b.Length];
    }
    private static int Pick(PgTypoRng rng, int[] alphabet, int not) {
        var pool = new List<int>();
        foreach (int c in alphabet) if (c != not) pool.Add(c);
        if (pool.Count == 0) throw new InvalidOperationException("the alphabet has no letter to draw");
        return pool[(int)(rng.Next() % (ulong)pool.Count)];
    }
    // One edit as speller_measure.rs makes it: substitution, deletion, insertion, adjacent transposition, uniform over the alphabet.
    public static int[] OneEdit(PgTypoRng rng, int[] word, int[] alphabet) {
        var w = new List<int>(word);
        switch (rng.Below(4)) {
            case 0: { int i = rng.Below(w.Count); w[i] = Pick(rng, alphabet, w[i]); break; }
            case 1: { w.RemoveAt(rng.Below(w.Count)); break; }
            case 2: { int i = rng.Below(w.Count + 1); w.Insert(i, Pick(rng, alphabet, -1)); break; }
            default: { int i = rng.Below(w.Count - 1); int t = w[i]; w[i] = w[i + 1]; w[i + 1] = t; break; }
        }
        return w.ToArray();
    }
    // Up to `tries` draws for one original; those at exactly `edits` OSA distance, distinct, in draw order.
    public static string[] Candidates(PgTypoRng rng, string original, int[] alphabet, int edits, int tries) {
        var chars = CodePoints(original);
        var seen = new HashSet<string>();
        var found = new List<string>();
        for (int k = 0; k < tries; k++) {
            var t = OneEdit(rng, chars, alphabet);
            if (edits == 2) t = OneEdit(rng, t, alphabet);
            if (t.Length > 0 && Osa(chars, t) == edits) {
                string s = FromCodePoints(t);
                if (seen.Add(s)) found.Add(s);
            }
        }
        return found.ToArray();
    }
    public static string[] Shuffle(string[] items, PgTypoRng rng) {
        var a = (string[])items.Clone();
        for (int i = a.Length - 1; i >= 1; i--) { int j = rng.Below(i + 1); string t = a[i]; a[i] = a[j]; a[j] = t; }
        return a;
    }
}
'@
}

function Get-SuggestSourceWords {
    # First column of a word<TAB>count list in NFC, 4 to 14 letters or combining marks, distinct, in a seeded shuffle: the originals a typo is drawn from (the speller_measure.rs rules). The words stay in memory and the temp directory.
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][uint64]$Seed, [int]$MinLength = 4, [int]$MaxLength = 14)
    $seen = [System.Collections.Generic.HashSet[string]]::new()
    $words = [System.Collections.Generic.List[string]]::new()
    foreach ($line in [IO.File]::ReadLines($Path)) {
        $w = $line.Split("`t")[0].Trim().Normalize([Text.NormalizationForm]::FormC)
        if ($w -eq '' -or $w -eq 'form') { continue }
        $cps = [PgTypo]::CodePoints($w)
        if ($cps.Length -lt $MinLength -or $cps.Length -gt $MaxLength) { continue }
        if (@($w.EnumerateRunes() | Where-Object { -not ([System.Text.Rune]::IsLetter($_) -or [System.Text.Rune]::GetUnicodeCategory($_) -in 'NonSpacingMark', 'SpacingCombiningMark') }).Count -gt 0) { continue }
        if ($seen.Add($w)) { $words.Add($w) }
    }
    return [PgTypo]::Shuffle($words.ToArray(), [PgTypoRng]::new($Seed))
}

function New-ServeCheckLines {
    # `check` request lines (casePolicy exact), 64 words to a line, for `pangloss serve`.
    param([Parameter(Mandatory)][AllowEmptyCollection()][string[]]$Words)
    $lines = @()
    for ($i = 0; $i -lt $Words.Count; $i += 64) {
        $chunk = @($Words[$i..([Math]::Min($i + 63, $Words.Count - 1))])
        $lines += (@{ op = 'check'; id = "c$($i / 64)"; casePolicy = 'exact'; checks = @($chunk | ForEach-Object { @{ word = $_ } }) } | ConvertTo-Json -Compress -Depth 5)
    }
    return $lines
}

function Read-ServeAccepted {
    # One bool per checked word, in order, from the response lines of New-ServeCheckLines requests; an error line is a refusal.
    param([Parameter(Mandatory)][string]$Path)
    $accepted = [System.Collections.Generic.List[bool]]::new()
    foreach ($line in [IO.File]::ReadAllLines($Path)) {
        if ($line.Trim() -eq '') { continue }
        $row = $line | ConvertFrom-Json
        if ($row.type -eq 'ready') { continue }
        if ($row.type -eq 'error' -or $row.type -eq 'fatal') { throw "serve answered a check with $($row.type) $($row.code)" }
        foreach ($r in @($row.results)) { $accepted.Add($r.status -eq 'accepted') }
    }
    return , $accepted.ToArray()
}

function New-SuggestRequestLines {
    param([Parameter(Mandatory)][string[]]$Typos, [Parameter(Mandatory)][int]$Edits, [int]$TimeoutMs = 10000, [int]$MaxSuggestions = 10)
    $i = 0
    return @($Typos | ForEach-Object { $i++; @{ op = 'suggest'; id = "s$i"; word = $_; maxEdits = $Edits; timeoutMs = $TimeoutMs; maxSuggestions = $MaxSuggestions } | ConvertTo-Json -Compress })
}

function Remove-SuggestUnstableFields {
    # Drops what differs between two correct answers without being the answer: at the top the request's own word and id and the version-valued hashes, anywhere a time-valued field (camelCase name ending Ms, Elapsed or Time). A suggestion's own word is the answer and stays.
    param($Node, [switch]$Top)
    foreach ($p in @($Node.PSObject.Properties)) {
        if (($Top -and $p.Name -in @('id', 'word', 'configHash', 'grammarId')) -or $p.Name -cmatch '(Ms|Elapsed|Time)$') { $Node.PSObject.Properties.Remove($p.Name); continue }
        $v = $p.Value
        if ($v -is [System.Management.Automation.PSCustomObject]) { Remove-SuggestUnstableFields $v }
        elseif ($v -is [System.Collections.IEnumerable] -and $v -isnot [string]) { foreach ($e in $v) { if ($e -is [System.Management.Automation.PSCustomObject]) { Remove-SuggestUnstableFields $e } } }
    }
}

function Read-SuggestAnswers {
    # The result lines of a serve run, parsed in order; an error or other non-result line is a refusal. The count against the request count is not checked here: the probe run and Get-ComparabilityProblem do. Never printed.
    param([Parameter(Mandatory)][string]$Path)
    $answers = @()
    foreach ($line in [IO.File]::ReadAllLines($Path)) {
        if ($line.Trim() -eq '') { continue }
        $row = $line | ConvertFrom-Json
        if ($row.type -eq 'ready') { continue }
        if ($row.type -ne 'result') { throw "a suggest request was answered with type '$($row.type)'$(if ($row.code) { " ($($row.code))" }), not 'result'; that is not a measurement" }
        $answers += $row
    }
    return $answers
}

function Read-SuggestSignatures {
    # index (order of the result lines) -> the answer without its word, id, hash and time fields, as compact JSON. The answer's suggestions are kept; the word never is printed.
    param([Parameter(Mandatory)][string]$Path)
    $rows = @{}
    $i = 0
    foreach ($a in (Read-SuggestAnswers $Path)) {
        Remove-SuggestUnstableFields $a -Top
        $rows[$i++] = ($a | ConvertTo-Json -Compress -Depth 10)
    }
    return $rows
}

function Test-SuggestDeadlineStop {
    # True when any group of the answer stopped on its deadline or timed out a verification: its cost is that of the clock.
    param([Parameter(Mandatory)]$Answer)
    foreach ($g in @($Answer.results)) {
        if ("$($g.stopReason)" -eq 'deadline' -or @($g.limits) -contains 'timed_out') { return $true }
    }
    return $false
}

function Get-SuggestRunProblem {
    # $null when every answer of the run is a measurement; otherwise why not. A screen that was not `used` makes suggest a different, slower search; a deadline or timed-out stop makes the counts those of a clock. A `max_suggestions` stop (complete false) is a normal answer.
    param([Parameter(Mandatory)][AllowEmptyCollection()][object[]]$Answers, [Parameter(Mandatory)][string]$Label)
    $i = 0
    foreach ($a in $Answers) {
        $i++
        if ("$($a.screen)" -ne 'used') { return "$Label, request ${i}: screen is '$($a.screen)', not 'used'" }
        if (Test-SuggestDeadlineStop $a) { return "$Label, request ${i}: the search stopped on its deadline, so its cost is that of the clock (10000 ms is the protocol's maximum); rerun, or lower -TypoCount or pick a smaller grammar" }
    }
    return $null
}

function Select-ProbedTypos {
    # The typos whose probe answer (same order) finished inside its deadline, in order. A screen that was not `used` in the probe is not dropped quietly: it names the request and refuses, since a slow screen build would otherwise thin the typo list unseen.
    param([Parameter(Mandatory)][AllowEmptyCollection()][string[]]$Typos, [Parameter(Mandatory)][AllowEmptyCollection()][object[]]$Answers, [Parameter(Mandatory)][string]$Label)
    if ($Answers.Count -ne $Typos.Count) { throw "${Label}: the probe run answered $($Answers.Count) of $($Typos.Count) request(s)" }
    $kept = @()
    for ($k = 0; $k -lt $Typos.Count; $k++) {
        if ("$($Answers[$k].screen)" -ne 'used') { throw "$Label, probe request $($k + 1): screen is '$($Answers[$k].screen)', not 'used'; rerun, or pick a smaller grammar if the screen build is too slow" }
        if (-not (Test-SuggestDeadlineStop $Answers[$k])) { $kept += $Typos[$k] }
    }
    return , $kept
}

function Select-FirstProbedTypos {
    # The first -Count typos that Select-ProbedTypos keeps. Select-ProbedTypos returns its list as one array object, so `@(Select-ProbedTypos ...) | Select-Object -First n` sees one item and limits nothing: take the list out first, then slice it.
    param([Parameter(Mandatory)][AllowEmptyCollection()][string[]]$Typos, [Parameter(Mandatory)][AllowEmptyCollection()][object[]]$Answers, [Parameter(Mandatory)][string]$Label, [Parameter(Mandatory)][int]$Count)
    $kept = Select-ProbedTypos -Typos $Typos -Answers $Answers -Label $Label
    return @(@($kept) | Select-Object -First $Count)
}

function ConvertTo-MaxEditsList {
    # `pwsh -File` hands `-MaxEdits 1,2` over as one string: split, cast, drop duplicates (one unit per distance), keep the order. Only 1 and 2 are measured; anything else throws.
    param([AllowEmptyCollection()][string[]]$Values)
    $out = @()
    foreach ($v in @($Values | ForEach-Object { "$_" -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })) {
        $n = 0
        if (-not [int]::TryParse($v, [ref]$n) -or ($n -ne 1 -and $n -ne 2)) { throw "-MaxEdits are 1 and/or 2, not '$v'" }
        if ($out -notcontains $n) { $out += $n }
    }
    if ($out.Count -eq 0) { throw '-MaxEdits names no edit distance (1 and/or 2)' }
    return , [int[]]$out
}

function Get-SuggestTotals {
    # Counters summed over every answer of a run: candidatesTried, verified, screenedOut (numbers only).
    param([Parameter(Mandatory)][AllowEmptyCollection()][object[]]$Answers)
    $t = [ordered]@{ Tried = [int64]0; Verified = [int64]0; ScreenedOut = [int64]0 }
    foreach ($a in $Answers) { foreach ($g in @($a.results)) { $t.Tried += [int64]$g.candidatesTried; $t.Verified += [int64]$g.verified; $t.ScreenedOut += [int64]$g.screenedOut } }
    return [PSCustomObject]$t
}

function Get-SuggestDiffNote {
    # Names the fields that differ for the first few requests whose answers differ. Suggestions are counted, never printed.
    param([Parameter(Mandatory)][hashtable]$Before, [Parameter(Mandatory)][hashtable]$After, [int]$Max = 3)
    $lines = @()
    foreach ($k in (@($Before.Keys) + @($After.Keys) | Sort-Object -Unique)) {
        if ($lines.Count -ge $Max) { break }
        if (-not $Before.ContainsKey($k)) { $lines += "request $($k): only after"; continue }
        if (-not $After.ContainsKey($k)) { $lines += "request $($k): only before"; continue }
        if ($Before[$k] -eq $After[$k]) { continue }
        $b = $Before[$k] | ConvertFrom-Json; $a = $After[$k] | ConvertFrom-Json
        $parts = @()
        foreach ($n in (@($b.PSObject.Properties.Name) + @($a.PSObject.Properties.Name) | Sort-Object -Unique)) {
            if ($n -eq 'results') {
                $br = @($b.results); $ar = @($a.results)
                if ($br.Count -ne $ar.Count) { $parts += "results count $($br.Count) -> $($ar.Count)"; continue }
                for ($j = 0; $j -lt $br.Count; $j++) {
                    foreach ($f in (@($br[$j].PSObject.Properties.Name) + @($ar[$j].PSObject.Properties.Name) | Sort-Object -Unique)) {
                        $bv = if ($br[$j].PSObject.Properties[$f]) { $br[$j].$f } else { '(absent)' }
                        $av = if ($ar[$j].PSObject.Properties[$f]) { $ar[$j].$f } else { '(absent)' }
                        if (($bv | ConvertTo-Json -Compress -Depth 10) -eq ($av | ConvertTo-Json -Compress -Depth 10)) { continue }
                        if ($f -eq 'suggestions') { $parts += "results[$j].suggestions $(@($bv).Count) -> $(@($av).Count) item(s)" }
                        else { $parts += "results[$j].$f $($bv | ConvertTo-Json -Compress -Depth 10) -> $($av | ConvertTo-Json -Compress -Depth 10)" }
                    }
                }
                continue
            }
            $bv = if ($b.PSObject.Properties[$n]) { $b.$n | ConvertTo-Json -Compress -Depth 10 } else { '(absent)' }
            $av = if ($a.PSObject.Properties[$n]) { $a.$n | ConvertTo-Json -Compress -Depth 10 } else { '(absent)' }
            if ($bv -ne $av) { $parts += "$n $bv -> $av" }
        }
        $lines += "request ${k}: $($parts -join '; ')"
    }
    return $lines
}

# ---- -Command stems: requests, refusal rule and answer comparison (#1271 slice T) ----

function Read-StemsWordList {
    # The words of a list in order, distinct, each the first TAB column, trimmed, NFC, 1 to 64 characters, no whitespace (the protocol's word rule). A `word<TAB>count` list is accepted. Never printed.
    param([Parameter(Mandatory)][string]$Path)
    $seen = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $out = [System.Collections.Generic.List[string]]::new()
    foreach ($line in [IO.File]::ReadLines($Path)) {
        $w = ($line -split "`t")[0].Trim().Normalize([Text.NormalizationForm]::FormC)
        if ($w -eq '' -or $w.Length -gt 64 -or $w -match '\s') { continue }
        if ($seen.Add($w)) { $out.Add($w) }
    }
    return $out.ToArray()
}

function New-StemsRequestLines {
    # One `stems` request per chunk of $WordsPerRequest words, ids s1.., timeoutMs 10000 (the protocol's maximum); $Limit 0 leaves `limit` out (every choice found).
    param([Parameter(Mandatory)][string[]]$Words, [int]$WordsPerRequest = 1, [int]$Limit = 0, [int]$TimeoutMs = 10000)
    $lines = @(); $i = 0
    for ($at = 0; $at -lt $Words.Count; $at += $WordsPerRequest) {
        $i++
        $chunk = @($Words[$at..([Math]::Min($at + $WordsPerRequest, $Words.Count) - 1)])
        $req = [ordered]@{ op = 'stems'; id = "s$i"; words = $chunk }
        if ($Limit -gt 0) { $req.limit = $Limit }
        $req.timeoutMs = $TimeoutMs
        $lines += ($req | ConvertTo-Json -Compress)
    }
    return $lines
}

function Get-StemsStopKinds {
    # The ways one stems answer was cut by a clock, a work cap or a memory cap, as 'deadline', 'cancelled', 'work_limit', 'memory_limit' or 'timed_out' (empty when none). The request ending early is the top-level stopReason; a word's own stopReason or limits are per result. `max_choices` and `classes_capped` are deterministic caps (the same on both sides when the answers are identical) and are not stops here.
    param([Parameter(Mandatory)]$Answer)
    $kinds = @()
    $top = "$($Answer.stopReason)"
    if ($top -in @('deadline', 'cancelled')) { $kinds += $top }
    if ($Answer.PSObject.Properties['complete'] -and $Answer.complete -eq $false -and $top -eq '') { $kinds += 'incomplete' }
    foreach ($r in @($Answer.results)) {
        $s = "$($r.stopReason)"
        if ($s -in @('deadline', 'cancelled', 'work_limit', 'memory_limit')) { $kinds += $s }
        if (@($r.limits) -contains 'timed_out') { $kinds += 'timed_out' }
    }
    return , @($kinds | Sort-Object -Unique)
}

function Get-StemsRunProblem {
    # $null when every answer of the run is a measurement; otherwise why not, naming the request and the kinds of stop (never a word). Also refuses an answer that is not a batch of results, and any answer carrying lane-check counts.
    param([Parameter(Mandatory)][AllowEmptyCollection()][object[]]$Answers, [Parameter(Mandatory)][string]$Label)
    $i = 0
    foreach ($a in $Answers) {
        $i++
        if ($null -eq $a.PSObject.Properties['results']) { return "$Label, request ${i}: not a proposals answer (no results)" }
        if (Test-HasLaneCheckCounts $a) { return "$Label, request ${i}: the binary reports lane-check counts, so it was built with pg-rules/lane-checks; measure a binary built with -p pg-cli only" }
        $kinds = Get-StemsStopKinds $a
        if ($kinds.Count -gt 0) { return "$Label, request ${i}: cut by a limit ($($kinds -join ', ')), so its cost is that of the limit and not of the work; no verdict. Rerun on a quiet machine, raise --work-cap or --word-mem-cap-mib through -BatchArgs, lower -WordsPerRequest, or pick a smaller word list" }
    }
    return $null
}

function Get-StemsJobsProblem {
    # First problem over the measured jobs of BOTH sides (Side, Kind, Round, Tsv), in a fixed order, or $null; a stop on either side refuses.
    param([Parameter(Mandatory)][AllowEmptyCollection()][object[]]$Jobs)
    foreach ($j in ($Jobs | Sort-Object Side, Kind, Round)) {
        $p = Get-StemsRunProblem -Answers @(Read-StemsAnswers $j.Tsv) -Label "$($j.Side) $($j.Kind) run (round $($j.Round))"
        if ($p) { return $p }
    }
    return $null
}

function Assert-StemsDescribe {
    # Throws unless $DescribeJson lists the stems serve op and reports no lane-check counts.
    param($DescribeJson, [Parameter(Mandatory)][string]$Exe)
    if (-not (Test-DescribesServeOp $DescribeJson 'stems')) { throw "binary does not list a stems op under interfaces.serveOps in --describe: $Exe" }
    if (Test-HasLaneCheckCounts ($DescribeJson | ConvertFrom-Json)) { throw "binary reports lane-check counts in --describe, so it was built with pg-rules/lane-checks; measure a binary built with -p pg-cli immediately before: $Exe" }
}

function Test-HasLaneCheckCounts {
    # True when a parsed JSON value carries a property named laneChecks anywhere (the name slice S0 gives the lane-check counters; a build with the feature on reports them, one built with -p pg-cli does not).
    param($Node)
    if ($Node -is [System.Management.Automation.PSCustomObject]) {
        foreach ($p in @($Node.PSObject.Properties)) {
            if ($p.Name -ceq 'laneChecks') { return $true }
            if (Test-HasLaneCheckCounts $p.Value) { return $true }
        }
    } elseif ($Node -is [System.Collections.IEnumerable] -and $Node -isnot [string]) {
        foreach ($e in $Node) { if (Test-HasLaneCheckCounts $e) { return $true } }
    }
    return $false
}

function Test-DescribesServeOp {
    # $DescribeJson: stdout of `pangloss --describe`; true when interfaces.serveOps lists an op called $Name. A describe that reports lane-check counts is not a serve op problem here: Test-HasLaneCheckCounts judges it.
    param([AllowNull()][string]$DescribeJson, [Parameter(Mandatory)][string]$Name)
    if (-not $DescribeJson) { return $false }
    try { $doc = $DescribeJson | ConvertFrom-Json } catch { return $false }
    $ops = $doc.interfaces.serveOps
    return [bool]($ops -and $ops.PSObject.Properties[$Name])
}

function Read-StemsAnswers {
    # The result lines of a serve run, parsed in order; an error or other non-result line is a refusal. Never printed.
    param([Parameter(Mandatory)][string]$Path)
    return @(Read-SuggestAnswers $Path)
}

function Read-StemsSignatures {
    # index (order of the result lines) -> the answer without its id, hash and time fields, as compact JSON. Each result keeps its word and choices: the signature is held in memory and never printed.
    param([Parameter(Mandatory)][string]$Path)
    $rows = @{}
    $i = 0
    foreach ($a in (Read-StemsAnswers $Path)) {
        Remove-SuggestUnstableFields $a -Top
        $rows[$i++] = ($a | ConvertTo-Json -Compress -Depth 20)
    }
    return $rows
}

function Select-StemsRequestsWithoutStop {
    # The request indexes (0-based) whose probe answer (same order) has no stop; $Chunks is the request count the answers must match.
    param([Parameter(Mandatory)][AllowEmptyCollection()][object[]]$Answers, [Parameter(Mandatory)][int]$Requests, [Parameter(Mandatory)][string]$Label)
    if ($Answers.Count -ne $Requests) { throw "${Label}: the probe run answered $($Answers.Count) of $Requests request(s)" }
    $kept = @()
    for ($k = 0; $k -lt $Requests; $k++) {
        if ($null -eq $Answers[$k].PSObject.Properties['results']) { throw "$Label, probe request $($k + 1): not a proposals answer (no results)" }
        if (Test-HasLaneCheckCounts $Answers[$k]) { throw "$Label, probe request $($k + 1): the binary reports lane-check counts, so it was built with pg-rules/lane-checks; measure a binary built with -p pg-cli only" }
        if ((Get-StemsStopKinds $Answers[$k]).Count -eq 0) { $kept += $k }
    }
    return [int[]]$kept
}

function Get-StemsTotals {
    # Counts over every answer of a run: words answered, and how many ended choices, none, accepted; choices summed. Numbers only.
    param([Parameter(Mandatory)][AllowEmptyCollection()][object[]]$Answers)
    $t = [ordered]@{ Words = 0; Choices = 0; None = 0; Accepted = 0; ChoiceCount = 0 }
    foreach ($a in $Answers) {
        foreach ($r in @($a.results)) {
            $t.Words++
            switch ("$($r.status)") { 'choices' { $t.Choices++ } 'none' { $t.None++ } 'accepted' { $t.Accepted++ } }
            $t.ChoiceCount += @($r.choices).Count
        }
    }
    return [PSCustomObject]$t
}

function Get-StemsDiffNote {
    # Names which requests differ and in which fields, with counts only: stems, classes and words are never printed.
    param([Parameter(Mandatory)][hashtable]$Before, [Parameter(Mandatory)][hashtable]$After, [int]$Max = 3)
    $lines = @()
    foreach ($k in (@($Before.Keys) + @($After.Keys) | Sort-Object -Unique)) {
        if ($lines.Count -ge $Max) { break }
        if (-not $Before.ContainsKey($k)) { $lines += "request $($k + 1): only after"; continue }
        if (-not $After.ContainsKey($k)) { $lines += "request $($k + 1): only before"; continue }
        if ($Before[$k] -eq $After[$k]) { continue }
        $b = $Before[$k] | ConvertFrom-Json; $a = $After[$k] | ConvertFrom-Json
        $br = @($b.results); $ar = @($a.results)
        if ($br.Count -ne $ar.Count) { $lines += "request $($k + 1): results $($br.Count) -> $($ar.Count)"; continue }
        $parts = @()
        for ($j = 0; $j -lt $br.Count; $j++) {
            $fields = @()
            foreach ($f in (@($br[$j].PSObject.Properties.Name) + @($ar[$j].PSObject.Properties.Name) | Sort-Object -Unique)) {
                $bv = if ($br[$j].PSObject.Properties[$f]) { $br[$j].$f | ConvertTo-Json -Compress -Depth 20 } else { '(absent)' }
                $av = if ($ar[$j].PSObject.Properties[$f]) { $ar[$j].$f | ConvertTo-Json -Compress -Depth 20 } else { '(absent)' }
                if ($bv -eq $av) { continue }
                $fields += if ($f -eq 'choices') { "choices $(@($br[$j].choices).Count) -> $(@($ar[$j].choices).Count)" } else { $f }
            }
            if ($fields.Count -gt 0) { $parts += "result $($j + 1) ($($fields -join ', '))" }
        }
        if ($parts.Count -eq 0) { $parts += 'request fields' }
        $lines += "request $($k + 1): $($parts -join '; ')"
    }
    return $lines
}
