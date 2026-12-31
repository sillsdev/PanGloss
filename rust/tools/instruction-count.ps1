<#
  .DESCRIPTION
  Retired instructions of the parse under valgrind callgrind, for two `pangloss` release binaries over one grammar and word list
  (Linux and WSL). Collects only inside `Morpher::parse_word_run`, so the grammar load is not counted. Each side runs twice at
  `--threads 1`, with std HashMap keys pinned by a preloaded shim and mimalloc's time-based purge off. Refuses (exit 2) when the
  two binaries' readings differ, a word was SKIPPED, a list line holds a TAB or a run failed.
  -WorkCap and -WordMemCapMib are passed to `batch` as --work-cap and --word-mem-cap-mib, to bound a heavy word. No word text is printed or kept.

  Usage: pwsh -NoProfile -File rust/tools/instruction-count.ps1 -Before <pangloss> -After <pangloss> -Grammar <grammar> -Words <words.txt>
         [-WorkCap <n>] [-WordMemCapMib <n>]
#>
[CmdletBinding()]
param([string]$Before, [string]$After, [string]$Grammar, [string]$Words, [string]$WorkCap, [string]$WordMemCapMib)
$ErrorActionPreference = 'Stop'

function Get-CallgrindTotal {
    param([Parameter(Mandatory)][AllowEmptyString()][string[]]$Lines)
    foreach ($key in 'totals:', 'summary:') {
        foreach ($line in $Lines) {
            if ($line.StartsWith($key)) { return [double](($line -split '\s+')[1]) }
        }
    }
    throw 'callgrind output has neither a totals nor a summary line'
}

function Get-WordListProblem {
    # $null when every line reaches the result rows as written: batch copies a TAB into its TSV, which shifts the columns.
    param([Parameter(Mandatory)][AllowEmptyCollection()][AllowEmptyString()][string[]]$Lines)
    $tabbed = @($Lines | Where-Object { $_.Trim().Contains("`t") }).Count
    if ($tabbed -gt 0) { return "$tabbed line(s) of the word list hold a TAB" }
    return $null
}

function Get-Readings {
    # One "idx status signature" line per result row of a batch TSV, in word order; the word column is never kept.
    param([Parameter(Mandatory)][AllowEmptyCollection()][AllowEmptyString()][string[]]$Lines)
    $rows = @(foreach ($line in $Lines) {
            $f = $line.Split("`t")
            if ($f.Count -ge 5 -and $f[2] -ne 'STARTED') { [PSCustomObject]@{ Index = [int]$f[0]; Status = $f[3]; Text = "$($f[0]) $($f[3]) $($f[4])" } }
        })
    return @($rows | Sort-Object Index)
}

function Get-ReadingsProblem {
    # $null when both sides read every word the same way and parsed it, otherwise why the counts must not be compared.
    param([AllowEmptyCollection()][object[]]$First = @(), [AllowEmptyCollection()][object[]]$Other = @(), [int]$WordCount)
    if ($WordCount -eq 0) { return 'the word list is empty' }
    if ($First.Count -ne $WordCount -or $Other.Count -ne $WordCount) { return "$($First.Count) and $($Other.Count) result rows for $WordCount word(s)" }
    $skipped = @(@($First) + @($Other) | Where-Object Status -eq 'SKIPPED').Count
    if ($skipped -gt 0) { return "$skipped result row(s) are SKIPPED, so those words were never parsed" }
    $differ = @(0..($WordCount - 1) | Where-Object { $First[$_].Text -cne $Other[$_].Text }).Count
    if ($differ -gt 0) { return "$differ word(s) differ in status or signature" }
    return $null
}

function Get-RoundSpread {
    # How far one side's rounds are apart, in percent of the smaller.
    param([Parameter(Mandatory)][double[]]$Counts)
    $m = $Counts | Measure-Object -Minimum -Maximum
    return 100 * ($m.Maximum - $m.Minimum) / $m.Minimum
}

