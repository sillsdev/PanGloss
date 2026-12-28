# The only place a speed-up figure is decided. Dot-sourced by compare-hermitcrab.ps1, headline.ps1 and claim.tests.ps1.
# One unit throughout: processor time spent parsing, grammar loading left out. C#'s time is always measured, never
# estimated from PanGloss's work counts.

# A PanGloss run parses for at least this much processor time; it aims at this much per thread, so that every thread has
# work for seconds.
$script:TargetCpuMs = 3000
# Runs this short (wall time) are measured three times and the best taken.
$script:RepeatMeasureMaxMs = 6000
# The work-share cross-check may differ from the direct measurement by at most this fraction of it.
$script:CrossCheckTolerance = 0.30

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

function Get-RepeatCount([double]$estimateMs, [int]$threads) {
    # Passes over the whole list for the target, with 20% to spare. The floor bounds a near-zero estimate.
    [int][math]::Max(1, [math]::Ceiling(1.2 * $script:TargetCpuMs * $threads / [math]::Max(0.05, $estimateMs)))
}

function Get-NextRepeatCount([int]$passes, [double]$cpuMs, [int]$threads) {
    # After a run under the target: scale up, at most tenfold (a near-zero time says little).
    [int][math]::Ceiling($passes * [math]::Min(10.0, 1.2 * $script:TargetCpuMs * $threads / [math]::Max(1.0, $cpuMs)))
}

function Get-WorkShare {
    # The first $Matched words' share of the work in a `batch --work-columns` TSV of $Total words repeated $Passes times
    # (work_steps is the last field), or $null when the file does not give the work of every word.
    param([Parameter(Mandatory)][string]$Tsv, [Parameter(Mandatory)][int]$Matched, [Parameter(Mandatory)][int]$Total, [int]$Passes = 1)
    if (-not (Test-Path -LiteralPath $Tsv)) { return $null }
    $all = 0.0; $head = 0.0; $seen = 0
    foreach ($line in [IO.File]::ReadLines($Tsv)) {
        $f = $line.Split("`t")
        if ($f.Count -lt 5 -or $f[3] -eq 'STARTED') { continue }
        $work = 0L
        if ($f.Count -lt 6 -or -not [long]::TryParse($f[-1], [ref]$work)) { return $null }
        $seen++; $all += $work
        if (([int]$f[0] % $Total) -lt $Matched) { $head += $work }
    }
    if ($seen -ne $Total * $Passes -or $all -le 0 -or $head -le 0) { return $null }
    $head / $all
}

function Get-ComparatorCpuMs {
    # HermitCrab's processor time for parsing. Stopped at a limit with words left, every core was busy for the whole
    # parse: cores x parse wall time. Otherwise the sum of its per-word times. $null when neither is known.
    param([Parameter(Mandatory)]$Cmp, [AllowEmptyCollection()][AllowNull()][double[]]$WordMs)
    $attempted = ConvertTo-Number (Get-RowValue $Cmp 'words_attempted')
    $total = ConvertTo-Number (Get-RowValue $Cmp 'words_total')
    if ($null -eq $attempted -or $attempted -lt 1) { return $null }
    if (((Test-RowFlag $Cmp 'stopped_at_limit') -or (Test-RowFlag $Cmp 'hit_memory_cap')) -and $attempted -lt $total) {
        $wall = ConvertTo-Number (Get-RowValue $Cmp 'parse_ms')
        if ($null -eq $wall) { return $null }
        return (ConvertTo-Number (Get-RowValue $Cmp 'cpus')) * $wall
    }
    if ($null -eq $WordMs -or $WordMs.Count -ne $attempted) { return $null }
    ($WordMs | Measure-Object -Sum).Sum
}

function Get-SpeedFigure {
    # "Faster at parsing by at least". $Cmp: the comparator row. $Row: the parse-only row (words_total = the words
    # HermitCrab tried; words_attempted and words_finished count every pass; cpu_ms is PanGloss's processor time for one
    # pass, work_share_ms its cross-check, comparator_cpu_ms HermitCrab's time). Returns Claim, Factor, Reason.
    param($Cmp, $Row)
    function No([string]$why) { [pscustomobject]@{ Claim = $false; Factor = $null; Reason = $why } }
    function Num($row, [string]$name) { ConvertTo-Number (Get-RowValue $row $name) }

    if ($null -eq $Cmp) { return No 'there is no comparator row' }
    if ($null -eq $Row) { return No 'there is no parse-only row' }
    if (-not ((Test-RowFlag $Cmp 'stopped_at_limit') -or (Test-RowFlag $Cmp 'hit_memory_cap'))) {
        if ((Num $Cmp 'exit_code') -ne 0 -or -not (Test-RowFlag $Cmp 'final')) { return No 'the comparator did not end cleanly' }
    }
    $words = Num $Row 'words_total'
    if ($words -lt 1 -or $words -ne (Num $Cmp 'words_attempted')) { return No 'the parse-only row did not run the words the comparator tried' }
    if ((Num $Row 'cpus') -ne (Num $Cmp 'cpus')) { return No "PanGloss ran $(Get-RowValue $Row 'cpus') threads, the comparator $(Get-RowValue $Cmp 'cpus')" }
    if (Test-RowFlag $Row 'hit_memory_cap') { return No 'PanGloss hit the memory cap' }
    if ((Num $Row 'exit_code') -ne 0 -or (Test-RowFlag $Row 'stopped_at_limit') -or -not (Test-RowFlag $Row 'final')) { return No 'PanGloss did not end cleanly' }
    $ours = Num $Row 'cpu_ms'
    if ($null -eq $ours -or $ours -le 0) { return No 'PanGloss has no processor time' }
    $passes = (Num $Row 'words_attempted') / $words
    if ($passes -lt 1 -or $passes -ne [math]::Floor($passes)) { return No 'PanGloss did not try every word of every pass' }
    if ((Num $Row 'words_finished') / $passes -lt (Num $Cmp 'words_finished')) { return No 'PanGloss finished fewer words than the comparator' }
    if ([math]::Round($ours * $passes) -lt $script:TargetCpuMs) { return No "PanGloss parsed for under $($script:TargetCpuMs) ms of processor time" }
    $share = Num $Row 'work_share_ms'
    if ($null -eq $share) { return No 'there is no work-share cross-check' }
    if ([math]::Abs($share - $ours) -gt $script:CrossCheckTolerance * $ours) { return No "the work-share cross-check differs by more than $([int](100 * $script:CrossCheckTolerance))%" }
    $theirs = Num $Row 'comparator_cpu_ms'
    if ($null -eq $theirs -or $theirs -le 0) { return No 'the comparator has no processor time' }
    if ($theirs -lt $ours) { return No 'PanGloss was not faster' }
    [pscustomobject]@{ Claim = $true; Factor = (Get-FlooredTwoFigures ($theirs / $ours)); Reason = '' }
}

function Format-CpuTime($ms) {
    # Seconds to two figures; whole seconds from 100 s.
    if ($null -eq $ms -or "$ms" -eq '') { return '-' }
    $s = [double]$ms / 1000.0
    $digits = if ($s -le 0 -or $s -ge 10) { 0 } else { 1 - [int][math]::Floor([math]::Log10($s)) }
    $s.ToString("N$digits", [Globalization.CultureInfo]::InvariantCulture) + ' s'
}

function Format-Factor([double]$x) { $x.ToString('#,0.#', [Globalization.CultureInfo]::InvariantCulture) + [char]0x00D7 }
