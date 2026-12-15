<#
  .DESCRIPTION
  Covers: the pure logic in rust/tools/_instruction-compare.ps1 behind instruction-compare.ps1 -- verdicts (Welch interval,
  critical t, verdict classes), per-round startup subtraction, signature comparison, and the refusals. Reads no trace; its one process is a child pwsh
  that must refuse a bad -Command suggest option before touching a binary.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_instruction-compare.ps1"

function Write-Batch([string]$Dir, [string]$Name, [string[]]$Lines) {
    $p = Join-Path $Dir $Name
    [IO.File]::WriteAllLines($p, $Lines)
    return $p
}

Test-Case 'critical t matches published two-sided 95% values, including fractional df' {
    foreach ($case in @(@(1, 12.7062), @(2, 4.3027), @(4, 2.7764), @(8, 2.3060), @(30, 2.0423), @(1000, 1.9623))) {
        $tc = Get-StudentTCritical -Df $case[0]
        Assert-True ([Math]::Abs($tc - $case[1]) -lt 1e-3) "df $($case[0]): got $tc, want $($case[1])"
    }
    $mid = Get-StudentTCritical -Df 5.5
    Assert-True ($mid -lt (Get-StudentTCritical -Df 5) -and $mid -gt (Get-StudentTCritical -Df 6)) "df 5.5 gave $mid"
    $threw = $false
    try { Get-StudentTCritical -Df 0 | Out-Null } catch { $threw = $true }
    Assert-True $threw 'df 0 must throw'
}

Test-Case 'Welch interval: df, standard error and bounds match a hand-worked case' {
    # var(before) = 0.625, var(after) = 0.1, n = 5 each: se^2 = 0.145, df = 0.145^2 / (0.125^2/4 + 0.02^2/4) = 5.248.
    $ci = Get-WelchInterval -Before @(100, 101, 99, 100.5, 99.5) -After @(98, 98.4, 97.6, 98.2, 97.8)
    Assert-True ([Math]::Abs($ci.DeltaPercent + 2.0) -lt 1e-9) "delta $($ci.DeltaPercent)"
    Assert-True ([Math]::Abs($ci.Df - 5.24805) -lt 1e-4) "df $($ci.Df)"
    Assert-True ([Math]::Abs($ci.StdErrPercent - [Math]::Sqrt(0.145)) -lt 1e-9) "se $($ci.StdErrPercent)"
    $half = $ci.TCritical * [Math]::Sqrt(0.145)
    Assert-True ([Math]::Abs($ci.LowPercent - (-2.0 - $half)) -lt 1e-9 -and [Math]::Abs($ci.HighPercent - (-2.0 + $half)) -lt 1e-9) "[$($ci.LowPercent), $($ci.HighPercent)]"
    Assert-True ($ci.TCritical -gt 2.44 -and $ci.TCritical -lt 2.58) "t $($ci.TCritical)"
}

Test-Case 'Welch df falls to n-1 of the noisy side when the other side has no spread' {
    $ci = Get-WelchInterval -Before @(100, 100, 100, 100) -After @(97, 98, 99, 98)
    Assert-True ([Math]::Abs($ci.Df - 3) -lt 1e-9) "df $($ci.Df)"
}

Test-Case 'two sides with no spread give an exact point interval, not a division by zero' {
    $same = Get-WelchInterval -Before @(1000, 1000) -After @(1000, 1000)
    Assert-Equal 0 $same.LowPercent
    Assert-Equal 0 $same.HighPercent
    Assert-Equal 'NO-GO (no change)' (Get-InstructionVerdict -BeforeNet @(1000, 1000) -AfterNet @(1000, 1000) -DifferingWords 0).Verdict
    Assert-Equal 'GO' (Get-InstructionVerdict -BeforeNet @(1000, 1000) -AfterNet @(990, 990) -DifferingWords 0).Verdict
    Assert-Equal 'NO-GO (no change)' (Get-InstructionVerdict -BeforeNet @(1000, 1000) -AfterNet @(998, 998) -DifferingWords 0).Verdict
}

Test-Case 'verdict classes: GO, regression, no change and INCONCLUSIVE each from their interval' {
    Assert-Equal 'GO' (Get-VerdictFromInterval -DeltaPercent -2 -LowPercent -2.5 -HighPercent -1.5)
    Assert-Equal 'NO-GO (regression)' (Get-VerdictFromInterval -DeltaPercent 2 -LowPercent 1.5 -HighPercent 2.5)
    Assert-Equal 'NO-GO (no change)' (Get-VerdictFromInterval -DeltaPercent 0.1 -LowPercent -0.3 -HighPercent 0.4)
    # significant but under the minimum effect, and the interval reaches past it: neither claim holds
    Assert-Equal 'INCONCLUSIVE' (Get-VerdictFromInterval -DeltaPercent -0.4 -LowPercent -0.7 -HighPercent -0.1)
    # large point change, interval straddles zero
    Assert-Equal 'INCONCLUSIVE' (Get-VerdictFromInterval -DeltaPercent -2 -LowPercent -5 -HighPercent 1)
    # a significant change smaller than the minimum effect whose interval lies inside it is no change
    Assert-Equal 'NO-GO (no change)' (Get-VerdictFromInterval -DeltaPercent -0.3 -LowPercent -0.4 -HighPercent -0.2)
}

Test-Case 'verdict classes never overlap: GO, regression and no change are tested against each other on a grid' {
    $vals = @(-3, -1, -0.5, -0.49, -0.2, 0, 0.2, 0.49, 0.5, 1, 3)
    foreach ($lo in $vals) {
        foreach ($hi in $vals) {
            if ($hi -lt $lo) { continue }
            foreach ($d in $vals) {
                if ($d -lt $lo -or $d -gt $hi) { continue }
                $go = $hi -lt 0 -and $d -le -0.5
                $reg = $lo -gt 0 -and $d -ge 0.5
                $none = $lo -gt -0.5 -and $hi -lt 0.5
                Assert-True (([int]$go + [int]$reg + [int]$none) -le 1) "two classes hold at d=$d [$lo, $hi]"
                $want = if ($go) { 'GO' } elseif ($reg) { 'NO-GO (regression)' } elseif ($none) { 'NO-GO (no change)' } else { 'INCONCLUSIVE' }
                Assert-Equal $want (Get-VerdictFromInterval -DeltaPercent $d -LowPercent $lo -HighPercent $hi) "d=$d [$lo, $hi]"
            }
        }
    }
}

Test-Case 'five quiet repeats per side resolve a 2% improvement as GO' {
    $v = Get-InstructionVerdict -BeforeNet @(1000000, 1004000, 996000, 1002000, 998000) -AfterNet @(980000, 983000, 977000, 981000, 979000) -DifferingWords 0
    Assert-Equal 'GO' $v.Verdict
    Assert-True ($v.HighPercent -lt 0) "CI [$($v.LowPercent), $($v.HighPercent)]"
}

Test-Case 'a binary against itself with real spread reads no change or INCONCLUSIVE, never GO or regression' {
    $v = Get-InstructionVerdict -BeforeNet @(1000000, 1004000, 996000, 1002000, 998000) -AfterNet @(1001000, 997000, 1003000, 999000, 1000000) -DifferingWords 0
    Assert-Equal 'NO-GO (no change)' $v.Verdict
    $noisy = Get-InstructionVerdict -BeforeNet @(1000000, 1040000) -AfterNet @(1010000, 970000) -DifferingWords 0
    Assert-Equal 'INCONCLUSIVE' $noisy.Verdict
}

Test-Case 'a regression beyond the minimum effect reads NO-GO (regression)' {
    $v = Get-InstructionVerdict -BeforeNet @(1000000, 1001000, 999000) -AfterNet @(1100000, 1101000, 1099000) -DifferingWords 0
    Assert-Equal 'NO-GO (regression)' $v.Verdict
}
Test-Case 'any differing word refuses the verdict and the reason carries the count' {
    $v = Get-InstructionVerdict -BeforeNet @(1000000, 1000000) -AfterNet @(500000, 500000) -DifferingWords 3
    Assert-True $v.Refused
    Assert-Equal 'REFUSED' $v.Verdict
    Assert-True ($v.Reason -match '^3 word') $v.Reason
}

Test-Case 'a single repeat per side is refused: noise cannot be measured' {
    $v = Get-InstructionVerdict -BeforeNet @(1000000) -AfterNet @(900000, 901000) -DifferingWords 0
    Assert-True $v.Refused
}

Test-Case 'a side with nothing beyond startup is refused' {
    $v = Get-InstructionVerdict -BeforeNet @(0, 0) -AfterNet @(10, 10) -DifferingWords 0
    Assert-True $v.Refused
}

Test-Case 'each round''s empty run is removed from the same round''s full run, so start-up noise reaches the variance' {
    $net = Get-NetInstructions -Full @(1000, 1010) -Empty @(100, 130)
    Assert-Equal 900 $net[0]
    Assert-Equal 880 $net[1]
    $threw = $false
    try { Get-NetInstructions -Full @(1000, 1010) -Empty @(100) | Out-Null } catch { $threw = $true }
    Assert-True $threw 'unpaired rounds must throw'
}

