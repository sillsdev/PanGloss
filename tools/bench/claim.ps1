# The only place a speed-up figure is decided. Dot-sourced by compare-hermitcrab.ps1 and by claim.tests.ps1.
# A figure comes only from a pair of rows that ran the same word set, both exited 0 with the runner's final flag set,
# where PanGloss finished every word it attempted and did not hit a cap. Anything else is "no claim" plus the reason.

function Get-SpeedClaim {
    # $Cmp: the comparator row. $All: PanGloss on all words. $Matched: PanGloss on the words the comparator attempted.
    # The figure is the ratio of parse_ms (wall time minus grammar/project load).
    # Rows are hashtables or objects with: parse_ms exit_code final words_total words_attempted words_finished
    # words_errored stopped_at_limit hit_memory_cap. Returns Claim (bool), Kind ('exact' or 'at-least'), Factor, Reason.
    param($Cmp, $All, $Matched)
    function No([string]$why) { [pscustomobject]@{ Claim = $false; Kind = ''; Factor = $null; Reason = $why } }
    function Get($row, [string]$name) { if ($row -is [System.Collections.IDictionary]) { $row[$name] } else { $row.$name } }
    function Num($v) { if ($null -eq $v -or "$v" -eq '') { $null } else { [double]$v } }
    function IsTrue($v) { $v -is [bool] -and $v }

    if ($null -eq $Cmp -or ("$(Get $Cmp 'parse_ms')" -eq '' -and "$(Get $Cmp 'exit_code')" -eq '')) { return No 'the comparator has no time' }
    if (IsTrue (Get $Cmp 'hit_memory_cap')) { return No 'the comparator hit the memory cap' }
    if ((Num (Get $Cmp 'exit_code')) -ne 0) { return No "the comparator exited $(Get $Cmp 'exit_code'), not 0" }
    if (-not (IsTrue (Get $Cmp 'final'))) { return No 'the comparator did not write a final result' }
    if ((Num (Get $Cmp 'words_errored')) -gt 0) { return No "the comparator errored on $(Get $Cmp 'words_errored') words" }

    if ("$(Get $Cmp 'parse_ms')" -eq '') {
        # Only XampleProjector can be an older build that prints no load time.
        if ((Get $Cmp 'engine') -eq 'XAmple') { return No 'rebuild XampleProjector: no load time' }
        return No 'the comparator has no parse time'
    }

    $stopped = IsTrue (Get $Cmp 'stopped_at_limit')
    if ($stopped) {
        $kind = 'at-least'; $pg = $Matched
        if ((Num (Get $Cmp 'words_attempted')) -lt 1) { return No 'the comparator attempted no words' }
        if ($null -eq $pg) { return No 'the comparator stopped at the limit and there is no matched PanGloss row' }
        $expected = Num (Get $Cmp 'words_attempted')
        $what = 'the words the comparator attempted'
    } else {
        $kind = 'exact'; $pg = $All
        if ($null -eq $pg) { return No 'there is no PanGloss row' }
        if ((Num (Get $Cmp 'words_finished')) -ne (Num (Get $Cmp 'words_total'))) { return No "the comparator finished $(Get $Cmp 'words_finished') of $(Get $Cmp 'words_total') words" }
        $expected = Num (Get $Cmp 'words_total')
        $what = 'all words'
    }
    if ("$(Get $pg 'parse_ms')" -eq '') { return No 'the PanGloss row has no parse time' }
    if (IsTrue (Get $pg 'hit_memory_cap')) { return No 'PanGloss hit the memory cap' }
    if ((Num (Get $pg 'exit_code')) -ne 0) { return No "PanGloss exited $(Get $pg 'exit_code'), not 0 (killed or crashed)" }
    if (-not (IsTrue (Get $pg 'final'))) { return No 'PanGloss did not end cleanly' }
    if (IsTrue (Get $pg 'stopped_at_limit')) { return No 'PanGloss stopped at the limit' }
    if ((Num (Get $pg 'words_total')) -ne $expected) { return No "the PanGloss row did not run the same word set ($(Get $pg 'words_total') words, not $expected = $what)" }
    if ((Num (Get $pg 'words_finished')) -ne (Num (Get $pg 'words_attempted')) -or (Num (Get $pg 'words_finished')) -ne $expected) {
        return No "PanGloss finished $(Get $pg 'words_finished') of $(Get $pg 'words_attempted') attempted words (of $expected)"
    }
    # Below this, process start and teardown dominate parse_ms and the ratio says nothing about parsing.
    if ((Num (Get $pg 'parse_ms')) -lt 100) { return No 'PanGloss parse under 100 ms: use more words' }
    if ((Num (Get $Cmp 'parse_ms')) -lt 100) { return No 'comparator parse under 100 ms: use more words' }
    $x = [double](Get $Cmp 'parse_ms') / [double](Get $pg 'parse_ms')
    if ($kind -eq 'at-least') { $x = [math]::Floor(10 * $x) / 10 }
    [pscustomobject]@{ Claim = $true; Kind = $kind; Factor = $x; Reason = '' }
}

