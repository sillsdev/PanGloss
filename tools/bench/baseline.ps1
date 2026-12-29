# The stored Machine (HermitCrab) baseline: per-word parse counts and times of one benchmark run, kept in the repo so a
# PanGloss-only run can join against it. Dot-sourced by compare-hermitcrab.ps1, export-baseline.ps1 and baseline.tests.ps1.
#
# Layout of a baseline folder (tools/bench/baseline):
#   baseline.json            one entry per Machine version and grammar: hashes, counts and the comparator's result row
#   <version>/<grammar>.tsv  header "index parses ms status" (legacy 3-column files accepted as ok), one row per attempted word
# No word text is stored: the word list is identified by its sha256 and a row's index is its position in that list.

$script:BaselineRowFields = 'grammar', 'engine', 'version', 'row', 'comparator', 'cpus', 'words_total', 'words_attempted', 'words_finished', 'words_errored',
    'wall_ms', 'load_ms', 'parse_ms', 'exit_code', 'final', 'stopped_at_limit', 'avg_mb', 'peak_mb', 'hit_memory_cap', 'gc_ms', 'parses',
    'load_before', 'load_after', 'contested', 'cpu_ms', 'words_gave_up', 'runs', 'parse_spread', 'refused', 'note'

function Get-WordsHash {
    # sha256 of the word list as compare-hermitcrab.ps1 writes it: one trimmed word per line, LF, a final LF.
    param([Parameter(Mandatory)][AllowEmptyCollection()][string[]]$Words)
    $bytes = [Text.UTF8Encoding]::new($false).GetBytes((($Words -join "`n") + "`n"))
    ([BitConverter]::ToString([Security.Cryptography.SHA256]::HashData($bytes)) -replace '-', '').ToLowerInvariant()
}

