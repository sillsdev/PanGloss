# The only place a speed-up figure is decided. Dot-sourced by compare-hermitcrab.ps1, headline.ps1 and claim.tests.ps1.
# One measure throughout: elapsed time spent parsing, grammar loading left out, with the same number of cores for both.

# A PanGloss figure is the median of this many runs; one run when the first takes longer than SingleRunMs.
$script:MeasureRuns = 5
$script:SingleRunMs = 60000
# The slowest and fastest of the runs may differ by at most this fraction of the median.
$script:MaxSpread = 0.30

function Get-RowValue($row, [string]$name) {
    if ($row -is [System.Collections.IDictionary]) { $row[$name] } elseif ($row.PSObject.Properties[$name]) { $row.$name }
}
function ConvertTo-Number($v) { if ($null -eq $v -or "$v" -eq '') { $null } else { [double]$v } }
# Rows hold booleans in the run and the text 'True' once read back from results.csv.
function Test-RowFlag($row, [string]$name) { "$(Get-RowValue $row $name)" -eq 'True' }

function Get-FlooredTwoFigures([double]$x) {
    $scale = [math]::Pow(10, [math]::Floor([math]::Log10($x)) - 1)
    # The inner rounding undoes binary noise such as 73 / 1 -> 72.99999999999999.
    [math]::Round([math]::Floor([math]::Round($x / $scale, 6)) * $scale, 6)
}

function Get-SpeedFigure {
    # "Faster at parsing". $Cmp: the comparator row. $Row: the parse-only row (one pass over exactly the words HermitCrab
    # tried; parse_ms is the median elapsed parse time of `runs` runs, parse_spread their range over that median).
    # Returns Claim, Factor, AtLeast (HermitCrab stopped with words left), Reason.
    param($Cmp, $Row)
    function No([string]$why) { [pscustomobject]@{ Claim = $false; Factor = $null; AtLeast = $false; Reason = $why } }
    function Num($row, [string]$name) { ConvertTo-Number (Get-RowValue $row $name) }

    if ($null -eq $Cmp) { return No 'there is no comparator row' }
    if ($null -eq $Row) { return No 'there is no parse-only row' }
    $stopped = (Test-RowFlag $Cmp 'stopped_at_limit') -or (Test-RowFlag $Cmp 'hit_memory_cap')
    if (-not $stopped -and ((Num $Cmp 'exit_code') -ne 0 -or -not (Test-RowFlag $Cmp 'final'))) { return No 'the comparator did not end cleanly' }
    $refused = Get-RowValue $Cmp 'refused'
    if ($refused) { return No $refused }
    $words = Num $Row 'words_total'
    if ($words -lt 1 -or $words -ne (Num $Cmp 'words_attempted')) { return No 'the parse-only row did not run the words the comparator tried' }
    if ((Num $Row 'cpus') -ne (Num $Cmp 'cpus')) { return No "PanGloss ran on $(Get-RowValue $Row 'cpus') cores, the comparator on $(Get-RowValue $Cmp 'cpus')" }
    if (Test-RowFlag $Row 'hit_memory_cap') { return No 'PanGloss hit the memory cap' }
    if ((Num $Row 'exit_code') -ne 0 -or (Test-RowFlag $Row 'stopped_at_limit') -or -not (Test-RowFlag $Row 'final')) { return No 'PanGloss did not end cleanly' }
    if ((Num $Row 'words_attempted') -ne $words) { return No 'PanGloss did not try every word' }
    # Every word must be finished or skipped for a letter the grammar does not define (SKIPPED, not counted here).
    if ((Num $Row 'words_gave_up') -ne 0 -or (Num $Row 'words_errored') -ne 0) { return No 'PanGloss gave up on some words' }
    $ours = Num $Row 'parse_ms'
    if ($null -eq $ours -or $ours -le 0) { return No 'PanGloss has no parse time' }
    if ((Num $Row 'runs') -lt $script:MeasureRuns -and $ours -le $script:SingleRunMs) { return No "PanGloss was not measured $($script:MeasureRuns) times" }
    $spread = Num $Row 'parse_spread'
    if ($null -eq $spread -or $spread -gt $script:MaxSpread) { return No "PanGloss's runs differ by more than $([int](100 * $script:MaxSpread))%" }
    $theirs = Num $Cmp 'parse_ms'
    if ($null -eq $theirs -or $theirs -le 0) { return No 'the comparator has no parse time' }
    if ($theirs -lt $ours) { return No 'PanGloss was not faster' }
    [pscustomobject]@{ Claim = $true; Factor = (Get-FlooredTwoFigures ($theirs / $ours)); AtLeast = $stopped; Reason = '' }
}

function Format-Time($ms) {
    # Seconds to two figures; whole seconds from 10 s.
    if ($null -eq $ms -or "$ms" -eq '') { return '-' }
    $s = [double]$ms / 1000.0
    $digits = if ($s -le 0 -or $s -ge 10) { 0 } else { 1 - [int][math]::Floor([math]::Log10($s)) }
    $s.ToString("N$digits", [Globalization.CultureInfo]::InvariantCulture) + ' s'
}

function Format-Factor([double]$x) { $x.ToString('#,0.#', [Globalization.CultureInfo]::InvariantCulture) + [char]0x00D7 }