function Get-HeadlineRow {
    # The one place the published table's "faster by at least" figure is decided. Total wall time, grammar loading included.
    # $Rows: every row of one grammar from one results.csv (comparator, all-words, matched). Rows need the compare-hermitcrab fields.
    # PanGloss counts only the words the comparator attempted and must finish at least as many as it did.
    # Returns Claim, Factor (floored to 2 significant figures), Reason, the two rows, Matched, and the flags
    # Errored, Contested, ZeroWords (the comparator finished 0 words: a time ratio only), Stop ('time limit', 'out of memory' or '').
    param($Rows)
    function No([string]$why) { [pscustomobject]@{ Claim = $false; Factor = $null; Reason = $why; Cmp = $null; Pg = $null; Errored = $false; Contested = $false; ZeroWords = $false; Stop = '' } }
    function Get($row, [string]$name) { if ($row -is [System.Collections.IDictionary]) { $row[$name] } else { $row.$name } }
    function Num($v) { if ($null -eq $v -or "$v" -eq '') { $null } else { [double]$v } }
    function IsTrue($v) { $v -is [bool] -and $v -or "$v" -eq 'True' }

    $cmp = @($Rows | Where-Object { (Get $_ 'row') -eq 'comparator' }) | Select-Object -First 1
    if ($null -eq $cmp) { return No 'there is no comparator row' }
    if ("$(Get $cmp 'wall_ms')" -eq '' -or "$(Get $cmp 'words_attempted')" -eq '') { return No 'the comparator row has no result (the grammar failed to load or the run errored)' }
    $capped = IsTrue (Get $cmp 'hit_memory_cap'); $stopped = IsTrue (Get $cmp 'stopped_at_limit')
    $stop = if ($stopped) { 'time limit' } elseif ($capped) { 'out of memory' } else { '' }
    if ($stop -eq '') {
        if ((Num (Get $cmp 'exit_code')) -ne 0) { return No "the comparator exited $(Get $cmp 'exit_code'), not 0" }
        if (-not (IsTrue (Get $cmp 'final'))) { return No 'the comparator did not write a final result' }
    }
    $attempted = Num (Get $cmp 'words_attempted')
    if ($attempted -lt 1) { return No 'the comparator attempted no words' }
    $pg = @($Rows | Where-Object { (Get $_ 'engine') -eq 'PanGloss' -and (Get $_ 'row') -in 'all-words', 'matched' -and (Num (Get $_ 'words_attempted')) -eq $attempted }) |
        Sort-Object { if ((Get $_ 'row') -eq 'matched') { 0 } else { 1 } } | Select-Object -First 1
    if ($null -eq $pg) { return No "there is no PanGloss row on exactly the $attempted words the comparator attempted" }
    if ("$(Get $pg 'wall_ms')" -eq '') { return No 'the PanGloss row has no time' }
    if (IsTrue (Get $pg 'hit_memory_cap')) { return No 'PanGloss hit the memory cap' }
    if ((Num (Get $pg 'exit_code')) -ne 0 -or -not (IsTrue (Get $pg 'final'))) { return No "PanGloss exited $(Get $pg 'exit_code') or did not end cleanly" }
    if (IsTrue (Get $pg 'stopped_at_limit')) { return No 'PanGloss stopped at the limit' }
    if ((Num (Get $pg 'words_finished')) -lt (Num (Get $cmp 'words_finished'))) { return No "PanGloss finished $(Get $pg 'words_finished') words, fewer than the comparator's $(Get $cmp 'words_finished')" }
    if ((Num (Get $pg 'wall_ms')) -lt 100) { return No 'PanGloss wall time under 100 ms: use more words' }
    $r = (Num (Get $cmp 'wall_ms')) / (Num (Get $pg 'wall_ms'))
    if ($r -lt 1) { return No 'PanGloss was not faster' }
    # Floor to two significant figures above 100x, to whole numbers below.
    $f = [math]::Floor($r)
    if ($r -ge 100) { $scale = [math]::Pow(10, [math]::Floor([math]::Log10($r)) - 1); $f = [math]::Floor($r / $scale) * $scale }
    [pscustomobject]@{
        Claim = $true; Factor = $f; Reason = ''; Cmp = $cmp; Pg = $pg; Stop = $stop
        Errored = ((Num (Get $cmp 'words_errored')) -gt 0)
        Contested = ((IsTrue (Get $cmp 'contested')) -or (IsTrue (Get $pg 'contested')))
        ZeroWords = ((Num (Get $cmp 'words_finished')) -eq 0)
    }
}

function Format-Seconds([double]$ms) {
    # Two significant figures under 100 s (10.1 s keeps three), whole seconds from 100 s.
    $s = $ms / 1000.0
    if ($s -ge 100) { return ('{0:N0} s' -f $s) }
    if ($s -ge 10) { if ($s -lt 10.5) { return ('{0:N1} s' -f $s) }; return ('{0:N0} s' -f $s) }
    if ($s -ge 1) { return ('{0:N1} s' -f $s) }
    return ('{0:N2} s' -f $s)
}