function Get-FileSha256([string]$Path) { (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }

function Read-Baseline {
    param([Parameter(Mandatory)][string]$Dir)
    $p = Join-Path $Dir 'baseline.json'
    if (-not (Test-Path -LiteralPath $p)) { throw "No Machine baseline at $p. Export one with tools/bench/export-baseline.ps1." }
    Get-Content -Raw -LiteralPath $p | ConvertFrom-Json
}

function Find-BaselineEntry {
    # Returns the entry for this Machine version and grammar, or throws saying what the baseline does hold.
    param([Parameter(Mandatory)]$Baseline, [Parameter(Mandatory)][string]$MachineVersion, [Parameter(Mandatory)][string]$Grammar)
    $e = @($Baseline.entries | Where-Object { $_.machineVersion -eq $MachineVersion -and $_.grammar -eq $Grammar }) | Select-Object -First 1
    if ($null -eq $e) {
        $have = @($Baseline.entries | Where-Object { $_.grammar -eq $Grammar } | ForEach-Object { $_.machineVersion })
        $versions = @($Baseline.entries | ForEach-Object { $_.machineVersion } | Sort-Object -Unique) -join ', '
        if ($have.Count) { throw "Machine baseline mismatch for '$Grammar': the baseline holds Machine $($have -join ', '), not $MachineVersion. Use -MachineVersion with one of those, or run without -PanGlossOnly." }
        throw "Machine baseline mismatch for '$Grammar': the baseline has no such grammar (it holds Machine $versions). Run without -PanGlossOnly, or export a baseline that includes it."
    }
    $e
}

function Test-BaselineEntry {
    # Refuses (throws) unless the grammar file and the word list are the ones the baseline was measured on.
    # $GrammarSha256: sha256 of the project file as listed. $Words: the full word list. -MaxWords is not allowed with a baseline.
    param([Parameter(Mandatory)]$Entry, [Parameter(Mandatory)][string]$GrammarSha256, [Parameter(Mandatory)][AllowEmptyCollection()][string[]]$Words)
    $name = "Machine baseline mismatch for '$($Entry.grammar)' (Machine $($Entry.machineVersion))"
    if ($Entry.grammarSha256 -ne $GrammarSha256) {
        throw "$name`: the grammar differs. Baseline sha256 $($Entry.grammarSha256), this grammar $GrammarSha256. Re-measure Machine on this grammar, or run without -PanGlossOnly."
    }
    $h = Get-WordsHash $Words
    if ($Entry.wordsSha256 -ne $h -or [int]$Entry.wordsTotal -ne $Words.Count) {
        throw "$name`: the word list differs. Baseline $($Entry.wordsTotal) words, sha256 $($Entry.wordsSha256); this list $($Words.Count) words, sha256 $h. Re-measure Machine on this list, or run without -PanGlossOnly."
    }
}

function ConvertFrom-MachineWordStatus([string[]]$Fields, [string]$Context) {
    if ($Fields.Count -eq 3) { return 'ok' }
    if ($Fields.Count -ne 4 -or $Fields[3] -notin 'ok', 'errored', 'unfinished') {
        throw "$Context has invalid status or column count (expected 3 legacy columns or 4 columns with status ok, errored, or unfinished)."
    }
    $Fields[3]
}

function Read-BaselineWords {
    # The stored per-word rows: index, parses ($null when not ok), ms, status (legacy 3-column rows default to ok).
    param([Parameter(Mandatory)][string]$Dir, [Parameter(Mandatory)]$Entry)
    if (-not $Entry.file) { return @() }
    $p = Join-Path $Dir $Entry.file
    if (-not (Test-Path -LiteralPath $p)) { throw "Machine baseline file missing: $p" }
    $lines = @([IO.File]::ReadAllLines($p) | Select-Object -Skip 1 | Where-Object { $_ })
    $rows = foreach ($l in $lines) {
        $f = $l.Split("`t")
        $status = ConvertFrom-MachineWordStatus $f "Machine baseline file $p (index $($f[0]))"
        $parses = if ($status -ne 'ok') { $null } else { [int]$f[1] }
        [pscustomobject]@{ Index = [int]$f[0]; Parses = $parses; Ms = [int]$f[2]; Status = $status }
    }
    $rows = @($rows)
    if ($rows.Count -ne [int]$Entry.wordsAttempted) { throw "Machine baseline file $p has $($rows.Count) rows, the entry says $($Entry.wordsAttempted) words were attempted." }
    $rows
}

function Join-BaselineWords {
    # Joins Machine's stored per-word counts with a PanGloss batch TSV (index, word, ms, status, readings) by index; only ok rows on both sides are compared.
    param([Parameter(Mandatory)]$Machine, [Parameter(Mandatory)][string]$PanGlossTsv)
    $pg = @{}
    foreach ($line in [IO.File]::ReadLines($PanGlossTsv)) {
        $f = $line.Split("`t")
        if ($f.Count -lt 5) { continue }
        $parses = if ($f[3] -ne 'ok') { $null } elseif ($f[4] -eq '-') { 0 } else { $f[4].Split(';').Count }
        $pg[[int]$f[0]] = [pscustomobject]@{ Status = $f[3]; Parses = $parses; Ms = [int]$f[2] }
    }
    $joined = foreach ($m in $Machine) {
        $p = $pg[$m.Index]
        $mStatus = if ($m.PSObject.Properties['Status'] -and $m.Status) { "$($m.Status)" } elseif ($null -ne $m.Parses) { 'ok' } else { 'unfinished' }
        $mParses = if ($mStatus -eq 'ok') { $m.Parses } else { $null }
        [pscustomobject]@{
            Index = $m.Index; MachineStatus = $mStatus; MachineParses = $mParses; MachineMs = $m.Ms
            PanGlossStatus = if ($p) { $p.Status } else { 'missing' }; PanGlossParses = if ($p) { $p.Parses } else { $null }; PanGlossMs = if ($p) { $p.Ms } else { $null }
        }
    }
    $joined = @($joined)
    $both = @($joined | Where-Object { $null -ne $_.MachineParses -and $null -ne $_.PanGlossParses })
    [pscustomobject]@{
        Rows = $joined; Words = $joined.Count; Compared = $both.Count
        Same = @($both | Where-Object { $_.MachineParses -eq $_.PanGlossParses }).Count
        MachineMore = @($both | Where-Object { $_.MachineParses -gt $_.PanGlossParses }).Count
        PanGlossMore = @($both | Where-Object { $_.MachineParses -lt $_.PanGlossParses }).Count
        MachineUnfinished = @($joined | Where-Object { $_.MachineStatus -eq 'unfinished' }).Count
        MachineErrored = @($joined | Where-Object { $_.MachineStatus -eq 'errored' }).Count
    }
}

function Get-FreshRefusal {
    # Why a freshly measured Machine row cannot stand for the stored one, or '' when it can ($HcWords: word, parses, ms[, status]).
    param([Parameter(Mandatory)]$Entry, [Parameter(Mandatory)][string]$Dir, [Parameter(Mandatory)]$Row, [Parameter(Mandatory)][string]$HcWords)
    $total = [int]$Entry.wordsTotal
    if ("$($Row.stopped_at_limit)" -eq 'True' -or "$($Row.hit_memory_cap)" -eq 'True' -or "$($Row.final)" -ne 'True') { return 'the fresh HermitCrab run did not finish' }
    if ([int]$Row.words_attempted -ne $total) { return "the fresh HermitCrab run tried $($Row.words_attempted) of $total words" }
    $stored = @(Read-BaselineWords $Dir $Entry)
    if ($stored.Count -ne $total) { return 'the stored run has no per-word result for the whole list' }
    if ([int]$Row.words_finished -ne [int]$Entry.row.words_finished) { return "the fresh HermitCrab run finished $($Row.words_finished) words, the stored one $($Entry.row.words_finished)" }
    $lines = @(if (Test-Path -LiteralPath $HcWords) { [IO.File]::ReadAllLines($HcWords) | Where-Object { $_ } })
    if ($lines.Count -ne $total) { return 'the fresh HermitCrab run wrote no per-word result for the whole list' }
    $other = @($stored | Where-Object {
        $f = $lines[$_.Index].Split("`t")
        $st = ConvertFrom-MachineWordStatus $f "Fresh HermitCrab file $HcWords (line $($_.Index + 1))"
        $p = if ($st -eq 'ok') { [int]$f[1] } else { $null }
        ($st -ne $_.Status) -or ($p -ne $_.Parses)
    }).Count
    if ($other) { return "the fresh HermitCrab run has other parse counts than the stored one on $other words" }
    ''
}

function ConvertTo-BaselineRow {
    # The stored comparator row in the shape compare-hermitcrab.ps1 writes, with a note saying it is not a fresh measurement.
    param([Parameter(Mandatory)]$Entry)
    $row = [ordered]@{}
    foreach ($f in $script:BaselineRowFields) { $row[$f] = if ($Entry.row.PSObject.Properties[$f]) { $Entry.row.$f } else { '' } }
    # The stored row came from a CSV, where booleans are text; the claim rule wants real booleans.
    foreach ($f in 'final', 'stopped_at_limit', 'hit_memory_cap', 'contested') { if ("$($row[$f])" -in 'True', 'False') { $row[$f] = "$($row[$f])" -eq 'True' } }
    $note = "stored Machine baseline ($($Entry.harness), measured $($Entry.date)), not re-measured"
    $row.note = if ($row.note) { "$($row.note); $note" } else { $note }
    $row
}
