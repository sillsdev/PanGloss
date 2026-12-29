<#
.SYNOPSIS
  Builds PanGloss in Brief (pitch-short.md) into dist/ as PDF, HTML or PPTX, or another deck beside its source.
.EXAMPLE
  ./build.ps1                # PDF and HTML
  ./build.ps1 -Format pdf    # one format: pdf, html or pptx
  ./build.ps1 -Format pdf -Source ../research/optimization/optimization-talk.md    # a path from this folder
.NOTES
  The release version and the divergence count are read at build time and replace {{VERSION}} and
  {{DIVERGENCES}} in the deck, so the deck cannot drift from them.
#>
param(
    [ValidateSet('all', 'pdf', 'html', 'pptx')] [string] $Format = 'all',
    [string] $Source = 'pitch-short.md'
)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

# The output is named after the deck's title; a deck not listed here keeps its file name.
$names = @{ 'pitch-short.md' = 'PanGloss-in-Brief' }
if (-not (Test-Path $Source)) { throw "no such deck: $Source" }
$leaf = Split-Path -Leaf $Source
# A deck in another folder keeps its own figures, and its output goes beside it.
$deckDir = Split-Path -Parent (Resolve-Path $Source).Path
$outDir = if ($deckDir -eq $PSScriptRoot) { 'dist' } else { $deckDir }
$name = if ($names.ContainsKey($leaf)) { $names[$leaf] } else { [IO.Path]::GetFileNameWithoutExtension($leaf) }

# Latest released version: the highest v* tag. A shallow clone with no tags falls back to the newest CHANGELOG section.
$repoRoot = (git -C $PSScriptRoot rev-parse --show-toplevel).Trim()
$tag = git -C $repoRoot tag --list 'v*' --sort=-version:refname | Select-Object -First 1
if ($tag) { $version = $tag.TrimStart('v') }
else {
    $heading = Select-String -Path (Join-Path $repoRoot 'CHANGELOG.md') -Pattern '^## (\d+\.\d+\.\d+)' | Select-Object -First 1
    if (-not $heading) { throw 'no release tag and no CHANGELOG version heading' }
    $version = $heading.Matches[0].Groups[1].Value
}
# Active divergences: the numbered entry files in docs/divergences (the README lists them, and retired ones only in history).
$divergences = @(Get-ChildItem -Path (Join-Path $repoRoot 'docs/divergences') -File -Filter '*.md' |
        Where-Object { $_.Name -match '^\d{3}-' }).Count
if ($divergences -lt 1) { throw 'no divergence entries found' }
Write-Host "release $version, $divergences divergences"

$marpBase = @('--yes', '@marp-team/marp-cli@4')
$marpOptions = @('--theme', 'theme/pitch.css', '--html', '--allow-local-files', '--no-stdin')
# On Windows Marp finds Edge or Chrome itself. On Linux there is usually neither, so use CHROME_PATH, or the
# chrome-headless-shell that README.md's one-time setup puts under ~/.cache/pangloss-pitch.
$onWindows = $PSVersionTable.PSVersion.Major -lt 6 -or $IsWindows
if (-not $onWindows) {
    $browser = $env:CHROME_PATH
    if (-not $browser) {
        $cache = Join-Path ([Environment]::GetFolderPath('UserProfile')) '.cache/pangloss-pitch/chrome-headless-shell'
        $browser = Get-ChildItem -Path $cache -Recurse -File -Filter 'chrome-headless-shell' -ErrorAction SilentlyContinue |
            Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
    }
    if ($browser) { $marpOptions += @('--browser-path', $browser) }
}
New-Item -ItemType Directory -Force $outDir | Out-Null

