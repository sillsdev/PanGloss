<#
  Regenerates the published speed-up numbers from a committed results folder:
    pwsh tools/bench/update-numbers.ps1 -Results tools/bench/results/2026-12-14
  Writes headline.md and headline-data.json into the folder, replaces the text between
  <!-- bench:begin --> and <!-- bench:end --> in docs/benchmarks/README.md, with a pointer to it in tools/bench/README.md, and writes the
  pitch deck's data file (docs/pitch/bench-data.json, or -PitchData) when its folder exists. Use -Check to fail instead of writing when anything is stale.
  To add a run: drop its results.csv in a folder under -Results and point headline.json at it.
  To refresh only PanGloss: run compare-hermitcrab.ps1 -PanGlossOnly (it reuses the stored Machine baseline, tools/bench/baseline)
  per Machine version, and use those results.csv files as the run folders. See tools/bench/README.md, "The stored Machine baseline".
#>
param([Parameter(Mandatory)][string]$Results, [string]$PitchData, [string]$Root, [switch]$Check, [switch]$AllowMissing)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'headline.ps1')
$root = if ($Root) { (Resolve-Path -LiteralPath $Root).Path } else { (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path }
$Results = (Resolve-Path -LiteralPath $Results).Path
if (-not $PitchData) { $PitchData = Join-Path $root 'docs/pitch/bench-data.json' }

$h = Get-Headline $Results -Publish -AllowMissing:$AllowMissing
$md = ConvertTo-HeadlineMarkdown $h
$json = ConvertTo-HeadlineData $h
# Every file's new text is computed, and every marker block checked, before any file is written.
$writes = [ordered]@{}
function Put([string]$path, [string]$text) {
    $text = $text.TrimEnd() + "`n"
    $old = if (Test-Path -LiteralPath $path) { [IO.File]::ReadAllText($path) } else { '' }
    if ($old -cne $text) { $script:writes[$path] = $text }
}
Put (Join-Path $Results 'headline.md') $md
Put (Join-Path $Results 'headline-data.json') $json
$rx = [regex]'(?s)<!-- bench:begin -->.*?<!-- bench:end -->'
# The table is in docs/benchmarks/README.md; the bench README points at it.
$leaf = Split-Path -Leaf $Results
$blocks = [ordered]@{
    'docs/benchmarks/README.md' = $md
    'tools/bench/README.md' = "The current figures are in [``docs/benchmarks/README.md``](../../docs/benchmarks/README.md#current-results), and their data in [``results/$leaf``](results/$leaf)."
}
foreach ($f in $blocks.Keys) {
    $block = $blocks[$f]
    $p = Join-Path $root $f
    $t = [IO.File]::ReadAllText($p)
    if (-not $rx.IsMatch($t)) { throw "$f has no <!-- bench:begin --> ... <!-- bench:end --> block; nothing was written" }
    Put $p ($rx.Replace($t, [Text.RegularExpressions.MatchEvaluator]{ param($x) "<!-- bench:begin -->`n$block`n<!-- bench:end -->" }))
}
if (Test-Path -LiteralPath (Split-Path $PitchData)) { Put $PitchData $json }
if ($Check) {
    if ($writes.Count) { Write-Error "stale (run update-numbers.ps1): $($writes.Keys -join ', ')"; exit 1 }
} else {
    foreach ($p in $writes.Keys) { [IO.File]::WriteAllText($p, $writes[$p], [Text.UTF8Encoding]::new($false)) }
}
Write-Host "numbers from $Results"
