<#
  .SYNOPSIS
  Before/after retired-instruction comparison of two `pangloss` binaries, per grammar, with a 95% confidence interval and a verdict.

  .DESCRIPTION
  The standard check for an algorithm improvement: wall time and work_steps do not decide it.
  For each grammar/word-list pair, runs `pangloss batch --threads 1` with both binaries, -Repeats rounds each,
  alternating which side goes first. Each round gives one parse count per side, counted directly where the backend can:
    callgrind  collects only inside `Morpher::parse_word_run` (--toggle-collect), so the grammar load is never counted.
    PMC        when both binaries list `batch --phase-marks`, the run passes it: the process starts and joins a spinning thread
               at each edge of the parse loop, and the trace reader totals what the process runs between them.
  Otherwise (PMC, a binary without the flag) each round also runs each side on an empty word list; that run is the
  grammar-load cost and is subtracted from the same round's full run, and a grammar whose load exceeds -MaxLoadRatio times
  its parse is refused: the load's noise then decides the figure (#277, #278).

  Windows: every run happens inside one PMC trace taken through the PanGloss PMC Start/Stop scheduled tasks (no
  elevation); each run's process is pinned to one CPU and its instructions are totalled from the trace, counting only
  the last process to hold its pid. Rows are buffered (batch --no-flush) when both binaries have the flag.
  Linux/WSL: each run is `valgrind --tool=callgrind` with std HashMap keys pinned by an LD_PRELOAD shim and mimalloc's time-based purge off (MIMALLOC_PURGE_DELAY=-1).

  Refuses, naming why, when the PMC tasks are absent, the trace lost events, missed a process or a phase mark, a run exited
  nonzero, callgrind collected nothing inside the parse function, the subtracted load dwarfs the parse, or any word's status or signature differs between the binaries (reported as a count; no verdict).
  -Command stems measures `pangloss serve` answering `stems` requests (proposals), -RequestCount per grammar and -WordsPerRequest words each (-StemsLimit caps choices; -UnknownOnly keeps the words the Before binary rejects),
  PMC on Windows only, one request alone subtracted, the AMORTISED verdict as OVERALL. Requests the Before binary cuts (deadline, work or memory cap, timed-out parse) are set aside; a stop on either side in any measured run, or a binary
  reporting lane-check counts, refuses. -WordRepeat is refused. Word text is never printed. See .claude/skills/land-an-optimization/sweep.md.

  Word text is never printed or kept: batch output goes to a temp directory that is deleted on exit.

  -Command screen measures `pangloss screen` (or `screen --query` when -Queries / the set names a queries file) the same way:
  PMC on Windows only, `--threads 1`, the same Welch verdict, and the subtraction path always (screen has no phase marks).
  The "empty" run of each round is a one-word list (screen refuses an empty file; the word is the list's first), so it costs
  the grammar load plus the cascade build plus one word. Each grammar then gets three verdicts: build+load (the one-word
  runs), per-word (full run minus the same round's one-word run) and total (full run), printed as information; then an AMORTISED verdict
  on cost(N) = build+load + N x per-word per round (per-word = the per-word run / the words in the list, repeats included), N = -AmortiseWords (default 1000), and a break-even word count when
  build and per-word move in opposite directions. OVERALL is REFUSED if any component is refused, else the amortised verdict; it sets the exit code.
  Refused, never measured: a cascade build or query that is not `built` on either side in any run (full or one-word), a pinned file that
  differs from screen-grammars.json, and a per-word share under -MinPerWordShare percent of the full run (raise -WordRepeat). -Set picks grammars from rust/tools/instruction-compare/screen-grammars.json
  under -Root (or PANGLOSS_SCREEN_COMPARE_ROOT); see .claude/skills/land-an-optimization/sweep.md, "Screen".

  -Command suggest measures `pangloss serve` answering `suggest` requests (the speller's edit-tier search), the same way as screen: PMC on
  Windows only, one-word runs subtracted, the three component verdicts as information and the AMORTISED verdict as OVERALL (N = -AmortiseWords, here a count of requests: cost(N) = build+load + N x per-request, per-request = the full run minus the first request alone, over the list's other requests). Each run is one `serve --project <grammar>` process fed a
  file of suggest requests on stdin and ended by end of input; the "one-word" run is the first request alone, so build+load covers the grammar
  load, the screen's cascade build (which the first request waits for) and one search. Inputs are a grammar and a `word<TAB>count` list (or `-Set`,
  pins enforced; queries are ignored): typos are generated from it, deterministically (-Seed, default 1059; the speller_measure.rs rules: 4 to 14
  letters, one substitution, deletion, insertion or adjacent transposition per edit, uniform over the originals' alphabet, exactly -MaxEdits
  edits by optimal string alignment), kept only when `check` on the Before binary does not accept them and a probe `suggest` on it ends inside its deadline, -TypoCount of them (default 30) for each of
  -MaxEdits (default 1,2). Each grammar and edit distance is one measurement unit, with its own verdicts. Requests ask maxEdits E, timeoutMs 10000
  (the protocol's maximum) and maxSuggestions 10. The comparison is the whole answer minus the request's word and id, the version-valued
  hashes and any time field; the numbers of candidatesTried, verified and screenedOut are printed. Refused, never measured: a `suggest` that is not
  answered with a result, a screen not `used`, a search that stopped on its deadline, an answer that differs between the sides or between repeats,
  fewer than -TypoCount typos for a unit, and a per-word share under -MinPerWordShare (raise -TypoCount). -WordRepeat is refused for suggest: a repeated request finds its candidates in the session's verdict cache, so its cost is not a request's cost. The requests of one run share that cache, the same way on both sides, so the comparison is valid but per-request cost is not independent of the requests before it. Typo and word text is never printed (only in the temp directory).

  Verdict, from Welch's t interval (95%, two-sided) on the per-round parse counts of the two sides and a minimum
  effect of MinPercent (default 0.5%), always printed with the interval:
    GO                  the interval lies below zero and the change is at least MinPercent smaller.
    NO-GO (regression)  the interval lies above zero and the change is at least MinPercent larger.
    NO-GO (no change)   the whole interval lies within +/- MinPercent.
    INCONCLUSIVE        anything else: the interval is too wide to claim either; rerun with more -Repeats.
  Instrument check: a binary compared with itself must read neither GO nor NO-GO (regression). Run it once per
  machine session, or when a verdict looks odd; it is not part of every comparison and sets no threshold.

  Exit codes: 0 every grammar GO; 10 at least one NO-GO and no grammar INCONCLUSIVE or refused; 11 at least one
  grammar INCONCLUSIVE and none refused; 3 at least one grammar refused (a differing word, SKIPPED rows, a row-count
  mismatch, a non-positive parse count); 2 the whole run refused (PMC tasks absent, trace lost or failed to process
  events, a run failed, another run holds the machine-wide lock, bad arguments).

  .EXAMPLE
  pwsh -NoProfile -File rust/tools/instruction-compare.ps1 -Before old.exe -After new.exe -Grammars g-hc.xml -Words g.txt
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Before,
    [Parameter(Mandatory)][string]$After,
    [string[]]$Grammars = @(),
    [string[]]$Words = @(),
    [ValidateSet('batch', 'screen', 'suggest', 'stems')][string]$Command = 'batch',
    # suggest only: typo counts per grammar and edit distance, edit distances to measure, and the typo generator's seed.
    [int]$TypoCount = 30,
    [string[]]$MaxEdits = @('1', '2'),
    [uint64]$Seed = 1059,
    # stems only: requests per unit (at least 2), words per request (1 = one-word requests), and `limit` (0 = every choice found; absent from the request).
    [int]$RequestCount = 30,
    [int]$WordsPerRequest = 1,
    [int]$StemsLimit = 0,
    # stems only: keep only the words the Before binary's `check` rejects (the unknown words of a running text), judged once outside the trace.
    [switch]$UnknownOnly,
    # screen only: one pangloss.screen-queries file per grammar ('' for none), or none at all.
    [string[]]$Queries = @(),
    # screen and suggest: grammar names from screen-grammars.json (or `gate` for tam, swh, sme, etu; `all`), read under -Root.
    [string[]]$Set = @(),
    [string]$Root = '',
    # screen only: measure the grammars plain even where the set names a queries file.
    [switch]$NoQuery,
    # screen only (refused for suggest: a repeated request hits the session's verdict cache): screen the word list this many times over in each full run. A word's cost does not depend on the words before it, so this scales the per-word figure above the run-to-run noise of a 700M-instruction build.
    [int]$WordRepeat = 1,
    # screen only: per-word is refused when it is under this percentage of the full run (the build's noise decides it).
    [double]$MinPerWordShare = 10,
    # screen and suggest: the OVERALL verdict judges cost(N) = build+load + N x per-word at this many words (for suggest, requests; at least 1000).
    [int]$AmortiseWords = 1000,
    # Rounds per side; 0 picks the backend default: 5 on pmc, whose runs vary, 2 on callgrind, whose pinned runs do not.
    [int]$Repeats = 0,
    [int]$Cpu = 4,
    [double]$MinPercent = 0.5,
    [string[]]$BatchArgs = @(),
    # One argument per line, appended to -BatchArgs (the extra arguments of the chosen -Command); use it where a shell rewrites a `--flag value` array (herdr-x run win).
    [string]$BatchArgsFile = '',
    [ValidateSet('auto', 'pmc', 'callgrind')][string]$Backend = 'auto',
    [string]$PmcTaskPath = '\PanGloss\',
    # Subtraction only: refuse a grammar whose load is more than this many times its parse.
    [double]$MaxLoadRatio = 4
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\_instruction-compare.ps1"


function Start-BatchRun([string]$Exe, [string]$Grammar, [string]$WordList, [string]$OutTsv, [string]$ErrFile, [string]$OutFile, [string]$Tool, [string[]]$ToolArgs, [string]$Query = '') {
    if ($Command -in 'suggest', 'stems') {
        $batch = @('serve', '--project', $Grammar) + $BatchArgs
        $file = $Exe
        $argList = $batch
        if ($Tool) { $file = $Tool; $argList = $ToolArgs + @($Exe) + $batch }
        return Start-Process -FilePath $file -ArgumentList (ConvertTo-ArgumentString $argList) -NoNewWindow -PassThru -RedirectStandardInput $WordList -RedirectStandardError $ErrFile -RedirectStandardOutput $OutTsv
    }
    if ($Command -eq 'screen') {
        $batch = @('screen', $Grammar, $WordList, '--out', $OutTsv, '--summary-out', "$OutTsv.summary.json", '--threads', '1')
        if ($Query) { $batch += @('--query', $Query) }
        $batch += $BatchArgs
    } else {
        $batch = @('batch', $Grammar, $WordList, '--out', $OutTsv, '--threads', '1') + $BatchArgs
    }
    $file = $Exe
    $argList = $batch
    if ($Tool) { $file = $Tool; $argList = $ToolArgs + @($Exe) + $batch }
    return Start-Process -FilePath $file -ArgumentList (ConvertTo-ArgumentString $argList) -NoNewWindow -PassThru -RedirectStandardError $ErrFile -RedirectStandardOutput $OutFile
}

function Complete-Run($Process, [string]$Describe) {
    $null = $Process.Handle
    $Process.WaitForExit()
    if ($Process.ExitCode -ne 0) { throw "run failed: $Describe exited with code $($Process.ExitCode)" }
}

function Format-Count([double]$Value) { '{0:N0}' -f $Value }

function Invoke-ServeCheck([string]$Exe, [string]$Grammar, [string[]]$Words, [string]$Dir, [string]$Tag) {
    # One serve process answering `check` for every word, outside any trace; true where the grammar accepts the word.
    $req = Join-Path $Dir "$Tag.req.jsonl"; $out = Join-Path $Dir "$Tag.resp.jsonl"; $err = Join-Path $Dir "$Tag.resp.err"
    [IO.File]::WriteAllLines($req, [string[]](New-ServeCheckLines -Words $Words))
    $p = Start-Process -FilePath $Exe -ArgumentList (ConvertTo-ArgumentString @('serve', '--project', $Grammar)) -NoNewWindow -PassThru -RedirectStandardInput $req -RedirectStandardError $err -RedirectStandardOutput $out
    Complete-Run $p "serve check run ($Tag)"
    $acc = Read-ServeAccepted $out
    if ($acc.Count -ne $Words.Count) { throw "serve answered $($acc.Count) check(s) for $($Words.Count) word(s) ($Tag)" }
    return , $acc
}

function Get-Describe([string]$Exe) {
    $out = & $Exe --describe 2>$null
    if ($LASTEXITCODE -ne 0) { return $null }
    return ($out -join "`n")
}

$code = 0
$jobs = @()
$work = $null
$lock = $null
try {
    foreach ($exe in $Before, $After) { if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "binary not found: $exe" } }
    if ($BatchArgsFile) {
        if (-not (Test-Path -LiteralPath $BatchArgsFile -PathType Leaf)) { throw "-BatchArgsFile not found: $BatchArgsFile" }
        $BatchArgs = @($BatchArgs) + @([IO.File]::ReadAllLines($BatchArgsFile) | Where-Object { $_ -ne '' })
    }
    $suggest = $Command -eq 'suggest'
    $stems = $Command -eq 'stems'
    # `pwsh -File` hands `-MaxEdits 1,2` over as one string; $editList is the validated, de-duplicated int list.
    $editList = if ($suggest) { ConvertTo-MaxEditsList $MaxEdits } else { @() }
    # $oneWordFamily: the one-word-run family (screen and suggest): subtraction path, three verdicts, build check.
    $oneWordFamily = $Command -in 'screen', 'suggest', 'stems'
    # `pwsh -File` hands `-Set tam,sme` over as one string.
    $Set = @($Set | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
    if (-not $oneWordFamily -and ($Queries.Count -gt 0 -or $Set.Count -gt 0 -or $Root)) { throw '-Queries, -Set and -Root are for -Command screen, suggest or stems' }
    if ($oneWordFamily -and $Set.Count -gt 0) {
        if ($Grammars.Count -gt 0 -or $Words.Count -gt 0 -or $Queries.Count -gt 0) { throw '-Set names its own grammars, words and queries; do not also pass -Grammars, -Words or -Queries' }
        if (-not $Root) { $Root = $env:PANGLOSS_SCREEN_COMPARE_ROOT }
        if (-not $Root) { throw '-Set needs -Root or PANGLOSS_SCREEN_COMPARE_ROOT: the private directory holding <name>\grammar.*, types.tsv and queries.json' }
        $resolved = Resolve-ScreenSet -Manifest ([IO.File]::ReadAllText((Join-Path $PSScriptRoot "instruction-compare/screen-grammars.json")) | ConvertFrom-Json) -Root $Root -Names $Set
        foreach ($note in $resolved.Notes) { Write-Host "instruction-compare: $note" }
        $Grammars = $resolved.Grammars; $Words = $resolved.Words; $Queries = if ($NoQuery -or $suggest -or $stems) { @() } else { $resolved.Queries }
    }
    if (-not $Grammars -or -not $Words) { throw '-Grammars and -Words are required (or -Set with -Command screen, suggest or stems)' }
    if ($oneWordFamily -and $Queries.Count -gt 0 -and $Queries.Count -ne $Grammars.Count) { throw "-Queries has $($Queries.Count) path(s) for $($Grammars.Count) grammar(s); give one per grammar ('' for none)" }
    foreach ($q in @($Queries | Where-Object { $_ })) { if (-not (Test-Path -LiteralPath $q -PathType Leaf)) { throw "queries file not found: $q" } }
    if ($WordRepeat -lt 1 -or ($WordRepeat -gt 1 -and -not $oneWordFamily)) { throw '-WordRepeat is a positive count and is for -Command screen' }
    if ($suggest -and $WordRepeat -gt 1) { throw '-WordRepeat is not valid for -Command suggest: a repeated request finds its candidates in the session''s verdict cache, so its cost is not a request''s cost; raise -TypoCount instead' }
    if ($oneWordFamily -and $Backend -eq 'callgrind') { throw "-Command $Command is measured on Windows PMC only (owner ruling 2026-12-10); there is no callgrind toggle for it" }
    if ($stems -and $WordRepeat -gt 1) { throw '-WordRepeat is not valid for -Command stems: a repeated request meets warm caches, so its cost is not a request''s cost; raise -RequestCount instead' }
    if ($stems -and $RequestCount -lt 2) { throw '-RequestCount is at least 2: per-request is the full run minus the first request alone' }
    if ($stems -and ($WordsPerRequest -lt 1 -or $WordsPerRequest -gt 500)) { throw '-WordsPerRequest is 1 to 500 (the protocol''s most words per request)' }
    if ($stems -and $StemsLimit -lt 0) { throw '-StemsLimit is 0 (every choice found) or the most choices per word' }
    if ($suggest -and $TypoCount -lt 2) { throw '-TypoCount is at least 2: per-request is the full run minus the first request alone' }
    if ($Repeats -ne 0 -and $Repeats -lt 2) { throw '-Repeats must be at least 2: the verdict needs a variance from each side' }
    if ($Words.Count -ne 1 -and $Words.Count -ne $Grammars.Count) { throw "-Words has $($Words.Count) path(s) for $($Grammars.Count) grammar(s); give one per grammar, or one for all" }
    foreach ($p in $Grammars + $Words) { if (-not (Test-Path -LiteralPath $p -PathType Leaf)) { throw "input not found: $p" } }
    if (-not $oneWordFamily) {
        foreach ($p in $Words) {
            $tabbed = Get-TabbedWordLine $p
            if ($tabbed) { throw "word list $p has a TAB at $tabbed; batch reads one word per line and skips such a line without parsing it. Use cut -f1 to keep the word column (screen lists are word<TAB>count, batch lists are plain)" }
        }
    }
    $Before = (Resolve-Path -LiteralPath $Before).Path; $After = (Resolve-Path -LiteralPath $After).Path
    $Grammars = @($Grammars | ForEach-Object { (Resolve-Path -LiteralPath $_).Path })
    $Words = @($Words | ForEach-Object { (Resolve-Path -LiteralPath $_).Path })
    $Queries = @($Queries | ForEach-Object { if ($_) { (Resolve-Path -LiteralPath $_).Path } else { '' } })

    if ($Backend -eq 'auto') { $Backend = if ($IsWindows) { 'pmc' } else { 'callgrind' } }
    if ($Repeats -eq 0) { $Repeats = if ($Backend -eq 'pmc') { 5 } else { 2 } }
    $python = $null
    $direct = $Backend -eq 'callgrind'
    if ($Backend -eq 'pmc') {
        if (-not $IsWindows) { throw 'the pmc backend needs Windows; use -Backend callgrind here' }
        if ($Cpu -lt 0 -or $Cpu -ge [Environment]::ProcessorCount) { throw "-Cpu $Cpu is not one of the $([Environment]::ProcessorCount) logical processors" }
        $lock = [System.Threading.Mutex]::new($false, 'Global\PanGlossInstructionCompare')
        $held = $false
        try { $held = $lock.WaitOne(0) } catch [System.Threading.AbandonedMutexException] { $held = $true }
        if (-not $held) { $lock = $null; throw 'another instruction-compare run holds the machine-wide lock; two runs would share one trace' }
        $found = @(Get-ScheduledTask -TaskPath $PmcTaskPath -ErrorAction SilentlyContinue | ForEach-Object TaskName)
        Assert-PmcTasksPresent -Found $found -TaskPath $PmcTaskPath
        $etwListing = @(& logman.exe query -ets 2>&1 | ForEach-Object { "$_" })
        if ($LASTEXITCODE -ne 0) { throw "could not list active trace sessions (logman query -ets exit ${LASTEXITCODE}: $($etwListing -join ' ')); without that a live WPR session cannot be ruled out" }
        Assert-NoActiveWprSession -Listing $etwListing -TempTraces @(Get-WprTempTraces)
        $python = (Get-Command python -ErrorAction SilentlyContinue).Source
        if (-not $python) { throw 'python is not on PATH; it reads the trace' }
        # Per-word flushes add file-system kernel work to the parsing thread, in bursts of 3M to 21M instructions on some runs (#260); both sides buffer or neither does.
        $noFlush = $false
        if ($oneWordFamily) {
            # screen and suggest have neither --no-flush nor --phase-marks (suggest also needs the screen built in): the subtraction path always applies.
            $need = if ($suggest) { @('serve', 'screen') } elseif ($stems) { @('serve') } else { @('screen') }
            foreach ($exe in $Before, $After) {
                if ($stems) {
                    Assert-StemsDescribe -DescribeJson (Get-Describe $exe) -Exe $exe
                }
                foreach ($c in $need) {
                    if (-not (Test-DescribesCommand (Get-Describe $exe) $c)) { throw "binary does not list a $c command in --describe: $exe (build with --features foma-tools: pg.ps1 -Mode build -Package pg-cli -ReleaseFeatures, see .claude/skills/land-an-optimization/sweep.md)" }
                }
            }
        } else {
            $noFlush = (Test-DescribesBatchFlag (Get-Describe $Before) '--no-flush') -and (Test-DescribesBatchFlag (Get-Describe $After) '--no-flush')
            if ($noFlush -and $BatchArgs -notcontains '--no-flush') { $BatchArgs = @($BatchArgs) + '--no-flush' }
            $direct = (Test-DescribesBatchFlag (Get-Describe $Before) '--phase-marks') -and (Test-DescribesBatchFlag (Get-Describe $After) '--phase-marks')
            if ($direct -and $BatchArgs -notcontains '--phase-marks') { $BatchArgs = @($BatchArgs) + '--phase-marks' }
        }
    } else {
        if (-not (Get-Command valgrind -ErrorAction SilentlyContinue)) { throw 'valgrind is not on PATH; the callgrind backend needs it' }
        if (-not (Get-Command rustc -ErrorAction SilentlyContinue)) { throw 'rustc is not on PATH; it builds the hash-key pinning shim' }
    }

    $work = Join-Path ([IO.Path]::GetTempPath()) "instruction-compare-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Force $work | Out-Null
    $emptyList = Join-Path $work 'empty.txt'
    [IO.File]::WriteAllText($emptyList, '')
    $emptyLists = @{}
    $labels = @($Grammars | ForEach-Object { [IO.Path]::GetFileName($_) })
    if ($suggest) {
        # Each grammar x edit distance is one unit: its own request file, its own verdicts. Acceptance is asked of the Before binary, outside the trace.
        if ($Words.Count -eq 1) { $Words = @($Words[0]) * $Grammars.Count }
        $unitGrammars = @(); $unitWords = @(); $labels = @()
        for ($g = 0; $g -lt $Grammars.Count; $g++) {
            $gname = "$([IO.Path]::GetFileName([IO.Path]::GetDirectoryName($Grammars[$g])))\$([IO.Path]::GetFileName($Grammars[$g]))"
            $rng = [PgTypoRng]::new($Seed)
            $originals = @(Get-SuggestSourceWords -Path $Words[$g] -Seed $Seed)
            $pool = @($originals | Select-Object -First 400)
            if ($pool.Count -eq 0) { throw "no word of $gname is 4 to 14 letters long" }
            $ok = Invoke-ServeCheck $Before $Grammars[$g] $pool $work "g$g-orig"
            $accepted = @(for ($i = 0; $i -lt $pool.Count; $i++) { if ($ok[$i]) { $pool[$i] } }) | Select-Object -First ([Math]::Max(120, $TypoCount * 2))
            if (@($accepted).Count -lt $TypoCount) { throw "${gname}: only $(@($accepted).Count) of $($pool.Count) source words are accepted by the Before binary; need $TypoCount to draw typos from" }
            $alphabet = [int[]]@($accepted | ForEach-Object { [PgTypo]::CodePoints($_) } | Sort-Object -Unique)
            $rng = [PgTypoRng]::new($Seed)
            $perTier = @{}
            foreach ($e in $editList) { $perTier[$e] = @($accepted | ForEach-Object { , @([PgTypo]::Candidates($rng, $_, $alphabet, $e, 20)) }) }
            $flat = @(foreach ($e in $editList) { foreach ($c in $perTier[$e]) { $c } })
            $ok2 = Invoke-ServeCheck $Before $Grammars[$g] $flat $work "g$g-typo"
            $at = 0
            foreach ($e in $editList) {
                $typos = @()
                foreach ($cands in $perTier[$e]) {
                    $pick = $null
                    foreach ($c in $cands) { if (-not $ok2[$at] -and $null -eq $pick) { $pick = $c }; $at++ }
                    if ($null -ne $pick) { $typos += $pick }
                }
                # A search that stops on its deadline measures the clock: drop those typos, judged once on the Before binary outside the trace.
                $probe = Join-Path $work "probe-g$g-e$e.jsonl"; $probeOut = Join-Path $work "probe-g$g-e$e.out"
                [IO.File]::WriteAllLines($probe, [string[]](New-SuggestRequestLines -Typos $typos -Edits $e))
                $pp = Start-Process -FilePath $Before -ArgumentList (ConvertTo-ArgumentString (@('serve', '--project', $Grammars[$g]) + $BatchArgs)) -NoNewWindow -PassThru -RedirectStandardInput $probe -RedirectStandardError "$probeOut.err" -RedirectStandardOutput $probeOut
                Complete-Run $pp "suggest probe run (g$g E$e)"
                $probeAnswers = @(Read-SuggestAnswers $probeOut)
                $typos = @(Select-FirstProbedTypos -Typos $typos -Answers $probeAnswers -Label "$gname edit $e" -Count $TypoCount)
                if (@($typos).Count -lt $TypoCount) { throw "$gname edit $($e): only $(@($typos).Count) typo(s) of $TypoCount could be drawn that the grammar rejects and the Before search finishes inside its deadline; rerun, or lower -TypoCount or pick a smaller grammar" }
                $reqFile = Join-Path $work "requests-g$g-e$e.jsonl"
                [IO.File]::WriteAllLines($reqFile, [string[]](New-SuggestRequestLines -Typos $typos -Edits $e))
                $unitGrammars += $Grammars[$g]; $unitWords += $reqFile; $labels += "$gname E$e"
            }
        }
        $Grammars = $unitGrammars; $Words = $unitWords
    }
    if ($stems) {
        # One unit per grammar: its own request file. Which requests are measured is judged once on the Before binary, outside the trace (the plan's refusal rule, R2-6).
        if ($Words.Count -eq 1) { $Words = @($Words[0]) * $Grammars.Count }
        $unitGrammars = @(); $unitWords = @(); $labels = @()
        for ($g = 0; $g -lt $Grammars.Count; $g++) {
            $gname = "$([IO.Path]::GetFileName([IO.Path]::GetDirectoryName($Grammars[$g])))\$([IO.Path]::GetFileName($Grammars[$g]))"
            $all = @(Read-StemsWordList -Path $Words[$g])
            if ($UnknownOnly) {
                $ok = Invoke-ServeCheck $Before $Grammars[$g] $all $work "g$g-known"
                $all = @(for ($i = 0; $i -lt $all.Count; $i++) { if (-not $ok[$i]) { $all[$i] } })
                Write-Host "instruction-compare: $gname $($all.Count) unknown word(s) kept (-UnknownOnly)"
            }
            # Draw three times the requests wanted, so that requests the Before search cuts can be set aside and still leave -RequestCount.
            $want = [Math]::Min($all.Count, 3 * $RequestCount * $WordsPerRequest)
            if ($want -lt $RequestCount * $WordsPerRequest) { throw "${gname}: only $($all.Count) usable word(s) (1 to 64 characters, no spaces); need $($RequestCount * $WordsPerRequest) for $RequestCount request(s) of $WordsPerRequest" }
            $pool = @($all | Select-Object -First $want)
            $lines = @(New-StemsRequestLines -Words $pool -WordsPerRequest $WordsPerRequest -Limit $StemsLimit)
            $probeSide = {
                param($Exe, $Tag)
                $f = Join-Path $work "probe-g$g-$Tag.jsonl"; $o = Join-Path $work "probe-g$g-$Tag.out"
                [IO.File]::WriteAllLines($f, [string[]]$lines)
                $pp = Start-Process -FilePath $Exe -ArgumentList (ConvertTo-ArgumentString (@('serve', '--project', $Grammars[$g]) + $BatchArgs)) -NoNewWindow -PassThru -RedirectStandardInput $f -RedirectStandardError "$o.err" -RedirectStandardOutput $o
                Complete-Run $pp "stems probe run (g$g $Tag)"
                return , @(Read-StemsAnswers $o)
            }
            $probeBefore = & $probeSide $Before 'before'
            $keep = @(Select-StemsRequestsWithoutStop -Answers $probeBefore -Requests $lines.Count -Label "$gname before")
            $dropped = @(0..($lines.Count - 1) | Where-Object { $keep -notcontains $_ })
            if ($dropped.Count -gt 0) {
                $kinds = @($dropped | ForEach-Object { Get-StemsStopKinds $probeBefore[$_] } | Sort-Object -Unique)
                $probeAfter = & $probeSide $After 'after'
                $gain = @($dropped | Where-Object { $probeAfter[$_].PSObject.Properties['results'] -and (Get-StemsStopKinds $probeAfter[$_]).Count -eq 0 }).Count
                Write-Host "instruction-compare: $gname set aside $($dropped.Count) of $($lines.Count) request(s) that the Before binary cut ($($kinds -join ', ')); $gain of them the After binary completes (a completeness gain, reported here only, never counted in a verdict)"
            }
            if ($keep.Count -lt $RequestCount) { throw "${gname}: only $($keep.Count) of $($lines.Count) request(s) finish with no stop on the Before binary; need $RequestCount. Rerun on a quiet machine, raise --work-cap or --word-mem-cap-mib through -BatchArgs, or lower -RequestCount or -WordsPerRequest" }
            $keep = @($keep | Select-Object -First $RequestCount)
            $reqFile = Join-Path $work "requests-g$g.jsonl"
            [IO.File]::WriteAllLines($reqFile, [string[]]@($keep | ForEach-Object { $lines[$_] }))
            $unitGrammars += $Grammars[$g]; $unitWords += $reqFile; $labels += "$gname stems, $WordsPerRequest word(s) per request, $(if ($StemsLimit -gt 0) { "limit $StemsLimit" } else { 'unlimited' })"
        }
        $Grammars = $unitGrammars; $Words = $unitWords
    }
    if ($oneWordFamily) {
        # screen refuses an empty file, so a round's startup run screens the list's first word alone.
        if ($Words.Count -eq 1) { $Words = @($Words[0]) * $Grammars.Count }
        for ($g = 0; $g -lt $Grammars.Count; $g++) {
            $wl = $Words[$g]
            $first = Find-FileLine -Path $wl -Predicate { param($l) $l.Trim() -ne '' }
            if (-not $first) { throw "word list has no word: $wl" }
            if ($WordRepeat -gt 1) {
                $lines = @([IO.File]::ReadLines($wl) | Where-Object { $_.Trim() -ne '' })
                $wl = Join-Path $work "words-g$g.tsv"
                [IO.File]::WriteAllLines($wl, [string[]]@(1..$WordRepeat | ForEach-Object { $lines }))
                $Words[$g] = $wl
            }
            $emptyLists[$g] = Join-Path $work "one-word-g$g.tsv"
            [IO.File]::WriteAllText($emptyLists[$g], $first[0] + "`n")
        }
    }
    $plan = New-MeasurementPlan -Repeats $Repeats -NoStartup:$direct
    $exeOf = @{ before = $Before; after = $After }

    for ($g = 0; $g -lt $Grammars.Count; $g++) {
        $list = if ($Words.Count -eq 1) { $Words[0] } else { $Words[$g] }
        foreach ($step in $plan) {
            $tag = Get-RunTag -Grammar $g -Round $step.Round -Side $step.Side -Kind $step.Kind
            $jobs += [PSCustomObject]@{
                Grammar = $g; Round = $step.Round; Side = $step.Side; Kind = $step.Kind; Tag = $tag
                Exe = $exeOf[$step.Side]; Words = $(if ($step.Kind -eq 'empty') { if ($oneWordFamily) { $emptyLists[$g] } else { $emptyList } } else { $list })
                Tsv = Join-Path $work "$tag.tsv"; Err = Join-Path $work "$tag.err"; Out = Join-Path $work "$tag.out"
                Pid = 0; Proc = $null; Instructions = 0.0; InputWords = $(if ($step.Kind -eq 'empty') { if ($oneWordFamily) { 1 } else { 0 } } elseif ($oneWordFamily) { @([IO.File]::ReadLines($list) | Where-Object { $_.Trim() -ne '' }).Count } else { @([IO.File]::ReadLines($list)).Count })
            }
        }
    }

    $shim = $null
    $runJobs = {
        param($Job, [scriptblock]$Launch)
        $describe = "$($Job.Side) $($Job.Kind)-list run of grammar #$($Job.Grammar + 1) (round $($Job.Round))"
        $proc = & $Launch $Job
        $Job.Pid = $proc.Id
        $Job.Proc = $proc
        Complete-Run $proc $describe
    }

    if ($Backend -eq 'pmc') {
        $etl = Join-Path $work 'trace.etl'
        $mask = [IntPtr]([int64]1 -shl $Cpu)
        $launch = {
            param($Job)
            $proc = Start-BatchRun $Job.Exe $Grammars[$Job.Grammar] $Job.Words $Job.Tsv $Job.Err $Job.Out '' @() $(if ($oneWordFamily -and $Queries.Count -gt 0) { $Queries[$Job.Grammar] } else { '' })
            try { $proc.ProcessorAffinity = $mask } catch { if (-not $proc.HasExited) { throw "could not pin pid $($proc.Id) to CPU ${Cpu}: $($_.Exception.Message)" } }
            if (-not $proc.HasExited -and $proc.ProcessorAffinity -ne $mask) { throw "pinning pid $($proc.Id) to CPU $Cpu did not take effect" }
            $proc
        }
        $t0 = Get-Date
        Invoke-WithEnvironment -Environment ([ordered]@{ MIMALLOC_PURGE_DELAY = '-1' }) -Body {
            Invoke-PmcCollection -Start { Invoke-PmcTask 'PanGloss PMC Start' 60 -TaskPath $PmcTaskPath } `
                -Stop { Invoke-PmcTask 'PanGloss PMC Stop' 900 -TaskPath $PmcTaskPath } `
                -Body { foreach ($job in $jobs) { & $runJobs $job $launch } }
        }
        Assert-DistinctPids -Pids @($jobs | ForEach-Object Pid)
        $traceFile = Get-Item 'C:\ProgramData\PanGlossPmc\current.etl'
        if ($traceFile.LastWriteTime -lt $t0) { throw "trace not refreshed: $($traceFile.FullName) is older than this run" }
        Copy-Item $traceFile.FullName $etl -Force
        $json = & $python -I "$PSScriptRoot\instruction_compare_etl.py" $etl @($jobs | ForEach-Object Pid)
        if ($LASTEXITCODE -ne 0) { throw "trace extraction failed with exit code $LASTEXITCODE" }
        $report = $json | ConvertFrom-Json
        Assert-TraceIntact -Report $report -Pids @($jobs | ForEach-Object Pid) -RequirePhase:$direct
        foreach ($job in $jobs) { $job.Instructions = [double]$(if ($direct) { $report.parse_instructions."$($job.Pid)" } else { $report.instructions."$($job.Pid)" }) }
        $backendNote = "PMC trace on CPU $Cpu, $($report.switches) context switches, 0 events lost, $($report.earlier_processes) earlier process(es) with a measured pid left out; $(if ($oneWordFamily) { "$Command has no --no-flush or --phase-marks: counts are whole-process, per-word is full run minus the one-word run" } else { if ($noFlush) { 'rows buffered (--no-flush)' } else { 'rows flushed per word: a binary lacks --no-flush, so file-system work can add outliers' } }); $(if ($direct) { 'parse phase counted between the --phase-marks threads' } elseif (-not $oneWordFamily) { 'a binary lacks --phase-marks, so the parse is the full run minus an empty-list run' }  else { 'subtraction path' }); hash keys are drawn afresh every run, so the spread averages over hash layouts; mimalloc's time-based purge is off (MIMALLOC_PURGE_DELAY=-1)"
    } else {
        $shim = Join-Path $work 'libfixedrandom.so'
        & rustc -O --crate-type cdylib -C panic=abort "$PSScriptRoot/instruction-compare/fixed_random.rs" -o $shim 2>&1 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'could not build the hash-key pinning shim' }
        Invoke-WithEnvironment -Environment (Get-CallgrindPinEnvironment -Shim $shim) -Body {
            foreach ($job in $jobs) {
                $cg = Join-Path $work "$($job.Tag).cg"
                $launch = { param($Job) Start-BatchRun $Job.Exe $Grammars[$Job.Grammar] $Job.Words $Job.Tsv $Job.Err $Job.Out 'valgrind' (@('--tool=callgrind') + (Get-CallgrindParseArguments) + @("--callgrind-out-file=$cg")) }
                & $runJobs $job $launch
                $job.Instructions = Get-CallgrindTotal -Lines (Get-Content -LiteralPath $cg)
                if ($job.Instructions -le 0) { throw "callgrind collected no instructions inside Morpher::parse_word_run for $($job.Tag); the binary is stripped of that symbol or never parsed" }
            }
        }
        foreach ($g in 0..($Grammars.Count - 1)) {
            foreach ($s in 'before', 'after') {
                $vals = [double[]]@($jobs | Where-Object { $_.Grammar -eq $g -and $_.Side -eq $s -and $_.Kind -eq 'full' } | ForEach-Object Instructions)
                if (-not (Test-RepeatsIdentical $vals -RelativeTolerance 5e-5)) { throw "callgrind repeats of the $s side of grammar #$($g + 1) differ by more than 0.005% although hash keys are pinned; the pinning did not act" }
            }
        }
        $backendNote = 'valgrind callgrind, collecting only inside Morpher::parse_word_run (callees included), std HashMap keys pinned by shim. repeats within 0.005%; counts only the parse function, whereas PMC counts all per-word batch work between the markers, and the cebuano.json HC_RSL pair disagrees between them (#294)'
    }

    Write-Host "instruction-compare: before=$([IO.Path]::GetFileName($Before)) after=$([IO.Path]::GetFileName($After)) repeats=$Repeats backend=$Backend"
    Write-Host "  $backendNote"
    Write-Host "  verdict: Welch's t, 95% interval, minimum effect $MinPercent%; the instrument check (-Before X -After X) is a separate run"
    if ($suggest) { Write-Host "  suggest: serve --project fed $TypoCount suggest request(s) per unit on stdin (maxEdits $($editList -join '/'), seed $Seed, timeoutMs 10000); each round also ran the first request alone per side (grammar load + screen build + one search); per-word = full run minus it" }
    elseif ($stems) { Write-Host "  stems: serve --project fed $RequestCount stems request(s) per unit on stdin ($WordsPerRequest word(s) each, $(if ($StemsLimit -gt 0) { "limit $StemsLimit" } else { 'no limit' }), timeoutMs 10000); only requests the Before binary answers with no stop are measured, a run with any stop on either side is refused; each round also ran the first request alone per side (grammar load + one request); per-request = full run minus it" }
    elseif ($oneWordFamily) { Write-Host "  screen: $(if (@($Queries | Where-Object { $_ }).Count -gt 0) { 'with --query' } else { 'plain' }), --threads 1; each round also ran a one-word list per side (grammar load + cascade build); per-word = full run minus it" }
    elseif ($direct) { Write-Host '  parse phase counted directly; the grammar load is not in the figures' }
    else { Write-Host "  startup subtracted: each round also ran an empty word list per side; it is removed from that round's full run; a load above $MaxLoadRatio times the parse is refused" }
    $verdicts = @()
    for ($g = 0; $g -lt $Grammars.Count; $g++) {
        $mine = @($jobs | Where-Object Grammar -eq $g)
        $side = @{}
        foreach ($s in 'before', 'after') {
            $full = @($mine | Where-Object { $_.Side -eq $s -and $_.Kind -eq 'full' } | Sort-Object Round)
            $empty = @($mine | Where-Object { $_.Side -eq $s -and $_.Kind -eq 'empty' } | Sort-Object Round)
            $side[$s] = if ($direct) {
                [PSCustomObject]@{ Full = $full; Startup = $null; StartupSpread = $null; Net = [double[]]@($full | ForEach-Object Instructions) }
            } else {
                [PSCustomObject]@{
                    Full = $full; Startup = ($empty | ForEach-Object Instructions | Measure-Object -Average).Average
                    StartupSpread = ($empty | ForEach-Object Instructions | Measure-Object -Maximum).Maximum - ($empty | ForEach-Object Instructions | Measure-Object -Minimum).Minimum
                    Net = Get-NetInstructions -Full ([double[]]@($full | ForEach-Object Instructions)) -Empty ([double[]]@($empty | ForEach-Object Instructions))
                }
            }
        }
        $sigOf = { param($p) if ($stems) { Read-StemsSignatures $p } elseif ($suggest) { Read-SuggestSignatures $p } elseif ($oneWordFamily) { Read-ScreenSignatures $p } else { Read-BatchSignatures $p } }
        $sigBefore = & $sigOf $side.before.Full[0].Tsv
        $sigAfter = & $sigOf $side.after.Full[0].Tsv
        $cmp = Compare-BatchSignatures -Before $sigBefore -After $sigAfter
        $repeatDiffs = 0
        foreach ($s in 'before', 'after') {
            $ref = if ($s -eq 'before') { $sigBefore } else { $sigAfter }
            foreach ($r in $side[$s].Full | Select-Object -Skip 1) { $repeatDiffs += (Compare-BatchSignatures -Before $ref -After (& $sigOf $r.Tsv)).Differ }
        }
        $differing = $cmp.Differ + $repeatDiffs
        $skipped = { param($sig) @($sig.Values | Where-Object { $_ -like "SKIPPED`t*" }).Count }
        $runCounts = @()
        if (-not $oneWordFamily) {
            foreach ($s in 'before', 'after') {
                foreach ($r in $side[$s].Full) { $runCounts += [PSCustomObject]@{ Label = "$s run (round $($r.Round))"; InputWords = $r.InputWords; Counts = Read-BatchCompleteLine $r.Err } }
            }
        }
        $problem = if (-not $oneWordFamily) { Get-BatchRunProblem -Runs $runCounts } else { $null }
        if (-not $problem) { $problem = Get-ComparabilityProblem -Words $cmp.Words -SkippedBefore (& $skipped $sigBefore) -SkippedAfter (& $skipped $sigAfter) -RowsBefore $sigBefore.Count -RowsAfter $sigAfter.Count -InputWords $side.before.Full[0].InputWords }
        if (-not $problem -and -not $direct -and -not $oneWordFamily) {
            foreach ($s in 'before', 'after') {
                $problem = Get-LoadRatioProblem -Startup $side[$s].Startup -Parse (($side[$s].Net | Measure-Object -Average).Average) -MaxRatio $MaxLoadRatio
                if ($problem) { $problem = "$s side: $problem"; break }
            }
        }
        $perWordProblem = $problem
        if ($oneWordFamily) {
            if ($stems) {
                $buildProblem = Get-StemsJobsProblem -Jobs $mine
            } elseif ($suggest) {
                $buildProblem = $null
                foreach ($j in ($mine | Sort-Object Side, Kind, Round)) {
                    $buildProblem = Get-SuggestRunProblem -Answers @(Read-SuggestAnswers $j.Tsv) -Label "$($j.Side) $($j.Kind) run (round $($j.Round))"
                    if ($buildProblem) { break }
                }
            } else {
                $sums = @($mine | Sort-Object Side, Kind, Round | ForEach-Object {
                    $m = Read-ScreenSummary "$($_.Tsv).summary.json"
                    $m | Add-Member -NotePropertyName Label -NotePropertyValue "$($_.Side) $($_.Kind) run (round $($_.Round))" -PassThru
                })
                $buildProblem = Get-ScreenBuildProblem -Summaries $sums
            }
            if ($buildProblem) { $problem = $buildProblem }
            $perWordProblem = $problem
            $shares = foreach ($s in 'before', 'after') {
                $fullMean = ($side[$s].Full | ForEach-Object Instructions | Measure-Object -Average).Average
                100 * (($side[$s].Net | Measure-Object -Average).Average / $fullMean)
            }
            $share = ($shares | Measure-Object -Minimum).Minimum
            if (-not $perWordProblem) { $perWordProblem = Get-PerWordShareProblem -SharePercent $share -MinPercent $MinPerWordShare -Repeated:($WordRepeat -gt 1) -Requests:($suggest -or $stems) -RaiseFlag $(if ($stems) { '-RequestCount' } else { '-TypoCount' }) }
        }
        $v = Get-InstructionVerdict -BeforeNet $side.before.Net -AfterNet $side.after.Net -DifferingWords $differing -MinPercent $MinPercent -Problem $perWordProblem
        if (-not $oneWordFamily) { $verdicts += $v.Verdict }
        Write-Host ''
        Write-Host "grammar #$($g + 1) ($($labels[$g])), $($cmp.Words) $(if ($suggest -or $stems) { 'requests' } else { 'words' }), status/signature differences: $($cmp.Differ) between sides, $repeatDiffs between repeats"
        if ($oneWordFamily) {
            $show = {
                param([string]$Label, [double[]]$B, [double[]]$A, $Verdict)
                Write-Host "  $Label"
                Write-Host "    instructions before         $(($B | ForEach-Object { Format-Count $_ }) -join ' | ')   mean $(Format-Count ($B | Measure-Object -Average).Average)"
                Write-Host "    instructions after          $(($A | ForEach-Object { Format-Count $_ }) -join ' | ')   mean $(Format-Count ($A | Measure-Object -Average).Average)"
                if ($Verdict.Refused) { Write-Host "    VERDICT REFUSED: $($Verdict.Reason)" }
                else {
                    Write-Host ("    change {0:+0.00;-0.00;0.00}%   95% CI [{1:+0.00;-0.00;0.00}%, {2:+0.00;-0.00;0.00}%]   df {3:0.0}   minimum effect {4:0.00}%" -f $Verdict.DeltaPercent, $Verdict.LowPercent, $Verdict.HighPercent, $Verdict.Df, $MinPercent)
                    Write-Host "    VERDICT $($Verdict.Verdict)"
                }
            }
            if ($differing -gt 0) { foreach ($line in $(if ($stems) { Get-StemsDiffNote -Before $sigBefore -After $sigAfter } elseif ($suggest) { Get-SuggestDiffNote -Before $sigBefore -After $sigAfter } else { Get-ScreenDiffNote -Before $sigBefore -After $sigAfter })) { Write-Host "  differs: $line" } }
            Write-Host ("  one-word run is {0:0.0}% of the full run; per-word share {1:0.0}% (refused below {2:0.#}%; {3} raises it)" -f (100 - $share), $share, $MinPerWordShare, $(if ($stems) { '-RequestCount' } elseif ($suggest) { '-TypoCount' } else { '-WordRepeat' }))
            foreach ($s in 'before', 'after') {
                if ($stems) {
                    $tot = Get-StemsTotals -Answers @(Read-StemsAnswers $side[$s].Full[0].Tsv)
                    Write-Host "  $s stems: no stop on any request; $($tot.Words) word(s) answered: choices $($tot.Choices), none $($tot.None), accepted $($tot.Accepted); $($tot.ChoiceCount) choice(s) in all (per full run)"
                    continue
                }
                if ($suggest) {
                    $tot = Get-SuggestTotals -Answers @(Read-SuggestAnswers $side[$s].Full[0].Tsv)
                    Write-Host "  $s suggest: screen used on every request, candidatesTried $(Format-Count $tot.Tried) verified $(Format-Count $tot.Verified) screenedOut $(Format-Count $tot.ScreenedOut) (per full run)"
                    continue
                }
                $sum = Read-ScreenSummary "$($side[$s].Full[0].Tsv).summary.json"
                Write-Host "  $s screen: cascade build $($sum.Build), yes $($sum.Yes) no $($sum.No) undecided $($sum.Undecided)$(if ($Queries.Count -gt 0 -and $Queries[$g]) { ', queries ' + $sum.Queries } else { '' })"
            }
            $startB = [double[]]@($mine | Where-Object { $_.Side -eq 'before' -and $_.Kind -eq 'empty' } | Sort-Object Round | ForEach-Object Instructions)
            $startA = [double[]]@($mine | Where-Object { $_.Side -eq 'after' -and $_.Kind -eq 'empty' } | Sort-Object Round | ForEach-Object Instructions)
            $totB = [double[]]@($side.before.Full | ForEach-Object Instructions)
            $totA = [double[]]@($side.after.Full | ForEach-Object Instructions)
            $vStart = Get-InstructionVerdict -BeforeNet $startB -AfterNet $startA -DifferingWords $differing -MinPercent $MinPercent -Problem $problem
            $vTotal = Get-InstructionVerdict -BeforeNet $totB -AfterNet $totA -DifferingWords $differing -MinPercent $MinPercent -Problem $problem
            & $show $(if ($stems) { 'build+load (grammar load + one request)' } elseif ($suggest) { 'build+load (grammar load + screen build + one request)' } else { 'build+load (grammar load + cascade build + one word)' }) $startB $startA $vStart
            & $show 'per-word (full run minus the same round''s one-word run)' $side.before.Net $side.after.Net $v
            & $show 'total (full run)' $totB $totA $vTotal
            # suggest: the full run minus the first request alone covers the list's other requests, so per-request divides by one fewer; N counts requests.
            $unit = if ($suggest -or $stems) { 'requests' } else { 'words' }
            $listN = $side.before.Full[0].InputWords - $(if ($suggest -or $stems) { 1 } else { 0 })
            $vAmort = Get-AmortisedVerdict -StartBefore $startB -StartAfter $startA -NetBefore $side.before.Net -NetAfter $side.after.Net -ListWords $listN -Words $AmortiseWords -DifferingWords $differing -MinPercent $MinPercent -Problem $perWordProblem
            & $show "amortised over $AmortiseWords $unit (build+load + $AmortiseWords x per-$($unit.TrimEnd('s')), per round)" $vAmort.Before $vAmort.After $vAmort
            $breakEven = Get-BreakEvenWords -StartBefore $startB -StartAfter $startA -NetBefore $side.before.Net -NetAfter $side.after.Net -ListWords $listN
            if ($null -ne $breakEven) { Write-Host ("  break-even: build+load and per-word move in opposite directions; the changes cancel at {0:N0} {1}" -f $breakEven, $unit) }
            $screenVerdict = Get-ScreenOverallVerdict -Verdicts @($vStart.Verdict, $v.Verdict, $vTotal.Verdict) -Amortised $vAmort.Verdict
            Write-Host "  OVERALL $screenVerdict (the amortised verdict at $AmortiseWords $unit; REFUSED in any component wins; the three components above are information)"
            $verdicts += $screenVerdict
        } else {
            if (-not $direct) { Write-Host "  startup mean (max-min)      before $(Format-Count $side.before.Startup) ($(Format-Count $side.before.StartupSpread))  after $(Format-Count $side.after.Startup) ($(Format-Count $side.after.StartupSpread))" }
            $counted = { param($s) $c = @($runCounts | Where-Object { $_.Label -like "$s run*" })[0].Counts; if ($c) { "parsed $($c.Parsed), skipped $($c.Skipped)" } else { 'parsed/skipped unknown' } }
            Write-Host "  instructions before         $(($side.before.Net | ForEach-Object { Format-Count $_ }) -join ' | ')   mean $(Format-Count ($side.before.Net | Measure-Object -Average).Average)   ($(& $counted 'before'))"
            Write-Host "  instructions after          $(($side.after.Net | ForEach-Object { Format-Count $_ }) -join ' | ')   mean $(Format-Count ($side.after.Net | Measure-Object -Average).Average)   ($(& $counted 'after'))"
            if ($v.Refused) {
                Write-Host "  VERDICT REFUSED: $($v.Reason)"
            } else {
                Write-Host ("  change {0:+0.00;-0.00;0.00}%   95% CI [{1:+0.00;-0.00;0.00}%, {2:+0.00;-0.00;0.00}%]   df {3:0.0}   minimum effect {4:0.00}%" -f $v.DeltaPercent, $v.LowPercent, $v.HighPercent, $v.Df, $MinPercent)
                Write-Host "  VERDICT $($v.Verdict)"
            }
        }
    }
    $code = Get-VerdictExitCode -Verdicts $verdicts
} catch {
    Write-Host "instruction-compare REFUSED: $($_.Exception.Message)" -ForegroundColor Red
    $code = 2
} finally {
    foreach ($job in $jobs) {
        if ($job.Proc) {
            try { if (-not $job.Proc.HasExited) { $job.Proc.Kill($true); $job.Proc.WaitForExit(10000) | Out-Null } } catch { Write-Host "could not stop pid $($job.Pid): $($_.Exception.Message)" -ForegroundColor Red }
            $job.Proc.Dispose()
        }
    }
    if ($work -and (Test-Path -LiteralPath $work)) {
        try { Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction Stop } catch { }
        if (Test-Path -LiteralPath $work) {
            Write-Host "instruction-compare could not delete its temp directory $work; it can hold word text, so delete it by hand" -ForegroundColor Red
            if ($code -eq 0 -or $code -eq 10 -or $code -eq 11) { $code = 2 }
        }
    }
    if ($lock) { $lock.ReleaseMutex(); $lock.Dispose() }
}
exit $code