# An artboard is a Claude Design file, kept verbatim: only the markup between its <helmet> and the end of
# <x-dc> is drawing, and it is drawn at its slot's exact size, so it goes in unscaled.
$figure = '(?m)^!\[(?<class>[^\]]*)\]\((?<path>figures/[^)]+\.dc\.html)\)[ \t]*\r?$'
# The speed page reads bench-data.json, which tools/bench/update-numbers.ps1 writes from the committed run data.
function Get-Bench {
    $b = Get-Content -Raw -Encoding utf8 (Join-Path $PSScriptRoot 'bench-data.json') | ConvertFrom-Json
    if ($b.PSObject.Properties['method'].Value -ne 'elapsed-parse') { throw 'bench-data.json predates the parsing-only figures: run tools/bench/update-numbers.ps1 on a newer results folder' }
    $early, $today = foreach ($key in 'early', 'today') { $b.columns | Where-Object key -eq $key }
    $all = @($early.rows + $today.rows) | Where-Object { $_.claim }
    if (-not $all) { throw 'bench-data.json has no speed figure' }
    $lo = ($all | Measure-Object factor -Minimum).Minimum; $hi = ($all | Measure-Object factor -Maximum).Maximum
    $headline = 'PanGloss parsed {0:N0} to {1:N0} times faster than Machine on the same words and cores, grammar loading left out.' -f $lo, $hi
    $lines = @("| grammar | Machine $($early.version), early 2026: faster by | Machine $($today.version), today: faster by |", '|---|---:|---:|')
    for ($i = 0; $i -lt $early.rows.Count; $i++) {
        $e = $early.rows[$i]; $t = $today.rows[$i]
        if ($e.grammar -ne $t.grammar) { throw 'bench-data.json: the two columns list different grammars' }
        $cell = { param($r)
            if (-not $r.claim) { return 'no claim' }
            $(if ($r.atLeast) { 'at least ' }) + "**$($r.factorText)**" + $(if ($r.contested) { ' †' }) + $(if ($r.errored) { ' ‡' })
        }
        $lines += "| $($e.name) | $(& $cell $e) | $(& $cell $t) |"
    }
    $marks = @()
    if ($all | Where-Object { $_.contested }) { $marks += '† other load rose during that run' }
    if ($all | Where-Object { $_.errored }) { $marks += '‡ Machine errored on some words' }
    $caveat = ('PanGloss ran the same words Machine tried, once; median of five runs. {0}, {1} CPUs, {2} GB cap, {3}-minute limit. {4}. [Run data and notes]({5})' -f
        $b.machine, $b.cpus, $b.memoryCapGB, $b.limitMinutes, ($marks -join '; '), $b.resultsUrl)
    @{ '{{BENCH_HEADLINE}}' = $headline; '{{BENCH_TABLE}}' = ($lines -join "`n"); '{{BENCH_CAVEAT}}' = $caveat }
}
function Expand-Deck([string] $text) {
    $text = $text.Replace('{{VERSION}}', $version).Replace('{{DIVERGENCES}}', "$divergences")
    if ($text.Contains('{{BENCH_')) { $bench = Get-Bench; foreach ($k in $bench.Keys) { $text = $text.Replace($k, $bench[$k]) } }
    [regex]::Replace($text, $figure, {
            param($m)
            $page = Get-Content -Raw -Encoding utf8 (Join-Path $deckDir $m.Groups['path'].Value)
            $body = [regex]::Match($page, '(?s)</helmet>(?<body>.*)</x-dc>')
            if (-not $body.Success) { throw "not an artboard: $($m.Groups['path'].Value)" }
            "<figure class=`"frame $($m.Groups['class'].Value)`">$($body.Groups['body'].Value.Trim())</figure>"
        })
}

# One intermediate file per deck, beside it so that its figure paths hold; two builds never overwrite each other's.
$build = Join-Path $deckDir ".$([IO.Path]::GetFileNameWithoutExtension($leaf)).build.md"
Set-Content -NoNewline -Encoding utf8 $build (Expand-Deck (Get-Content -Raw -Encoding utf8 $Source))
try {
    $formats = if ($Format -eq 'all') { @('pdf', 'html') } else { @($Format) }
    foreach ($f in $formats) {
        $out = Join-Path $outDir "$name.$f"
        $flag = if ($f -eq 'html') { @() } else { @("--$f") }
        $cmd = $marpBase + @($build) + $marpOptions + $flag + @('-o', $out)
        npx @cmd
        if ($LASTEXITCODE -ne 0) { throw "marp failed for $Source ($f)" }
        Write-Host "wrote $out"
    }
}
finally {
    Remove-Item -Force $build -ErrorAction SilentlyContinue    # on Linux a dot file is hidden and needs -Force
}
