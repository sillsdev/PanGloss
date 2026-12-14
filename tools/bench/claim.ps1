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
