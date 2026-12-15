<#
  Regenerates the published speed-up numbers from a committed results folder:
    pwsh tools/bench/update-numbers.ps1 -Results tools/bench/results/2026-12-14
  Writes headline.md and headline-data.json into the folder, replaces the text between
  <!-- bench:begin --> and <!-- bench:end --> in README.md and tools/bench/README.md, and writes the
  pitch deck's data file when docs/pitch exists. Use -Check to fail instead of writing when anything is stale.
  To add a run: drop its results.csv in a folder under -Results and point headline.json at it.
#>
param([Parameter(Mandatory)][string]$Results, [string]$PitchData, [switch]$Check)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'headline.ps1')
$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$Results = (Resolve-Path -LiteralPath $Results).Path
if (-not $PitchData) { $PitchData = Join-Path $root 'docs/pitch/bench-data.json' }

$h = Get-Headline $Results
$md = ConvertTo-HeadlineMarkdown $h
$json = ConvertTo-HeadlineData $h
$stale = @()
function Put([string]$path, [string]$text) {
    $text = $text.TrimEnd() + "`n"
    $old = if (Test-Path -LiteralPath $path) { [IO.File]::ReadAllText($path) } else { '' }
    if ($old -ceq $text) { return }
    if ($Check) { $script:stale += $path } else { [IO.File]::WriteAllText($path, $text, [Text.UTF8Encoding]::new($false)) }
}
Put (Join-Path $Results 'headline.md') $md
Put (Join-Path $Results 'headline-data.json') $json
foreach ($f in 'README.md', 'tools/bench/README.md') {
    $p = Join-Path $root $f
    $t = [IO.File]::ReadAllText($p)
    $rx = [regex]'(?s)<!-- bench:begin -->.*?<!-- bench:end -->'
    if (-not $rx.IsMatch($t)) { throw "$f has no <!-- bench:begin --> ... <!-- bench:end --> block" }
    Put $p ($rx.Replace($t, [Text.RegularExpressions.MatchEvaluator]{ param($x) "<!-- bench:begin -->`n$md`n<!-- bench:end -->" }))
}
if (Test-Path -LiteralPath (Split-Path $PitchData)) { Put $PitchData $json }
if ($stale) { Write-Error "stale (run update-numbers.ps1): $($stale -join ', ')"; exit 1 }
Write-Host "numbers from $Results"
