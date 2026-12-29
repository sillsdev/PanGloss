<#
.SYNOPSIS
  Stores the per-word Machine (HermitCrab) output of a compare-hermitcrab.ps1 run as the Machine baseline that
  `compare-hermitcrab.ps1 -PanGlossOnly` joins against.
.DESCRIPTION
  Reads, per grammar of the run, hc-words.tsv, words.txt and results.csv from -RunDir and the grammar file from -Grammars,
  and writes counts and times (no word text) plus the sha256 of the grammar file and word list into -BaselineDir.
  An entry for the same Machine version and grammar is replaced; others are kept.
.EXAMPLE
  pwsh tools/bench/export-baseline.ps1 -RunDir bench-run/out-398 -Grammars bench-run/grammars.json -Date 2026-12-14 -Harness 'bench-baseline-2026-12-14 (e1fdae014)' -Only tam,sme
#>
param(
    [Parameter(Mandatory)][string]$RunDir,
    [Parameter(Mandatory)][string]$Grammars,
    [Parameter(Mandatory)][string]$Date,
    [Parameter(Mandatory)][string]$Harness,
    [string[]]$Only,
    [string]$BaselineDir = (Join-Path $PSScriptRoot 'baseline')
)
Set-StrictMode -Version 3
$Only = @($Only | ForEach-Object { $_ -split "," })   # pwsh -File passes a comma list as one string
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'baseline.ps1')
$utf8 = [Text.UTF8Encoding]::new($false)
$list = @(Get-Content -Raw -LiteralPath $Grammars | ConvertFrom-Json)
$listDir = Split-Path -Parent (Resolve-Path -LiteralPath $Grammars).Path
$csv = @(Import-Csv -LiteralPath (Join-Path $RunDir 'results.csv'))
New-Item -ItemType Directory -Force $BaselineDir | Out-Null
$manifestPath = Join-Path $BaselineDir 'baseline.json'
$entries = [System.Collections.Generic.List[object]]::new()
if (Test-Path -LiteralPath $manifestPath) { foreach ($e in (Read-Baseline $BaselineDir).entries) { $entries.Add($e) } }

foreach ($row in @($csv | Where-Object { $_.row -eq 'comparator' -and $_.engine -eq 'HermitCrab' })) {
    $name = $row.grammar
    if ($Only -and $name -notin $Only) { continue }
    $g = @($list | Where-Object { $_.name -eq $name }) | Select-Object -First 1
    if (-not $g) { throw "$name is not in $Grammars" }
    $project = if ([IO.Path]::IsPathRooted($g.project)) { $g.project } else { Join-Path $listDir $g.project }
    $dir = Join-Path $RunDir $name
    $words = @([IO.File]::ReadAllLines((Join-Path $dir 'words.txt'), $utf8) | Where-Object { $_ })
    # A run killed at the memory cap never wrote its per-word file: the entry then holds the result row only.
    $tsvPath = Join-Path $dir 'hc-words.tsv'
    $rel = $null
    if (Test-Path -LiteralPath $tsvPath) {
        $tsv = @([IO.File]::ReadAllLines($tsvPath, $utf8) | Where-Object { $_ })
        if ($tsv.Count -ne [int]$row.words_attempted) { throw "${name}: hc-words.tsv has $($tsv.Count) rows, results.csv says $($row.words_attempted) attempted" }
        $rel = "$($row.version)/$name.tsv"
        $out = Join-Path $BaselineDir $rel
        New-Item -ItemType Directory -Force (Split-Path $out) | Out-Null
        $body = [System.Text.StringBuilder]::new("index`tparses`tms`tstatus`n")
        for ($i = 0; $i -lt $tsv.Count; $i++) {
            $f = $tsv[$i].Split("`t")   # word, parses, ms, status: the word is dropped here
            if ($f.Count -ne 4) { throw "${name}: hc-words.tsv line $($i + 1) does not have 4 fields (word, parses, ms, status)" }
            if ($f[3] -notin 'ok', 'errored', 'unfinished') { throw "${name}: hc-words.tsv line $($i + 1) has unknown status '$($f[3])'" }
            $n = 0
            if ($f[3] -eq 'ok' -and (-not [int]::TryParse($f[1], [ref]$n) -or $n -lt 0)) { throw "${name}: hc-words.tsv line $($i + 1) has non-integer parses '$($f[1])' for ok status" }
            [void]$body.Append("$i`t$($f[1])`t$($f[2])`t$($f[3])`n")
        }
        [IO.File]::WriteAllText($out, $body.ToString(), $utf8)
    }
    if ($words.Count -ne [int]$row.words_total) { throw "${name}: words.txt has $($words.Count) words, results.csv says $($row.words_total)" }
    $result = Get-Content -Raw -LiteralPath (Join-Path $dir 'hc-result.json') | ConvertFrom-Json
    $stored = [ordered]@{}
    foreach ($f in $script:BaselineRowFields) { $stored[$f] = $row.$f }
    $entry = [pscustomobject][ordered]@{
        machineVersion = $row.version; machineVersionFull = $result.hermitcrab_version; grammar = $name
        grammarSha256 = (Get-FileSha256 $project); wordsSha256 = (Get-WordsHash $words); wordsTotal = $words.Count; wordsAttempted = [int]$row.words_attempted
        harness = $Harness; date = $Date; file = $rel; row = [pscustomobject]$stored
    }
    $old = @($entries | Where-Object { $_.machineVersion -eq $entry.machineVersion -and $_.grammar -eq $name })
    foreach ($o in $old) { [void]$entries.Remove($o) }
    $entries.Add($entry)
    Write-Host "$($row.version) $name`: $($row.words_attempted) words attempted, per-word file: $([bool]$rel)"
}
$sorted = @($entries | Sort-Object { $_.machineVersion }, { $_.grammar })
[IO.File]::WriteAllText($manifestPath, ([ordered]@{ entries = $sorted } | ConvertTo-Json -Depth 6) + "`n", $utf8)