Test-Case 'signature comparison counts status and signature differences and one-sided indices, ignoring words and timing' {
    $dir = New-TestTempDir
    try {
        $a = Write-Batch $dir 'a.tsv' @("0`tw-one`t5`tok`tsig-a", "1`tw-two`t6`tSTARTED", "1`tw-two`t6`tfail`t-", "2`tw-three`t7`tok`tsig-c")
        $b = Write-Batch $dir 'b.tsv' @("0`tother`t900`tok`tsig-a", "1`tother`t1`tfail`t-", "2`tother`t2`tok`tsig-DIFFERENT", "3`tother`t2`tok`tsig-d")
        $r = Compare-BatchSignatures -Before (Read-BatchSignatures $a) -After (Read-BatchSignatures $b)
        Assert-Equal 4 $r.Words
        Assert-Equal 2 $r.Differ
        $same = Compare-BatchSignatures -Before (Read-BatchSignatures $a) -After (Read-BatchSignatures $a)
        Assert-Equal 0 $same.Differ
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Test-Case 'absent PMC tasks are refused by name' {
    $threw = $false
    try { Assert-PmcTasksPresent -Found @('PanGloss PMC Start') } catch { $threw = $true; Assert-True ($_.Exception.Message -match 'PanGloss PMC Stop') $_.Exception.Message }
    Assert-True $threw 'a missing Stop task must throw'
    Assert-PmcTasksPresent -Found @('PanGloss PMC Start', 'PanGloss PMC Stop', 'other')
}

Test-Case 'a trace that lost events, lacks counters, has gaps, or missed a pid is refused' {
    $good = [PSCustomObject]@{ rc = 0; events_lost = 0; buffers_lost = 0; switches = 10; counters = 1; gaps_on_target = 0; callback_errors = 0; instructions = [PSCustomObject]@{ '41' = 5e6 } }
    Assert-TraceIntact -Report $good -Pids @(41)
    foreach ($case in @(
            @{ Field = 'events_lost'; Value = 2; Match = 'lost events' },
            @{ Field = 'buffers_lost'; Value = 1; Match = 'lost events' },
            @{ Field = 'switches'; Value = 0; Match = 'no counter values' },
            @{ Field = 'counters'; Value = 2; Match = 'records 2 counters' },
            @{ Field = 'gaps_on_target'; Value = 1; Match = 'gap' },
            @{ Field = 'callback_errors'; Value = 4; Match = 'failed to process' },
            @{ Field = 'rc'; Value = 5; Match = 'unreadable' })) {
        $bad = $good.PSObject.Copy()
        $bad.($case.Field) = $case.Value
        $threw = $false
        try { Assert-TraceIntact -Report $bad -Pids @(41) } catch { $threw = $true; Assert-True ($_.Exception.Message -match $case.Match) "$($case.Field): $($_.Exception.Message)" }
        Assert-True $threw "$($case.Field) must refuse"
    }
    $threw = $false
    try { Assert-TraceIntact -Report $good -Pids @(41, 99) } catch { $threw = $true; Assert-True ($_.Exception.Message -match 'pid 99') $_.Exception.Message }
    Assert-True $threw 'a pid with no instructions must refuse'
}

Test-Case 'callgrind totals line wins over the summary line; summary is the fallback; neither throws' {
    Assert-Equal 900 (Get-CallgrindTotal @('summary: 100', 'totals: 900'))
    Assert-Equal 100 (Get-CallgrindTotal @('events: Ir', 'summary: 100'))
    Assert-Equal 100 (Get-CallgrindTotal @('part: 1', '', 'summary: 100', ''))
    $threw = $false
    try { Get-CallgrindTotal @('events: Ir') | Out-Null } catch { $threw = $true }
    Assert-True $threw
}

Test-Case 'the plan alternates which side runs first and gives each side an empty and a full run per round' {
    $plan = New-MeasurementPlan -Repeats 3
    Assert-Equal 12 $plan.Count
    Assert-Equal 'before' $plan[0].Side
    Assert-Equal 'after' $plan[4].Side
    Assert-Equal 'before' $plan[8].Side
    foreach ($side in 'before', 'after') {
        Assert-Equal 3 @($plan | Where-Object { $_.Side -eq $side -and $_.Kind -eq 'full' }).Count
        Assert-Equal 3 @($plan | Where-Object { $_.Side -eq $side -and $_.Kind -eq 'empty' }).Count
    }
}

Test-Case 'arguments with spaces are quoted for the child process' {
    Assert-Equal 'batch "a b.xml" c.txt' (ConvertTo-ArgumentString @('batch', 'a b.xml', 'c.txt'))
}

Test-Case 'duplicate pids are refused and distinct pids pass' {
    Assert-DistinctPids -Pids @(10, 11, 12)
    $threw = $false
    try { Assert-DistinctPids -Pids @(10, 11, 10) } catch { $threw = $true }
    Assert-True $threw
}

Test-Case 'a noisy start-up widens the interval and can turn a GO into INCONCLUSIVE' {
    $full = [double[]]@(1000000, 1000000, 1000000)
    $quiet = Get-InstructionVerdict -BeforeNet (Get-NetInstructions $full @(500000, 500000, 500000)) -AfterNet (Get-NetInstructions @(970000, 970000, 971000) @(500000, 500000, 500000)) -DifferingWords 0
    Assert-Equal 'GO' $quiet.Verdict
    $noisy = Get-InstructionVerdict -BeforeNet (Get-NetInstructions $full @(480000, 500000, 520000)) -AfterNet (Get-NetInstructions @(970000, 970000, 971000) @(520000, 480000, 500000)) -DifferingWords 0
    Assert-Equal 'INCONCLUSIVE' $noisy.Verdict
}
Test-Case 'a non-positive single net is refused even when the mean is positive' {
    $v = Get-InstructionVerdict -BeforeNet @(1000000, 1000000) -AfterNet @(2000000, -5) -DifferingWords 0
    Assert-True $v.Refused
}

Test-Case 'comparability: zero words, SKIPPED rows and row-count mismatch are each refused' {
    Assert-Equal $null (Get-ComparabilityProblem -Words 5 -SkippedBefore 0 -SkippedAfter 0 -RowsBefore 5 -RowsAfter 5 -InputWords 5)
    Assert-True ((Get-ComparabilityProblem -Words 0 -SkippedBefore 0 -SkippedAfter 0 -RowsBefore 0 -RowsAfter 0 -InputWords 0) -match 'no words')
    Assert-True ((Get-ComparabilityProblem -Words 5 -SkippedBefore 1 -SkippedAfter 0 -RowsBefore 5 -RowsAfter 5 -InputWords 5) -match 'SKIPPED')
    Assert-True ((Get-ComparabilityProblem -Words 5 -SkippedBefore 0 -SkippedAfter 0 -RowsBefore 5 -RowsAfter 4 -InputWords 5) -match 'do not match')
    $v = Get-InstructionVerdict -BeforeNet @(1000000, 1000000) -AfterNet @(500000, 500000) -DifferingWords 0 -Problem 'x'
    Assert-True $v.Refused
}

Test-Case 'a non-numeric index field is refused without echoing its text' {
    $dir = New-TestTempDir
    try {
        $p = Write-Batch $dir 'bad.tsv' @("SECRETTEXT`tw`t1`tok`tsig")
        $msg = ''
        try { Read-BatchSignatures $p | Out-Null } catch { $msg = $_.Exception.Message }
        Assert-True ($msg.Length -gt 0) 'must refuse'
        Assert-False ($msg -match 'SECRETTEXT') 'the refusal echoed row text'
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Test-Case 'pinned repeats must be identical, or within the given tolerance' {
    Assert-True (Test-RepeatsIdentical @(5, 5, 5))
    Assert-False (Test-RepeatsIdentical @(5, 6))
    Assert-True (Test-RepeatsIdentical @(746640359, 746636048) -RelativeTolerance 5e-5)
    Assert-False (Test-RepeatsIdentical @(745625497, 745390312) -RelativeTolerance 5e-5)
}

Test-Case 'exit code: all GO is 0, any NO-GO is 10, any INCONCLUSIVE is 11 over NO-GO, any refusal is 3 and wins' {
    Assert-Equal 0 (Get-VerdictExitCode @('GO', 'GO'))
    Assert-Equal 10 (Get-VerdictExitCode @('GO', 'NO-GO (no change)'))
    Assert-Equal 10 (Get-VerdictExitCode @('NO-GO (regression)'))
    Assert-Equal 11 (Get-VerdictExitCode @('GO', 'INCONCLUSIVE'))
    Assert-Equal 11 (Get-VerdictExitCode @('NO-GO (regression)', 'INCONCLUSIVE'))
    Assert-Equal 3 (Get-VerdictExitCode @('INCONCLUSIVE', 'REFUSED'))
}

Test-Case 'run tags name the two sides with neutral labels of equal length' {
    # 'before'/'after' in the output path biased the parse thread about +1% on the 'after' side of a binary compared with itself.
    foreach ($kind in 'empty', 'full') {
        $a = Get-RunTag -Grammar 0 -Round 1 -Side before -Kind $kind
        $b = Get-RunTag -Grammar 0 -Round 1 -Side after -Kind $kind
        Assert-True ($a -ne $b) "both sides got tag $a"
        Assert-Equal $a.Length $b.Length
        foreach ($t in $a, $b) { Assert-True ($t -notmatch 'before|after') "tag $t names its side" }
    }
    Assert-Equal 'g2-r3-sideA-full' (Get-RunTag -Grammar 2 -Round 3 -Side before -Kind full)
    Assert-Equal 'g2-r3-sideB-empty' (Get-RunTag -Grammar 2 -Round 3 -Side after -Kind empty)
}

function Invoke-Tally([string]$Body) {
    # Runs a Python snippet against the Tally class (no Windows needed) and returns its printed JSON.
    $names = if ($IsWindows) { @('python', 'python3') } else { @('python3', 'python') }
    $py = $null
    foreach ($n in $names) {
        $c = Get-Command $n -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($c) { & $c.Source -c 'import sys' 2>$null; if ($LASTEXITCODE -eq 0) { $py = $c.Source; break } }
    }
    if (-not $py) { throw 'no working python on PATH' }
    $script = "import json, sys`nsys.path.insert(0, sys.argv[1])`nfrom instruction_compare_etl import Tally`n$Body"
    return ($script | & $py -I - (Resolve-Path "$PSScriptRoot\..").Path) | ConvertFrom-Json
}

Test-Case 'trace reader counts only the last process that held a measured pid' {
    # pid 7 is used first by another process (thread 70), then by the measured run (threads 71, 72); CPU 0 carries every switch.
    $r = Invoke-Tally @'
t = Tally([7])
t.process_start(7); t.thread_start(7, 70)
t.cswitch(0, 70, 1, (100,)); t.cswitch(0, 1, 70, (600,))
t.process_start(7); t.thread_start(7, 71); t.thread_start(7, 72)
t.cswitch(0, 71, 1, (1000,)); t.cswitch(0, 72, 71, (1030,)); t.cswitch(0, 1, 72, (1100,))
print(json.dumps(t.report()))
'@
    Assert-Equal 100 ([double]$r.instructions.'7')
    Assert-Equal '30 70' (@($r.thread_instructions.'7') -join ' ')
    Assert-Equal 1 ([int]$r.earlier_processes)
    Assert-Equal 2 ([int]$r.threads.'7')
}

Test-Case 'a gap that touches only an earlier process that reused the pid is not a gap on the measured run (#269)' {
    # Thread 70 belongs to the earlier process; a switch is missing on CPU 0 while it ran (the next switch names 70 although 1 came in).
    $r = Invoke-Tally @'
t = Tally([7])
t.process_start(7); t.thread_start(7, 70)
t.cswitch(0, 70, 1, (100,)); t.cswitch(0, 1, 5, (150,)); t.cswitch(0, 1, 70, (600,))
t.process_start(7); t.thread_start(7, 71)
t.cswitch(0, 71, 1, (1000,)); t.cswitch(0, 1, 71, (1100,))
print(json.dumps(t.report()))
'@
    Assert-Equal 0 ([int]$r.gaps_on_target) 'the gap was on the earlier process'
    Assert-Equal 100 ([double]$r.instructions.'7')
    Assert-Equal 1 ([int]$r.earlier_processes)
}

Test-Case 'a gap that touches the last process of a measured pid still counts, and a reused thread id does not hide it (#269)' {
    $r = Invoke-Tally @'
t = Tally([7])
t.process_start(7); t.thread_start(7, 70)
t.cswitch(0, 70, 1, (100,)); t.cswitch(0, 1, 5, (150,))
t.process_start(7); t.thread_start(7, 70)
t.cswitch(0, 70, 1, (1000,)); t.cswitch(0, 1, 6, (1050,)); t.cswitch(0, 1, 70, (1100,))
print(json.dumps(t.report()))
'@
    Assert-True ([int]$r.gaps_on_target -ge 1) "gaps_on_target $($r.gaps_on_target)"
}

Test-Case 'phase marks: the trace reader totals what the other threads run between the two marker threads' {
    # Thread 10 loads, runs marker 11, parses (preempted once by foreign thread 99), runs marker 12; thread 9 is a loader thread and 13 a pool thread started after the end mark.
    $r = Invoke-Tally @'
M = 1_000_000
t = Tally([7])
t.process_start(7); t.thread_start(7, 10); t.thread_start(7, 9)
t.cswitch(0, 10, 1, (0,))
t.thread_start(7, 11)
c = 2_000_000_000
t.cswitch(0, 11, 10, (c,))
c += 60 * M; t.cswitch(0, 10, 11, (c,))
c += 700 * M; t.cswitch(0, 99, 10, (c,))
c += 1000; t.cswitch(0, 10, 99, (c,))
t.thread_start(7, 12)
c += 300 * M; t.cswitch(0, 12, 10, (c,))
c += 60 * M; t.cswitch(0, 10, 12, (c,))
t.thread_start(7, 13)
c += 200; t.cswitch(0, 13, 10, (c,))
c += 90000; t.cswitch(0, 1, 13, (c,))
t.cswitch(0, 9, 1, (c + 5,)); t.cswitch(0, 1, 9, (c + 5 + 12 * M,))
print(json.dumps(t.report()))
'@
    Assert-Equal 2 ([int]$r.phase.'7') 'both marks ran'
    Assert-Equal 1000000000 ([double]$r.parse_instructions.'7') 'parse = 700M + 300M between the markers'
    Assert-Equal 3120090200 ([double]$r.instructions.'7' - 12 * 1000000) 'every thread of the process still totals'
}

Test-Case 'phase marks: a process with fewer or more than two marker threads reports phase 0, as does one without marks' {
    $r = Invoke-Tally @'
M = 1_000_000
t = Tally([7, 8, 9])
t.process_start(7); t.thread_start(7, 10); t.thread_start(7, 11)
t.cswitch(0, 10, 1, (0,)); t.cswitch(0, 11, 10, (500 * M,)); t.cswitch(0, 10, 11, (560 * M,)); t.cswitch(0, 1, 10, (1000 * M,))
t.process_start(8); t.thread_start(8, 20)
t.cswitch(0, 20, 1, (2000 * M,)); t.cswitch(0, 1, 20, (2300 * M,))
t.process_start(9); t.thread_start(9, 30); t.thread_start(9, 31); t.thread_start(9, 32); t.thread_start(9, 33)
t.cswitch(0, 30, 1, (3000 * M,)); t.cswitch(0, 31, 30, (3500 * M,)); t.cswitch(0, 32, 31, (3560 * M,)); t.cswitch(0, 33, 32, (3620 * M,)); t.cswitch(0, 1, 33, (3680 * M,))
print(json.dumps(t.report()))
'@
    Assert-Equal 0 ([int]$r.phase.'7') 'one marker thread'
    Assert-Equal 0 ([int]$r.phase.'8') 'no marker threads'
    Assert-Equal 0 ([double]$r.parse_instructions.'8')
    Assert-Equal 0 ([int]$r.phase.'9') 'three marker threads'
}

Test-Case 'batch: a TAB-bearing word list is found by line number; a plain one is not' {
    $d = Join-Path ([IO.Path]::GetTempPath()) "ic-tab-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory $d | Out-Null
    try {
        $plain = Join-Path $d 'plain.txt'; [IO.File]::WriteAllText($plain, "alpha`nbeta`n")
        $tabbed = Join-Path $d 'tabbed.txt'; [IO.File]::WriteAllText($tabbed, "alpha`nbeta`t1`ngamma`n")
        Assert-True ($null -eq (Get-TabbedWordLine $plain))
        Assert-Equal 'line 2' (Get-TabbedWordLine $tabbed)
    } finally { Remove-Item -Recurse -Force $d }
}

Test-Case 'batch: the summary line on stderr is parsed, and skipped rows or a parsed count other than the list size refuse' {
    $d = Join-Path ([IO.Path]::GetTempPath()) "ic-sum-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory $d | Out-Null
    try {
        $err = Join-Path $d 'run.err'
        [IO.File]::WriteAllText($err, "PARSEELAPSED`tengine=x`telapsed_ms=1.0`nbatch complete: 40 words parsed (0 skipped), 0 hit a search cap, 0 timed out [threads=1]`n")
        $c = Read-BatchCompleteLine $err
        Assert-Equal 40 $c.Parsed; Assert-Equal 0 $c.Skipped
        [IO.File]::WriteAllText($err, "batch complete: 0 words parsed (40 skipped), 0 hit a search cap, 0 timed out [threads=1]`n")
        $bad = Read-BatchCompleteLine $err
        Assert-Equal 40 $bad.Skipped
        Assert-True ($null -eq (Read-BatchCompleteLine (Join-Path $d 'absent.err')))
        $run = { param($counts, $n) [PSCustomObject]@{ Label = 'before run (round 1)'; InputWords = $n; Counts = $counts } }
        Assert-True ($null -eq (Get-BatchRunProblem -Runs @(& $run $c 40)))
        $msg = Get-BatchRunProblem -Runs @(& $run $bad 40)
        Assert-True ($msg -match 'skipped 40' -and $msg -match 'cut -f1') "skipped: $msg"
        $msg = Get-BatchRunProblem -Runs @(& $run $c 41)
        Assert-True ($msg -match 'parsed 40' -and $msg -match 'has 41') "count: $msg"
        $msg = Get-BatchRunProblem -Runs @(& $run $null 40)
        Assert-True ($msg -match 'no .batch complete') "absent: $msg"
    } finally { Remove-Item -Recurse -Force $d }
}

Test-Case 'phase marks: with three threads in the marker band the refusal names the candidates' {
    $threads = [double[]]@(31e6, 60e6, 68e6, 60.3e6, 1680e6, 43e3)
    $c = @(Get-MarkCandidateThreads -ThreadInstructions $threads)
    Assert-Equal 3 $c.Count
    Assert-Equal 1 $c[0].Index; Assert-Equal 3 $c[2].Index
    $ok = [PSCustomObject]@{ rc = 0; events_lost = 0; buffers_lost = 0; callback_errors = 0; switches = 10; counters = 1; gaps_on_target = 0
        instructions = [PSCustomObject]@{ '9' = 5e9 }; parse_instructions = [PSCustomObject]@{ '9' = 0 }; phase = [PSCustomObject]@{ '9' = 0 }
        thread_instructions = [PSCustomObject]@{ '9' = $threads } }
    $msg = ''
    try { Assert-TraceIntact -Report $ok -Pids @(9) -RequirePhase } catch { $msg = $_.Exception.Message }
    Assert-True ($msg -match '3 candidate thread' -and $msg -match 'thread #1' -and $msg -match 'thread #3') $msg
}

Test-Case 'a trace without a completed phase is refused when the parse phase is required' {
    $ok = [PSCustomObject]@{ rc = 0; events_lost = 0; buffers_lost = 0; callback_errors = 0; switches = 10; counters = 1; gaps_on_target = 0
        instructions = [PSCustomObject]@{ '41' = 5e9 }; parse_instructions = [PSCustomObject]@{ '41' = 1e9 }; phase = [PSCustomObject]@{ '41' = 2 } }
    Assert-TraceIntact -Report $ok -Pids @(41) -RequirePhase
    foreach ($bad in 0, 1) {
        $r = $ok | ConvertTo-Json -Depth 4 | ConvertFrom-Json
        $r.phase.'41' = $bad
        $msg = ''
        try { Assert-TraceIntact -Report $r -Pids @(41) -RequirePhase } catch { $msg = $_.Exception.Message }
        Assert-True ($msg -match 'phase mark') "phase $bad : $msg"
    }
    $r = $ok | ConvertTo-Json -Depth 4 | ConvertFrom-Json
    $r.parse_instructions.'41' = 0
    $msg = ''
    try { Assert-TraceIntact -Report $r -Pids @(41) -RequirePhase } catch { $msg = $_.Exception.Message }
    Assert-True ($msg -match 'parse phase') $msg
    $r.phase.'41' = 0
    Assert-TraceIntact -Report $r -Pids @(41)
}

Test-Case 'direct counting plans only the full-list run, in the same alternating order' {
    $plan = New-MeasurementPlan -Repeats 3 -NoStartup
    Assert-Equal 6 @($plan).Count
    Assert-True (@($plan | Where-Object Kind -eq 'empty').Count -eq 0) 'no empty-list runs'
    Assert-Equal 'before after after before before after' (@($plan | ForEach-Object Side) -join ' ')
}

Test-Case 'load ratio: a load many times the parse is refused, a modest one is not (#277, #278)' {
    Assert-True ($null -eq (Get-LoadRatioProblem -Startup 2.4e9 -Parse 0.8e9))
    $why = Get-LoadRatioProblem -Startup 2.55e9 -Parse 0.51e9 -MaxRatio 4
    Assert-True ($why -match 'times the parse' -and $why -match 'phase-marks') "Swahili json was not refused: $why"
    Assert-True ($null -ne (Get-LoadRatioProblem -Startup 27.6e9 -Parse 95e6))
    Assert-True ($null -ne (Get-LoadRatioProblem -Startup 27e9 -Parse -78e6)) 'a negative parse count'
    Assert-True ($null -eq (Get-LoadRatioProblem -Startup 5e9 -Parse 1e9 -MaxRatio 6))
}

Test-Case 'callgrind counts the parse by collecting only inside parse_word_run' {
    $a = @(Get-CallgrindParseArguments)
    Assert-Contains $a '--collect-atstart=no'
    Assert-Contains $a '--toggle-collect=*parse_word_run*'
}

Test-Case 'callgrind pins the hash shim and turns mimalloc time-based purging off' {
    $e = Get-CallgrindPinEnvironment -Shim '/x/libfixedrandom.so'
    Assert-True ($e['LD_PRELOAD'] -eq '/x/libfixedrandom.so') 'shim preloaded'
    Assert-True ($e['MIMALLOC_PURGE_DELAY'] -eq '-1') 'purge never runs, so counts do not follow wall time'
}

Test-Case 'a callgrind child process sees the pin, and the caller keeps its own values afterwards' {
    $env:MIMALLOC_PURGE_DELAY = '7'
    $env:PG_PIN_TEST_ABSENT = $null
    $preload = $env:LD_PRELOAD
    try {
        $seen = Invoke-WithEnvironment -Environment (Get-CallgrindPinEnvironment -Shim '/x/s.so') -Body { (& pwsh -NoProfile -Command '$env:MIMALLOC_PURGE_DELAY + "|" + $env:LD_PRELOAD') }
        Assert-True ($seen -eq '-1|/x/s.so') "child saw '$seen'"
        Assert-True ($env:MIMALLOC_PURGE_DELAY -eq '7') 'a user-set value is restored'
        Assert-True ($env:LD_PRELOAD -eq $preload) 'LD_PRELOAD is back to what it was'
        $threw = $false
        try { Invoke-WithEnvironment -Environment ([ordered]@{ PG_PIN_TEST_ABSENT = 'x' }) -Body { throw 'boom' } } catch { $threw = $true }
        Assert-True ($threw -and $null -eq $env:PG_PIN_TEST_ABSENT) 'restored when the body throws'
    } finally { Remove-Item Env:MIMALLOC_PURGE_DELAY -ErrorAction SilentlyContinue }
}

Test-Case 'describe probe: only a batch command that lists the flag counts' {
    $with = '{"commands":[{"name":"batch","flags":[{"name":"--threads"},{"name":"--no-flush"}]},{"name":"parse","flags":[]}]}'
    $other = '{"commands":[{"name":"batch","flags":[{"name":"--threads"}]},{"name":"parse","flags":[{"name":"--no-flush"}]}]}'
    Assert-True (Test-DescribesBatchFlag $with '--no-flush') 'listed under batch'
    Assert-True (-not (Test-DescribesBatchFlag $other '--no-flush')) 'listed only under another command'
    Assert-True (-not (Test-DescribesBatchFlag $null '--no-flush')) 'no describe output'
    Assert-True (-not (Test-DescribesBatchFlag 'pangloss 0.16 usage text' '--no-flush')) 'unparsable output'
}

Test-Case 'describe probe: a command is found by name' {
    $d = '{"commands":[{"name":"batch","flags":[]},{"name":"screen","flags":[]}]}'
    Assert-True (Test-DescribesCommand $d 'screen') 'screen listed'
    Assert-True (-not (Test-DescribesCommand '{"commands":[{"name":"batch","flags":[]}]}' 'screen')) 'screen absent'
    Assert-True (-not (Test-DescribesCommand $null 'screen')) 'no describe output'
}

Test-Case 'describe probe on real describe output: a default-features build has no screen, a foma-tools build has it' {
    # Fixtures: `pangloss --describe` of builds without and with --features foma-tools, output schemas and flag details dropped.
    $no = (Get-Content -LiteralPath "$PSScriptRoot\fixtures\describe-no-screen.json") -join "`n"
    $yes = (Get-Content -LiteralPath "$PSScriptRoot\fixtures\describe-with-screen.json") -join "`n"
    Assert-True (-not (Test-DescribesCommand $no 'screen')) 'a build without foma-tools must not pass as having screen'
    Assert-True (Test-DescribesCommand $no 'batch') 'batch is listed in both'
    Assert-True (Test-DescribesCommand $yes 'screen') 'a foma-tools build lists screen'
}

Test-Case 'screen signatures drop the wordform and index, keep outcome, reason and query answers, and compare by row index' {
    $dir = New-TestTempDir
    try {
        $a = Write-Batch $dir 'a.jsonl' @('{"type":"screen-row","index":0,"wordform":"secret","outcome":"yes"}', '', '{"type":"screen-row","index":2,"wordform":"other","outcome":"no","reason":"shape.invalid"}')
        $b = Write-Batch $dir 'b.jsonl' @('{"type":"screen-row","index":0,"wordform":"changed","outcome":"yes"}', '{"type":"screen-row","index":2,"wordform":"x","outcome":"undecided","reason":"budget.screen-states"}')
        $sa = Read-ScreenSignatures $a
        Assert-Equal 2 $sa.Count
        Assert-True ($sa[0] -notmatch 'secret') 'the word text must not be kept'
        $r = Compare-BatchSignatures -Before $sa -After (Read-ScreenSignatures $b)
        Assert-Equal 2 $r.Words
        Assert-Equal 1 $r.Differ
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Test-Case 'screen summary reports the build status, counts and query statuses' {
    $dir = New-TestTempDir
    try {
        $p = Write-Batch $dir 's.json' @('{"build":{"status":"refused","reason":"budget.construction"},"counts":{"yes":1,"no":2,"undecided":3},"queries":{"q1":{"status":"answered"}}}')
        $m = Read-ScreenSummary $p
        Assert-Equal 'refused (budget.construction)' $m.Build
        Assert-Equal 3 $m.Undecided
        Assert-Equal 'q1=answered' $m.Queries
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

function Get-TestPin([string]$Path) { (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }

function New-ScreenFixture([string]$Dir) {
    # Two grammars under $Dir, each with a one-word list; returns the manifest entries with real pins.
    $entries = @()
    foreach ($n in 'tam', 'sme') {
        New-Item -ItemType Directory (Join-Path $Dir $n) | Out-Null
        [IO.File]::WriteAllText((Join-Path $Dir "$n/g.xml"), "grammar $n")
        [IO.File]::WriteAllText((Join-Path $Dir "$n/w.tsv"), "word`t1`n`n")
        $e = [ordered]@{ name = $n; gate = ($n -eq 'tam'); grammar = 'g.xml'; words = 'w.tsv'; grammar_sha256 = (Get-TestPin (Join-Path $Dir "$n/g.xml")); words_sha256 = (Get-TestPin (Join-Path $Dir "$n/w.tsv")); word_count = 1 }
        if ($n -eq 'tam') { [IO.File]::WriteAllText((Join-Path $Dir 'tam/q.json'), '{}'); $e.queries = 'q.json'; $e.queries_sha256 = (Get-TestPin (Join-Path $Dir 'tam/q.json')) }
        $entries += [PSCustomObject]$e
    }
    $entries += [PSCustomObject]@{ name = 'ceb'; gate = $false; grammar = 'g.xml'; words = 'w.tsv'; grammar_sha256 = 'x'; words_sha256 = 'x'; word_count = 1 }
    return [PSCustomObject]@{ entries = $entries }
}

Test-Case 'a screen set resolves under the root, refuses a missing named or gate grammar and skips a missing optional one under all' {
    $dir = New-TestTempDir
    try {
        $m = New-ScreenFixture $dir
        $one = Resolve-ScreenSet -Manifest $m -Root $dir -Names 'tam'
        Assert-Equal 1 @($one.Grammars).Count
        Assert-True ($one.Queries[0] -like '*q.json') 'tam has queries'
        $all = Resolve-ScreenSet -Manifest $m -Root $dir -Names 'all'
        Assert-Equal 2 @($all.Grammars).Count
        Assert-Equal '' $all.Queries[1]
        Assert-True ($all.Notes[0] -match 'SKIPPED ceb') 'the optional grammar is skipped with a note'
        $threw = $false
        try { Resolve-ScreenSet -Manifest $m -Root $dir -Names 'ceb' | Out-Null } catch { $threw = $true; Assert-True ($_.Exception.Message -match 'ceb') }
        Assert-True $threw 'a named grammar that is missing must refuse'
        Remove-Item (Join-Path $dir 'tam') -Recurse -Force
        $threw = $false
        try { Resolve-ScreenSet -Manifest $m -Root $dir -Names 'gate' | Out-Null } catch { $threw = $true }
        Assert-True $threw 'a missing gate grammar must refuse'
        $threw = $false
        try { Resolve-ScreenSet -Manifest $m -Root $dir -Names 'nope' | Out-Null } catch { $threw = $true }
        Assert-True $threw 'an unknown name must refuse'
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Test-Case 'pins are enforced: a changed grammar, word list or queries file, a missing pin or a wrong word count refuses and names how to re-pin' {
    $dir = New-TestTempDir
    try {
        $m = New-ScreenFixture $dir
        Resolve-ScreenSet -Manifest $m -Root $dir -Names 'tam' | Out-Null
        $expectRefusal = {
            param([string]$Pattern, [string]$Why)
            $msg = $null
            try { Resolve-ScreenSet -Manifest $m -Root $dir -Names 'tam' | Out-Null } catch { $msg = $_.Exception.Message }
            Assert-True ($null -ne $msg) "$Why must refuse"
            Assert-True ($msg -match $Pattern) "$Why : $msg"
            Assert-True ($msg -match 're-pin') "$Why : the message must say how to re-pin: $msg"
        }
        $tam = Join-Path $dir 'tam'
        [IO.File]::WriteAllText("$tam/g.xml", 'changed'); & $expectRefusal 'grammar file does not match' 'a changed grammar'
        [IO.File]::WriteAllText("$tam/g.xml", 'grammar tam')
        [IO.File]::WriteAllText("$tam/q.json", '{"x":1}'); & $expectRefusal 'queries file does not match' 'a changed queries file'
        [IO.File]::WriteAllText("$tam/q.json", '{}')
        [IO.File]::WriteAllText("$tam/w.tsv", "other`t1`n"); & $expectRefusal 'word list file does not match' 'a changed word list'
        [IO.File]::WriteAllText("$tam/w.tsv", "word`t1`n`n")
        $m.entries[0].word_count = 2; & $expectRefusal 'has 1 word' 'a wrong word count'
        $m.entries[0].word_count = 1
        $m.entries[0].queries_sha256 = $null; & $expectRefusal 'no sha256 pin for its queries' 'a missing queries pin'
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Test-Case 'a refused or stopped cascade build, or a refused query, in any run is a problem; a built one is not' {
    $ok = [PSCustomObject]@{ Label = 'before full run'; Build = 'built'; BuildStatus = 'built'; RefusedQueries = @() }
    Assert-True ($null -eq (Get-ScreenBuildProblem -Summaries @($ok, $ok)))
    $refused = [PSCustomObject]@{ Label = 'after one-word run (round 2)'; Build = 'refused (construct.guess-roots)'; BuildStatus = 'refused'; RefusedQueries = @() }
    $p = Get-ScreenBuildProblem -Summaries @($ok, $refused)
    Assert-True ($p -match 'after one-word run \(round 2\)' -and $p -match 'never a measurement') $p
    $stopped = [PSCustomObject]@{ Label = 'x'; Build = 'stopped (deadline)'; BuildStatus = 'stopped'; RefusedQueries = @() }
    Assert-True ($null -ne (Get-ScreenBuildProblem -Summaries @($stopped)))
    $q = [PSCustomObject]@{ Label = 'x'; Build = 'built'; BuildStatus = 'built'; RefusedQueries = @('root-0') }
    Assert-True ((Get-ScreenBuildProblem -Summaries @($q)) -match 'root-0')
}

Test-Case 'a refused build on both sides yields REFUSED for every component, so the exit code is 3, not a verdict' {
    $dir = New-TestTempDir
    try {
        $p = Write-Batch $dir 's.json' @('{"build":{"status":"refused","reason":"construct.guess-roots"},"counts":{"yes":0,"no":0,"undecided":5},"queries":{"q":{"status":"refused"}}}')
        $m = Read-ScreenSummary $p
        Assert-Equal 'refused' $m.BuildStatus
        Assert-Equal 'q' ($m.RefusedQueries -join ',')
        $m | Add-Member -NotePropertyName Label -NotePropertyValue 'before full run'
        $problem = Get-ScreenBuildProblem -Summaries @($m, $m)
        $vs = foreach ($i in 1..3) { (Get-InstructionVerdict -BeforeNet @(100, 101) -AfterNet @(50, 51) -DifferingWords 0 -Problem $problem).Verdict }
        Assert-Equal 'REFUSED' (Get-ScreenOverallVerdict -Verdicts @($vs) -Amortised 'GO')
        Assert-Equal 3 (Get-VerdictExitCode -Verdicts @('REFUSED'))
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

# Per-round values: build+load (one-word runs) and per-word (full minus one-word), five rounds per side.
$script:b0 = [double[]]@(700e6, 702e6, 698e6, 701e6, 699e6)

Test-Case 'amortised cost divides the whole-list net by the list size: hand-computed synthetic' {
    # build+load 1000, whole-list net 400 over 4 words: per-word 100, cost(1000) = 1000 + 1000 x 100 = 101000 (a missing division gives 401000).
    $c = Get-AmortisedCosts -Start ([double[]]@(1000)) -Net ([double[]]@(400)) -Words 1000 -ListWords 4
    Assert-Equal 101000 $c[0]
    $c = Get-AmortisedCosts -Start ([double[]]@(1000, 2000)) -Net ([double[]]@(400, 800)) -Words 10 -ListWords 4
    # round 1: 1000 + 10 x (400 / 4) = 2000; round 2: 2000 + 10 x (800 / 4) = 4000.
    Assert-Equal 2000 $c[0]; Assert-Equal 4000 $c[1]
    # build +100 (1000 -> 1100), whole-list per-word -20 per word (400 -> 320 over 4 words): cancel at 100 / 20 = 5 words.
    Assert-Equal 5 (Get-BreakEvenWords -StartBefore ([double[]]@(1000)) -StartAfter ([double[]]@(1100)) -NetBefore ([double[]]@(400)) -NetAfter ([double[]]@(320)) -ListWords 4)
    $threw = $false
    try { Get-AmortisedCosts -Start ([double[]]@(1)) -Net ([double[]]@(1)) -Words 1 -ListWords 0 | Out-Null } catch { $threw = $true }
    Assert-True $threw 'a zero-word list must be refused, not divided by'
}

Test-Case 'amortised cost reproduces Table 2 of the #1184 report from its raw full-run and one-word-run numbers' {
    # grammar, words, per-word base, per-word head, build+load base, build+load head, 1000-word total base, head (report Table 2). Net = per-word x words (the full run minus the one-word run covers the list).
    $rows = @(
        @('tam', 2000, 15360289, 11367293, 7515911492, 7501449485, 22876200880, 18868742256),
        @('swh', 2000, 1049774, 892487, 3050270826, 3027049819, 4100045306, 3919536824),
        @('sme', 2000, 15307144, 13169305, 21008928211, 20122928652, 36316072129, 33292234044),
        @('etu', 2219, 567097, 457228, 7553164156, 6913237180, 8120261498, 7370464775),
        @('amharic', 673, 990461112, 495510379, 4778019609, 4233046696, 995239131327, 499743425916))
    foreach ($r in $rows) {
        $w = $r[1]
        $b = (Get-AmortisedCosts -Start ([double[]]@($r[4])) -Net ([double[]]@($r[2] * $w)) -Words 1000 -ListWords $w)[0]
        $a = (Get-AmortisedCosts -Start ([double[]]@($r[5])) -Net ([double[]]@($r[3] * $w)) -Words 1000 -ListWords $w)[0]
        # per-word is rounded to an integer in the report, so allow 1000 instructions (0.5 x 1000 words) plus slack.
        Assert-True ([Math]::Abs($b - $r[6]) -le 1000) "$($r[0]) base $b vs $($r[6])"
        Assert-True ([Math]::Abs($a - $r[7]) -le 1000) "$($r[0]) head $a vs $($r[7])"
    }
}

Test-Case 'amortised verdict: a #1163-like case (build +0.9%, per-word -57%) is GO although build alone regresses' {
    $sb = $script:b0; $sa = [double[]]@($sb | ForEach-Object { $_ * 1.0086 })
    $nb = [double[]]@(20e3, 20.2e3, 19.8e3, 20.1e3, 19.9e3); $na = [double[]]@($nb | ForEach-Object { $_ * 0.43 })
    Assert-Equal 'NO-GO (regression)' (Get-InstructionVerdict -BeforeNet $sb -AfterNet $sa -DifferingWords 0).Verdict
    $v = Get-AmortisedVerdict -StartBefore $sb -StartAfter $sa -NetBefore $nb -NetAfter $na -ListWords 1 -Words 1000 -DifferingWords 0
    Assert-Equal 'GO' $v.Verdict
    Assert-Equal 'GO' (Get-ScreenOverallVerdict -Verdicts @('NO-GO (regression)', 'GO', 'GO') -Amortised $v.Verdict)
    Assert-Equal 0 (Get-VerdictExitCode -Verdicts @('GO'))
    $be = Get-BreakEvenWords -StartBefore $sb -StartAfter $sa -NetBefore $nb -NetAfter $na -ListWords 1
    Assert-True ($be -gt 0 -and $be -lt 1000) "break-even $be"
}

Test-Case 'amortised verdict: a per-word regression that outweighs a build saving at N=1000 is NO-GO, and fewer words can flip it' {
    $sb = $script:b0; $sa = [double[]]@($sb | ForEach-Object { $_ * 0.99 })
    $nb = [double[]]@(20e3, 20.2e3, 19.8e3, 20.1e3, 19.9e3); $na = [double[]]@($nb | ForEach-Object { $_ * 1.6 })
    $v = Get-AmortisedVerdict -StartBefore $sb -StartAfter $sa -NetBefore $nb -NetAfter $na -ListWords 1 -Words 1000 -DifferingWords 0
    Assert-Equal 'NO-GO (regression)' $v.Verdict
    Assert-Equal 'NO-GO (regression)' (Get-ScreenOverallVerdict -Verdicts @('GO', 'NO-GO (regression)', 'NO-GO (regression)') -Amortised $v.Verdict)
    Assert-Equal 10 (Get-VerdictExitCode -Verdicts @($v.Verdict))
    Assert-Equal 'GO' (Get-AmortisedVerdict -StartBefore $sb -StartAfter $sa -NetBefore $nb -NetAfter $na -ListWords 1 -Words 10 -DifferingWords 0).Verdict
    Assert-True ($null -ne (Get-BreakEvenWords -StartBefore $sb -StartAfter $sa -NetBefore $nb -NetAfter $na -ListWords 1))
}

Test-Case 'amortised verdict: no break-even when both move the same way; REFUSED wins over the amortised verdict' {
    $sb = $script:b0; $sa = [double[]]@($sb | ForEach-Object { $_ * 0.9 })
    $nb = [double[]]@(20e3, 20.2e3, 19.8e3, 20.1e3, 19.9e3); $na = [double[]]@($nb | ForEach-Object { $_ * 0.5 })
    Assert-True ($null -eq (Get-BreakEvenWords -StartBefore $sb -StartAfter $sa -NetBefore $nb -NetAfter $na -ListWords 1))
    $v = Get-AmortisedVerdict -StartBefore $sb -StartAfter $sa -NetBefore $nb -NetAfter $na -ListWords 1 -DifferingWords 0
    Assert-Equal 'GO' $v.Verdict
    Assert-Equal 'REFUSED' (Get-ScreenOverallVerdict -Verdicts @('GO', 'REFUSED', 'GO') -Amortised 'GO')
    Assert-Equal 'REFUSED' (Get-ScreenOverallVerdict -Verdicts @('GO', 'GO', 'GO') -Amortised 'REFUSED')
    Assert-Equal 'REFUSED' (Get-AmortisedVerdict -StartBefore $sb -StartAfter $sa -NetBefore $nb -NetAfter $na -ListWords 1 -DifferingWords 2).Verdict
    Assert-Equal 'REFUSED' (Get-AmortisedVerdict -StartBefore $sb -StartAfter $sa -NetBefore $nb -NetAfter $na -ListWords 1 -DifferingWords 0 -Problem 'build refused').Verdict
    Assert-Equal 3 (Get-VerdictExitCode -Verdicts @('REFUSED'))
}

Test-Case 'a differing screen row names the fields, never the word' {
    $dir = New-TestTempDir
    try {
        $a = Write-Batch $dir 'a.jsonl' @('{"type":"screen-row","index":0,"wordform":"secret","outcome":"yes"}', '{"type":"screen-row","index":1,"wordform":"w","outcome":"no","reason":"shape.invalid"}')
        $b = Write-Batch $dir 'b.jsonl' @('{"type":"screen-row","index":0,"wordform":"secret","outcome":"yes"}', '{"type":"screen-row","index":1,"wordform":"w","outcome":"undecided","reason":"budget.screen-states","uses":3}')
        $lines = @(Get-ScreenDiffNote -Before (Read-ScreenSignatures $a) -After (Read-ScreenSignatures $b))
        Assert-Equal 1 $lines.Count
        Assert-True ($lines[0] -match 'row 1' -and $lines[0] -match 'outcome "no" -> "undecided"' -and $lines[0] -match 'uses \(absent\) -> 3') $lines[0]
        Assert-True ($lines[0] -notmatch 'secret')
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Test-Case 'per-word share: below the floor refuses unless -WordRepeat raised it, and says which' {
    Assert-True ($null -eq (Get-PerWordShareProblem -SharePercent 40 -MinPercent 10))
    $p = Get-PerWordShareProblem -SharePercent 2.3 -MinPercent 10
    Assert-True ($p -match 'WordRepeat' -and $p -match '2\.3%') $p
    Assert-True ((Get-PerWordShareProblem -SharePercent 2.3 -MinPercent 10 -Repeated) -match 'even with -WordRepeat')
}

Test-Case 'the checked-in screen set names the rig gate and parses' {
    $m = [IO.File]::ReadAllText((Join-Path $PSScriptRoot "../instruction-compare/screen-grammars.json")) | ConvertFrom-Json
    $gate = @($m.entries | Where-Object gate | ForEach-Object name) | Sort-Object
    Assert-Equal 'etu,sme,swh,tam' ($gate -join ',')
    foreach ($e in $m.entries) { Assert-True ($e.grammar -and $e.words -and $e.grammar_sha256 -and $e.words_sha256) "entry $($e.name) is incomplete" }
}

Test-Case 'an exception mid-run still runs Stop, once, and the error surfaces' {
    $script:calls = @()
    $threw = $null
    try {
        Invoke-PmcCollection -Start { $script:calls += 'start' } -Stop { $script:calls += 'stop' } -Body { $script:calls += 'body'; throw 'boom' }
    } catch { $threw = $_.Exception.Message }
    Assert-Equal 'boom' $threw
    Assert-Equal 'start,body,stop' ($script:calls -join ',')
}

Test-Case 'a Start that fails still runs Stop and skips the body' {
    $script:calls = @()
    try { Invoke-PmcCollection -Start { $script:calls += 'start'; throw 'no start' } -Stop { $script:calls += 'stop' } -Body { $script:calls += 'body' } } catch { }
    Assert-Equal 'start,stop' ($script:calls -join ',')
}

Test-Case 'suggest with -TypoCount 3 builds exactly 3 requests from a longer probed list (#1261)' {
    $ok = [PSCustomObject]@{ screen = 'used'; results = @([PSCustomObject]@{ stopReason = 'none'; limits = @() }) }
    $typos = @('a', 'b', 'c', 'd', 'e', 'f')
    $answers = @($ok, $ok, $ok, $ok, $ok, $ok)
    $first = @(Select-FirstProbedTypos -Typos $typos -Answers $answers -Label 'g E1' -Count 3)
    Assert-Equal 3 $first.Count
    Assert-Equal 'a,b,c' ($first -join ',')
    Assert-Equal 3 @(New-SuggestRequestLines -Typos $first -Edits 1).Count
    $short = @(Select-FirstProbedTypos -Typos @('a', 'b') -Answers @($ok, $ok) -Label 'g E1' -Count 3)
    Assert-Equal 2 $short.Count
}

Test-Case 'a stopped pipeline (Ctrl+C) runs Stop' {
    # PipelineStoppedException ends the whole script (on Linux with exit 0), so the case runs in a child pwsh.
    $child = ". '$PSScriptRoot\..\_instruction-compare.ps1'; Invoke-PmcCollection -Start { Write-Output 'ran-start' } -Stop { Write-Output 'ran-stop' } -Body { throw [System.Management.Automation.PipelineStoppedException]::new() }"
    $out = (& pwsh -NoProfile -Command $child 2>&1 | Out-String)
    Assert-True ($out -match 'ran-start\s+ran-stop') "child output: $out"
}

Test-Case 'a clean run starts, runs the body and stops in order' {
    $script:calls = @()
    Invoke-PmcCollection -Start { $script:calls += 'start' } -Stop { $script:calls += 'stop' } -Body { $script:calls += 'body' }
    Assert-Equal 'start,body,stop' ($script:calls -join ',')
}

Test-Case 'a failing Stop after a body failure reports both' {
    $msg = $null
    try { Invoke-PmcCollection -Start { } -Stop { throw 'stop broke' } -Body { throw 'body broke' } } catch { $msg = $_.Exception.Message }
    Assert-True ($msg -match 'body broke' -and $msg -match 'stop broke') "got: $msg"
}

Test-Case 'a failing Stop on a clean body still throws' {
    $msg = $null
    try { Invoke-PmcCollection -Start { } -Stop { throw 'stop broke' } -Body { } } catch { $msg = $_.Exception.Message }
    Assert-Equal 'stop broke' $msg
}

Test-Case 'an already-active WPR session is refused, naming the session, the cancel command and leftover traces' {
    $threw = $false
    try {
        Assert-NoActiveWprSession -Listing @('Data Collector Set   Type   Status', 'WPR_initiated_WprApp_WPR System Collector   Trace   Running') -TempTraces @('H:\temp\WPR_initiated_x.etl (13400 MB)')
    } catch {
        $threw = $true
        $m = $_.Exception.Message
        Assert-True ($m -match 'WPR_initiated_WprApp_WPR System Collector') $m
        Assert-True ($m -match 'wpr\.exe -cancel') $m
        Assert-True ($m -match 'WPR_initiated_x\.etl') $m
    }
    Assert-True $threw 'an active session must throw'
}

Test-Case 'no WPR session passes' {
    Assert-NoActiveWprSession -Listing @('Data Collector Set   Type   Status', 'Circular Kernel Context Logger   Trace   Running')
}

Test-Case 'the PMC run is wrapped by Invoke-PmcCollection and checks for a live session before starting' {
    $src = Get-Content -Raw "$PSScriptRoot\..\instruction-compare.ps1"
    Assert-True ($src -match 'Invoke-PmcCollection') 'instruction-compare.ps1 must call Invoke-PmcCollection'
    Assert-True ($src.IndexOf('Assert-NoActiveWprSession') -lt $src.IndexOf('Invoke-PmcCollection')) 'session check must precede start'
}

Test-Case 'typo generator: splitmix64 matches its reference stream, OSA counts a transposition as one, candidates sit at the asked distance and repeat for a seed' {
    $r = [PgTypoRng]::new(0)
    Assert-Equal ([uint64]16294208416658607535) $r.Next()
    Assert-Equal 1 ([PgTypo]::Osa([PgTypo]::CodePoints('abcd'), [PgTypo]::CodePoints('abdc')))
    Assert-Equal 2 ([PgTypo]::Osa([PgTypo]::CodePoints('abcd'), [PgTypo]::CodePoints('bcda')))
    $alphabet = [int[]][char[]]'abcdefg'
    foreach ($e in 1, 2) {
        $a = [PgTypo]::Candidates([PgTypoRng]::new(1059), 'abcdef', $alphabet, $e, 20)
        $b = [PgTypo]::Candidates([PgTypoRng]::new(1059), 'abcdef', $alphabet, $e, 20)
        Assert-True ($a.Count -gt 0) "no candidate at edit $e"
        Assert-Equal ($a -join ',') ($b -join ',') 'same seed, same candidates'
        foreach ($c in $a) { Assert-Equal $e ([PgTypo]::Osa([PgTypo]::CodePoints('abcdef'), [PgTypo]::CodePoints($c))) "candidate at edit $e" }
    }
    $shuf = [PgTypo]::Shuffle([string[]]@('a', 'b', 'c', 'd', 'e'), [PgTypoRng]::new(1059))
    Assert-Equal 'a,b,c,d,e' (($shuf | Sort-Object) -join ',') 'a shuffle is a permutation'
}

Test-Case 'suggest source words: NFC, 4 to 14 letters, distinct, from the first column only' {
    $dir = New-TestTempDir
    try {
        $f = Write-Batch $dir 'w.tsv' @("abcd`t9", "abcd`t1", "ab`t3", "abc1`t2", "abcdefghijklmnop`t1", "form`tcount", "efgh`t4")
        $w = @(Get-SuggestSourceWords -Path $f -Seed 1059)
        Assert-Equal 'abcd,efgh' (($w | Sort-Object) -join ',')
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Test-Case 'serve check lines chunk at 64 words and read back one flag per word' {
    $words = [string[]]@(1..130 | ForEach-Object { "w$_" })
    $lines = @(New-ServeCheckLines -Words $words)
    Assert-Equal 3 $lines.Count
    Assert-Equal 64 @(($lines[0] | ConvertFrom-Json).checks).Count
    Assert-Equal 2 @(($lines[2] | ConvertFrom-Json).checks).Count
    $dir = New-TestTempDir
    try {
        $f = Write-Batch $dir 'r.jsonl' @('{"type":"ready"}', '{"type":"result","results":[{"status":"accepted"},{"status":"unknown"}]}', '{"type":"result","results":[{"status":"accepted"}]}')
        Assert-Equal 'True,False,True' ((Read-ServeAccepted $f) -join ',')
        $e = Write-Batch $dir 'e.jsonl' @('{"type":"error","code":"bad_request"}')
        $threw = $false; try { Read-ServeAccepted $e | Out-Null } catch { $threw = $true }
        Assert-True $threw 'an error line must refuse'
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Test-Case 'suggest signatures drop the request word, id, hashes and times but keep the suggestions; a differing one is named without its words' {
    $dir = New-TestTempDir
    try {
        $mk = { param($sug, $ms, $hash) '{"configHash":"' + $hash + '","grammarId":"g' + $hash + '","id":"s1","maxEditsApplied":1,"op":"suggest","results":[{"candidatesTried":10,"complete":true,"elapsedMs":' + $ms + ',"screenedOut":7,"status":"suggestions","suggestions":' + $sug + ',"verified":3}],"screen":"used","type":"result","word":"typo"}' }
        $a = Write-Batch $dir 'a.jsonl' @('{"type":"ready","loadMs":5}', (& $mk '[{"edits":1,"kind":"edit","word":"secretone"}]' 12 'aa'))
        $b = Write-Batch $dir 'b.jsonl' @('{"type":"ready","loadMs":9}', (& $mk '[{"edits":1,"kind":"edit","word":"secretone"}]' 99 'bb'))
        $c = Write-Batch $dir 'c.jsonl' @('{"type":"ready"}', (& $mk '[{"edits":1,"kind":"edit","word":"secrettwo"},{"edits":1,"kind":"edit","word":"x"}]' 12 'aa'))
        $sa = Read-SuggestSignatures $a; $sb = Read-SuggestSignatures $b; $sc = Read-SuggestSignatures $c
        Assert-Equal 0 (Compare-BatchSignatures -Before $sa -After $sb).Differ
        Assert-Equal 1 (Compare-BatchSignatures -Before $sa -After $sc).Differ
        Assert-True ($sa[0] -match 'secretone' -and $sa[0] -notmatch 'typo' -and $sa[0] -notmatch 'elapsedMs')
        $note = (Get-SuggestDiffNote -Before $sa -After $sc) -join "`n"
        Assert-True ($note -match 'results\[0\]\.suggestions 1 -> 2' -and $note -notmatch 'secret') $note
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Test-Case 'a suggest run is a measurement only with the screen used and no deadline stop' {
    $ok = [PSCustomObject]@{ screen = 'used'; results = @([PSCustomObject]@{ candidatesTried = 4; verified = 1; screenedOut = 3; limits = @() }) }
    Assert-True ($null -eq (Get-SuggestRunProblem -Answers @($ok) -Label 'x'))
    $t = Get-SuggestTotals -Answers @($ok, $ok)
    Assert-Equal 8 $t.Tried; Assert-Equal 6 $t.ScreenedOut
    $noScreen = [PSCustomObject]@{ screen = 'unavailable'; results = @() }
    Assert-True ((Get-SuggestRunProblem -Answers @($ok, $noScreen) -Label 'full run') -match "full run, request 2: screen is 'unavailable'")
    $late = [PSCustomObject]@{ screen = 'used'; results = @([PSCustomObject]@{ stopReason = 'deadline' }) }
    Assert-True ((Get-SuggestRunProblem -Answers @($late) -Label 'x') -match 'deadline')
}

Test-Case '-MaxEdits: a comma string or a list parses to the distinct distances 1 and 2, in order; anything else throws' {
    Assert-Equal '1,2' ((ConvertTo-MaxEditsList -Values @('1,2')) -join ',')
    Assert-Equal '2,1' ((ConvertTo-MaxEditsList -Values @('2', '1')) -join ',')
    Assert-Equal '1' ((ConvertTo-MaxEditsList -Values @('1')) -join ',')
    Assert-Equal '1,2' ((ConvertTo-MaxEditsList -Values @('1,1', '2,1')) -join ',') 'duplicates make one unit'
    foreach ($bad in @('3', 'x', '0', '1,3')) {
        $threw = $false; try { ConvertTo-MaxEditsList -Values @($bad) | Out-Null } catch { $threw = $true }
        Assert-True $threw "-MaxEdits '$bad' must throw"
    }
    $threw = $false; try { ConvertTo-MaxEditsList -Values @() | Out-Null } catch { $threw = $true }
    Assert-True $threw 'no distance must throw'
}

Test-Case 'a suggest run stopped on timed_out is refused, and a max_suggestions stop is a normal answer' {
    $timed = [PSCustomObject]@{ screen = 'used'; results = @([PSCustomObject]@{ stopReason = 'none'; limits = @('timed_out') }) }
    Assert-True ((Get-SuggestRunProblem -Answers @($timed) -Label 'x') -match 'deadline')
    $capped = [PSCustomObject]@{ screen = 'used'; results = @([PSCustomObject]@{ complete = $false; stopReason = 'max_suggestions'; limits = @('ball_capped'); candidatesTried = 9; verified = 2; screenedOut = 7 }) }
    Assert-True ($null -eq (Get-SuggestRunProblem -Answers @($capped) -Label 'x')) 'max_suggestions with complete false and a ball_capped note is not a refusal'
}

Test-Case 'the probe keeps typos that finish inside their deadline, drops deadline stops, and refuses a screen that was not used' {
    $ok = [PSCustomObject]@{ screen = 'used'; results = @([PSCustomObject]@{ stopReason = 'none'; limits = @() }) }
    $late = [PSCustomObject]@{ screen = 'used'; results = @([PSCustomObject]@{ stopReason = 'deadline'; limits = @() }) }
    $kept = (Select-ProbedTypos -Typos @('a', 'b', 'c', 'd') -Answers @($ok, $late, $ok, $late) -Label 'g E1')
    Assert-Equal 'a,c' ($kept -join ',')
    $none = (Select-ProbedTypos -Typos @('a') -Answers @($late) -Label 'g E1')
    Assert-Equal 0 $none.Count
    $unavailable = [PSCustomObject]@{ screen = 'unavailable'; results = @() }
    $msg = $null; try { Select-ProbedTypos -Typos @('a', 'b') -Answers @($ok, $unavailable) -Label 'g E1' | Out-Null } catch { $msg = $_.Exception.Message }
    Assert-True ($msg -match 'probe request 2' -and $msg -match "screen is 'unavailable'") "got: $msg"
    $msg = $null; try { Select-ProbedTypos -Typos @('a', 'b') -Answers @($ok) -Label 'g E1' | Out-Null } catch { $msg = $_.Exception.Message }
    Assert-True ($msg -match 'answered 1 of 2') "got: $msg"
}

Test-Case 'a low per-word share for suggest says to raise -TypoCount, not -WordRepeat' {
    $p = Get-PerWordShareProblem -SharePercent 2.3 -MinPercent 10 -Requests
    Assert-True ($p -match '-TypoCount' -and $p -match 'not valid for suggest') $p
    Assert-True ($null -eq (Get-PerWordShareProblem -SharePercent 40 -MinPercent 10 -Requests))
}

Test-Case 'suggest refuses -WordRepeat above 1, a -MaxEdits other than 1 and 2, and a -TypoCount under 2, before measuring anything' {
    $dir = New-TestTempDir
    try {
        $f = Write-Batch $dir 'x.txt' @('x')
        $script = Join-Path $PSScriptRoot '..\instruction-compare.ps1'
        $pwsh = (Get-Process -Id $PID).Path
        $run = { param($more) $out = & $pwsh -NoProfile -File $script -Before $f -After $f -Command suggest -Grammars $f -Words $f @more 2>&1; [PSCustomObject]@{ Code = $LASTEXITCODE; Text = ($out -join "`n") } }
        $r = & $run @('-WordRepeat', '2')
        Assert-True ($r.Code -eq 2 -and $r.Text -match 'REFUSED: -WordRepeat is not valid for -Command suggest') $r.Text
        $r = & $run @('-MaxEdits', '3')
        Assert-True ($r.Code -eq 2 -and $r.Text -match "-MaxEdits are 1 and/or 2, not '3'") $r.Text
        $r = & $run @('-TypoCount', '1')
        Assert-True ($r.Code -eq 2 -and $r.Text -match '-TypoCount is at least 2') $r.Text
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

function New-StemsAnswer([string[]]$Status = @('choices'), [string]$Stop = '', [string[]]$ResultStops = @(), [string[]]$Limits = @(), [bool]$Complete = $true) {
    $results = @(for ($i = 0; $i -lt $Status.Count; $i++) {
        $r = [ordered]@{ word = "w$i"; form = 'asWritten'; status = $Status[$i]; choices = @(if ($Status[$i] -eq 'choices') { @{ stem = "s$i"; classes = @(@{ id = 'sig_x' }); parse = @{ morphemes = @("s$i") } } }); complete = $true }
        if ($i -lt $ResultStops.Count -and $ResultStops[$i]) { $r.complete = $false; $r.stopReason = $ResultStops[$i] }
        if ($Limits.Count -gt 0 -and $i -eq 0) { $r.limits = $Limits }
        $r
    })
    $a = [ordered]@{ type = 'result'; op = 'stems'; id = 's1'; results = $results; complete = $Complete }
    if ($Stop) { $a.stopReason = $Stop }
    return ($a | ConvertTo-Json -Depth 10 -Compress | ConvertFrom-Json)
}

Test-Case 'a stems word list keeps the first column, NFC, distinct, 1 to 64 characters without spaces' {
    $dir = New-TestTempDir
    try {
        $long = 'x' * 65
        $f = Write-Batch $dir 'w.tsv' @("alpha`t5", 'alpha', "e$([char]0x301)`t2", '', 'two words', $long, 'beta')
        $w = @(Read-StemsWordList -Path $f)
        Assert-Equal "alpha,$([char]0xE9),beta" ($w -join ',')
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Test-Case 'stems requests chunk the words, number the ids, leave limit out at 0 and carry timeoutMs 10000' {
    $one = @(New-StemsRequestLines -Words @('a', 'b', 'c'))
    Assert-Equal 3 $one.Count
    $r = $one[1] | ConvertFrom-Json
    Assert-True ($r.op -eq 'stems' -and $r.id -eq 's2' -and @($r.words).Count -eq 1 -and $r.words[0] -eq 'b' -and $r.timeoutMs -eq 10000) $one[1]
    Assert-True ($null -eq $r.PSObject.Properties['limit']) 'no limit field when unlimited'
    $chunks = @(New-StemsRequestLines -Words @('a', 'b', 'c') -WordsPerRequest 2 -Limit 5)
    Assert-Equal 2 $chunks.Count
    $c2 = $chunks[1] | ConvertFrom-Json
    Assert-True (@($c2.words).Count -eq 1 -and $c2.limit -eq 5) $chunks[1]
}

Test-Case 'a stems answer is cut by a deadline, a work or memory cap, a timed-out parse, or an early end; a max_choices or classes_capped stop is not' {
    Assert-Equal 0 (Get-StemsStopKinds (New-StemsAnswer)).Count
    Assert-Equal 'deadline' ((Get-StemsStopKinds (New-StemsAnswer -Stop 'deadline' -Complete $false)) -join ',')
    Assert-Equal 'work_limit' ((Get-StemsStopKinds (New-StemsAnswer -Status @('none', 'choices') -ResultStops @('work_limit'))) -join ',')
    Assert-Equal 'memory_limit' ((Get-StemsStopKinds (New-StemsAnswer -ResultStops @('memory_limit'))) -join ',')
    Assert-Equal 'timed_out' ((Get-StemsStopKinds (New-StemsAnswer -Limits @('timed_out'))) -join ',')
    Assert-Equal 'incomplete' ((Get-StemsStopKinds (New-StemsAnswer -Complete $false)) -join ',')
    Assert-Equal 0 (Get-StemsStopKinds (New-StemsAnswer -ResultStops @('max_choices'))).Count
    Assert-Equal 0 (Get-StemsStopKinds (New-StemsAnswer -ResultStops @('classes_capped') -Limits @('classes_capped'))).Count
}

Test-Case 'a stems run with any stop is refused, naming the request and the kind, never a word' {
    $ok = New-StemsAnswer
    Assert-True ($null -eq (Get-StemsRunProblem -Answers @($ok, $ok) -Label 'x'))
    $cut = New-StemsAnswer -ResultStops @('memory_limit')
    $p = Get-StemsRunProblem -Answers @($ok, $cut) -Label 'after full run (round 2)'
    Assert-True ($p -match 'after full run \(round 2\), request 2: cut by a limit \(memory_limit\)' -and $p -notmatch 'w0') $p
    Assert-True ((Get-StemsRunProblem -Answers @((New-StemsAnswer -Stop 'deadline' -Complete $false)) -Label 'x') -match 'deadline')
    $notBatch = [PSCustomObject]@{ type = 'result'; op = 'stems'; word = 'w'; status = 'choices' }
    Assert-True ((Get-StemsRunProblem -Answers @($notBatch) -Label 'x') -match 'not a proposals answer')
}

Test-Case 'a binary that reports lane-check counts is refused, in an answer and in describe' {
    $checked = New-StemsAnswer
    $checked | Add-Member -NotePropertyName stats -NotePropertyValue ([PSCustomObject]@{ laneChecks = [PSCustomObject]@{ compared = 4; prefixChecked = 0; skipped = 0 } })
    Assert-True ((Get-StemsRunProblem -Answers @($checked) -Label 'x') -match 'lane-check counts')
    Assert-True (Test-HasLaneCheckCounts ('{"interfaces":{"counters":{"laneChecks":{"compared":1}}}}' | ConvertFrom-Json))
    Assert-True (-not (Test-HasLaneCheckCounts ('{"interfaces":{"serveOps":{"stems":{"version":1}}}}' | ConvertFrom-Json)))
    $msg = $null; try { Select-StemsRequestsWithoutStop -Answers @($checked) -Requests 1 -Label 'g before' | Out-Null } catch { $msg = $_.Exception.Message }
    Assert-True ($msg -match 'lane-check counts') "got: $msg"
}

Test-Case 'the stems probe keeps the requests with no stop and counts them against the request count' {
    $ok = New-StemsAnswer
    $late = New-StemsAnswer -Stop 'deadline' -Complete $false
    $kept = @(Select-StemsRequestsWithoutStop -Answers @($ok, $late, $ok, (New-StemsAnswer -ResultStops @('work_limit'))) -Requests 4 -Label 'g before')
    Assert-Equal '0,2' ($kept -join ',')
    $none = @(Select-StemsRequestsWithoutStop -Answers @($late) -Requests 1 -Label 'g before')
    Assert-Equal 0 $none.Count
    $msg = $null; try { Select-StemsRequestsWithoutStop -Answers @($ok) -Requests 2 -Label 'g before' | Out-Null } catch { $msg = $_.Exception.Message }
    Assert-True ($msg -match 'answered 1 of 2') "got: $msg"
}

Test-Case 'stems signatures drop the id, time and hash fields and keep the choices; a differing request is named by counts, not words' {
    $dir = New-TestTempDir
    try {
        $mk = { param($n, $ms) '{"configHash":"h' + $ms + '","id":"s1","op":"stems","results":[{"word":"secretword","status":"choices","complete":true,"elapsedMs":' + $ms + ',"choices":[' + (@(1..$n | ForEach-Object { '{"stem":"secretstem' + $_ + '"}' }) -join ',') + ']}],"complete":true,"type":"result"}' }
        $a = Write-Batch $dir 'a.out' @((& $mk 2 5))
        $b = Write-Batch $dir 'b.out' @((& $mk 2 9))
        $c = Write-Batch $dir 'c.out' @((& $mk 3 5))
        $sa = Read-StemsSignatures $a; $sb = Read-StemsSignatures $b; $sc = Read-StemsSignatures $c
        Assert-Equal $sa[0] $sb[0] 'time and hash fields do not count'
        Assert-True ($sa[0] -ne $sc[0]) 'a third choice does'
        $note = (Get-StemsDiffNote -Before $sa -After $sc) -join "`n"
        Assert-True ($note -match 'request 1: result 1 \(choices 2 -> 3\)' -and $note -notmatch 'secret') $note
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Test-Case 'stems totals count words by status and the choices in all' {
    $t = Get-StemsTotals -Answers @((New-StemsAnswer -Status @('choices', 'none')), (New-StemsAnswer -Status @('accepted', 'choices')))
    Assert-True ($t.Words -eq 4 -and $t.Choices -eq 2 -and $t.None -eq 1 -and $t.Accepted -eq 1 -and $t.ChoiceCount -eq 2) ($t | ConvertTo-Json -Compress)
}

Test-Case 'describe lists the stems serve op under interfaces.serveOps, or the binary is refused' {
    $yes = '{"interfaces":{"serveOps":{"check":{},"stems":{"version":1}}}}'
    Assert-True (Test-DescribesServeOp $yes 'stems')
    Assert-True (-not (Test-DescribesServeOp '{"interfaces":{"serveOps":{"check":{}}}}' 'stems'))
    Assert-True (-not (Test-DescribesServeOp '{"commands":[]}' 'stems'))
    Assert-True (-not (Test-DescribesServeOp $null 'stems'))
}

Test-Case 'a low per-request share for stems names -RequestCount' {
    $p = Get-PerWordShareProblem -SharePercent 2.3 -MinPercent 10 -Requests -RaiseFlag '-RequestCount'
    Assert-True ($p -match 'larger -RequestCount') $p
}

Test-Case 'stems refuses -WordRepeat above 1, a -RequestCount under 2 and a bad -WordsPerRequest before measuring anything' {
    $dir = New-TestTempDir
    try {
        $f = Write-Batch $dir 'x.txt' @('x')
        $script = Join-Path $PSScriptRoot '..\instruction-compare.ps1'
        $pwsh = (Get-Process -Id $PID).Path
        $run = { param($more) $out = & $pwsh -NoProfile -File $script -Before $f -After $f -Command stems -Grammars $f -Words $f @more 2>&1; [PSCustomObject]@{ Code = $LASTEXITCODE; Text = ($out -join "`n") } }
        $r = & $run @('-WordRepeat', '2')
        Assert-True ($r.Code -eq 2 -and $r.Text -match 'REFUSED: -WordRepeat is not valid for -Command stems') $r.Text
        $r = & $run @('-RequestCount', '1')
        Assert-True ($r.Code -eq 2 -and $r.Text -match '-RequestCount is at least 2') $r.Text
        $r = & $run @('-WordsPerRequest', '0')
        Assert-True ($r.Code -eq 2 -and $r.Text -match '-WordsPerRequest is 1 to 500') $r.Text
        $r = & $run @('-StemsLimit', '-1')
        Assert-True ($r.Code -eq 2 -and $r.Text -match '-StemsLimit is 0') $r.Text
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Test-Case 'a stop on either side refuses the stems jobs, and the lane-check and stems-op checks in describe refuse the binary' {
    $dir = New-TestTempDir
    try {
        $tsv = { param($name, $answer) $f = Join-Path $dir $name; [IO.File]::WriteAllText($f, ($answer | ConvertTo-Json -Depth 10 -Compress) + "`n"); $f }
        $okF = & $tsv 'ok.out' (New-StemsAnswer)
        $cutF = & $tsv 'cut.out' (New-StemsAnswer -ResultStops @('work_limit'))
        $job = { param($side, $f) [PSCustomObject]@{ Side = $side; Kind = 'full'; Round = 1; Tsv = $f } }
        Assert-True ($null -eq (Get-StemsJobsProblem -Jobs @((& $job 'before' $okF), (& $job 'after' $okF))))
        $p = Get-StemsJobsProblem -Jobs @((& $job 'before' $okF), (& $job 'after' $cutF))
        Assert-True ($p -match '^after full run \(round 1\), request 1: cut by a limit \(work_limit\)') "after-side stop not refused: $p"
        $p = Get-StemsJobsProblem -Jobs @((& $job 'before' $cutF), (& $job 'after' $okF))
        Assert-True ($p -match '^before full run') "before-side stop not refused: $p"
        $good = '{"interfaces":{"serveOps":{"stems":{"version":1}}}}'
        Assert-StemsDescribe -DescribeJson $good -Exe 'x.exe'
        $msg = $null; try { Assert-StemsDescribe -DescribeJson '{"interfaces":{"serveOps":{"stems":{},"laneChecks":{"compared":1}}}}' -Exe 'x.exe' } catch { $msg = $_.Exception.Message }
        Assert-True ($msg -match 'lane-check counts in --describe') "laneChecks describe not refused: $msg"
        $msg = $null; try { Assert-StemsDescribe -DescribeJson '{"interfaces":{"serveOps":{"check":{}}}}' -Exe 'x.exe' } catch { $msg = $_.Exception.Message }
        Assert-True ($msg -match 'does not list a stems op') "missing stems op not refused: $msg"
    } finally { Remove-Item -LiteralPath $dir -Recurse -Force }
}

Write-TestSummary