if ($MyInvocation.InvocationName -eq '.') { return }

$work = $null
try {
    foreach ($name in 'Before', 'After', 'Grammar', 'Words') {
        $path = Get-Variable $name -ValueOnly
        if (-not $path -or -not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "-$name is not a file: '$path'" }
        Set-Variable $name (Resolve-Path -LiteralPath $path).Path
    }
    foreach ($tool in 'valgrind', 'rustc') { if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "$tool is not on PATH" } }
    $lines = [IO.File]::ReadAllLines($Words)
    $problem = Get-WordListProblem -Lines $lines
    if ($problem) { throw $problem }
    # batch drops blank lines.
    $wordCount = @($lines | Where-Object { $_.Trim() }).Count
    $caps = @()
    if ($WorkCap) { $caps += '--work-cap', $WorkCap }
    if ($WordMemCapMib) { $caps += '--word-mem-cap-mib', $WordMemCapMib }
    $work = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) "instruction-count-$([guid]::NewGuid().ToString('N'))")).FullName
    $shim = Join-Path $work 'libfixedrandom.so'
    & rustc -O --crate-type cdylib -C panic=abort "$PSScriptRoot/instruction-count-fixed-random.rs" -o $shim
    if ($LASTEXITCODE -ne 0) { throw 'could not build the hash-key pinning shim' }

    # Equal-length neutral run names: 'before' and 'after' in the output path biased a self-comparison by about 1%.
    $sides = @{ sideA = $Before; sideB = $After }
    $counts = @{ sideA = @(); sideB = @() }
    $first = $null
    foreach ($run in @(@(1, 'sideA'), @(1, 'sideB'), @(2, 'sideB'), @(2, 'sideA'))) {
        $round, $side = $run
        $stem = Join-Path $work "r$round-$side"
        & env "LD_PRELOAD=$shim" 'MIMALLOC_PURGE_DELAY=-1' valgrind --tool=callgrind --collect-atstart=no '--toggle-collect=*parse_word_run*' `
            "--callgrind-out-file=$stem.cg" $sides[$side] batch $Grammar $Words --out "$stem.tsv" --max-words all --threads 1 @caps > "$stem.out" 2> "$stem.err"
        if ($LASTEXITCODE -ne 0) { throw "the run of $side in round $round exited with code $LASTEXITCODE" }
        $readings = @(Get-Readings -Lines ([IO.File]::ReadAllLines("$stem.tsv")))
        if ($null -eq $first) { $first = $readings }
        $problem = Get-ReadingsProblem -First $first -Other $readings -WordCount $wordCount
        if ($problem) { throw "round $round, ${side}: $problem" }
        $total = Get-CallgrindTotal -Lines ([IO.File]::ReadAllLines("$stem.cg"))
        if ($total -le 0) { throw "callgrind counted nothing inside parse_word_run for ${side}: the binary is stripped of that symbol or never parsed" }
        $counts[$side] += $total
    }

    $mean = @{}
    foreach ($side in 'sideA', 'sideB') {
        $label = if ($side -eq 'sideA') { 'before' } else { 'after' }
        $mean[$side] = ($counts[$side] | Measure-Object -Average).Average
        Write-Host ("{0,-6} {1:N0} | {2:N0}" -f $label, $counts[$side][0], $counts[$side][1])
        $spread = Get-RoundSpread -Counts $counts[$side]
        if ($spread -gt 0.5) { Write-Host ("WARNING: the two rounds of $label disagree by {0:0.00}%, more than 0.5%" -f $spread) }
    }
    Write-Host ("change {0:+0.00;-0.00;0.00}% over $wordCount word(s), after against before" -f (100 * ($mean.sideB - $mean.sideA) / $mean.sideA))
    $code = 0
} catch {
    Write-Host "instruction-count REFUSED: $($_.Exception.Message)"
    $code = 2
} finally {
    # The directory holds word text.
    if ($work) { Remove-Item -LiteralPath $work -Recurse -Force }
}
exit $code
