<#
  .DESCRIPTION
  The work sweep: run two `pangloss` binaries (Before = main, After = the change) over every grammar
  in rust/tools/sweep-manifest.json, one grammar at a time with --threads=1, and compare with
  parse_compare.py --multiset --work. A grammar passes when no word is NOT parse-exact, none is
  only on one side, and no word spends more work steps. CAPPED words are reported, not failed
  (compare their partial signatures by hand; .claude/skills/land-an-optimization/sweep.md).

  Grammars and word lists come from the SHARED corpus root (PANGLOSS_CORPUS_ROOT, else
  ~/.cache/pangloss/corpus), so any worktree can run it. A missing corpus prints how to populate
  it and exits 11; it never reads or needs files inside the worktree. docs/design/shared-corpus.md

  Example:
    pwsh -File rust/tools/sweep.ps1 -Before /scratch/bin/pangloss-before -After /scratch/bin/pangloss-after -OutDir /scratch/sweep
    pwsh -File rust/tools/sweep.ps1 -Before ... -After ... -Entries tam,swh
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Before,
    [Parameter(Mandatory)][string]$After,
    [string]$OutDir,
    [string[]]$Entries,
    [string]$CorpusRoot,
    [string]$RepoRoot
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '_common.ps1')

$repoRoot = if ($RepoRoot) { $RepoRoot } else { Split-Path (Split-Path $PSScriptRoot -Parent) -Parent }
if (-not $CorpusRoot) { $CorpusRoot = Get-CorpusRoot -RepoRoot $repoRoot }
$manifest = Get-SweepManifest -RepoRoot $repoRoot
$selected = @($manifest.entries | Where-Object { -not $Entries -or $Entries -contains $_.name })
if ($selected.Count -eq 0) { Write-Host "[sweep] no manifest entry matches -Entries $($Entries -join ',')" -ForegroundColor Red; exit 2 }
foreach ($bin in @($Before, $After)) {
    if (-not (Test-Path $bin -PathType Leaf)) { Write-Host "[sweep] binary not found: $bin" -ForegroundColor Red; exit 2 }
}

# A populate holds the exclusive lock while it swaps entries in; wait for it rather than read half an entry.
$lock = Open-CorpusLock -CorpusRoot $CorpusRoot -Shared -TimeoutSeconds 120
if (-not $lock) { Write-Host "[sweep] refused: a corpus-populate holds the lock on $CorpusRoot for over 120 s; retry when it finishes." -ForegroundColor Red; exit $script:ExitCodeMissingCorpus }
$resolved = @($selected | ForEach-Object { Test-SweepEntryPresent -Entry $_ -CorpusRoot $CorpusRoot })
$missing = @($resolved | Where-Object { -not $_.Ok })
if ($missing.Count -gt 0) {
    Write-Host "[sweep] refused BEFORE running: sweep corpus missing or does not match sweep-manifest.json under $CorpusRoot -- $(($missing | ForEach-Object Name) -join ', ')" -ForegroundColor Red
    foreach ($m in $missing) { Write-Host "  $($m.Name): $($m.Problem)" -ForegroundColor Red }
    Write-Host "[sweep] recovery: $(Get-CorpusPopulateHint -CorpusRoot $CorpusRoot)" -ForegroundColor Yellow
    exit $script:ExitCodeMissingCorpus
}

if (-not $OutDir) { $OutDir = Join-Path ([IO.Path]::GetTempPath()) "pangloss-sweep-$PID" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
Write-Host "[sweep] corpus root $CorpusRoot; output $OutDir"

$python = if (Get-Command python3 -ErrorAction SilentlyContinue) { 'python3' } else { 'python' }
$compare = Join-Path $PSScriptRoot 'parse_compare.py'
$rows = @()
foreach ($e in $selected) {
    $r = $resolved | Where-Object { $_.Name -eq $e.name }
    $words = $r.Words
    if ($e.exclude_words) {
        $words = Join-Path $OutDir "$($e.name).words.txt"
        $kept = @(Get-Content -LiteralPath $r.Words | Where-Object { $e.exclude_words -notcontains $_.Trim() })
        $dropped = [int]$e.word_count - @($kept | Where-Object { $_.Trim() }).Count
        if ($dropped -ne [int]$e.excluded_count) {
            Write-Host "[sweep] refused: $($e.name) exclude_words removed $dropped line(s), manifest expects $($e.excluded_count)" -ForegroundColor Red
            exit $script:ExitCodeMissingCorpus
        }
        Set-Content -LiteralPath $words -Value $kept
        Write-Host "[sweep] $($e.name): excluding $($e.exclude_words -join ', ') (wall-clock dependent; see sweep-manifest.json)"
    }
    $tsv = @{}
    foreach ($side in @(@('before', $Before), @('after', $After))) {
        $out = Join-Path $OutDir "$($e.name).$($side[0]).tsv"
        $batchArgs = @('batch', '--threads=1', '--work-columns', '--out', $out) + @($e.args) + @($r.Grammar, $words)
        Write-Host "[sweep] $($e.name) $($side[0])"
        & $side[1] @batchArgs *> (Join-Path $OutDir "$($e.name).$($side[0]).log")
        if ($LASTEXITCODE -ne 0) { Write-Host "[sweep] $($side[0]) batch failed on $($e.name) (exit $LASTEXITCODE); see $OutDir/$($e.name).$($side[0]).log" -ForegroundColor Red; exit 1 }
        $tsv[$side[0]] = $out
    }
    $text = (& $python -I $compare $tsv.after $tsv.before --multiset --work | Out-String)
    Set-Content -Path (Join-Path $OutDir "$($e.name).compare.txt") -Value $text
    $n      = [int]([regex]::Match($text, 'words in both: (\d+)').Groups[1].Value)
    $exact  = [int]([regex]::Match($text, 'PARSE-EXACT\s+(\d+)').Groups[1].Value)
    $capped = [int]([regex]::Match($text, 'CAPPED\s+(\d+)\s+\(\s*[\d.]+%\)\s+\(work cap').Groups[1].Value)
    $bad    = [int]([regex]::Match($text, 'NOT parse-exact\s*(\d+)').Groups[1].Value)
    $only   = [int]([regex]::Match($text, 'only-in-rust: (\d+)').Groups[1].Value) + [int]([regex]::Match($text, 'only-in-ref: (\d+)').Groups[1].Value)
    $more   = [int]([regex]::Match($text, 'MORE-WORK\s+(\d+)').Groups[1].Value)
    $pass   = ($n -gt 0 -and $bad -eq 0 -and $only -eq 0 -and $more -eq 0)
    $rows += [PSCustomObject]@{ Entry = $e.name; Words = $n; ParseExact = $exact; Capped = $capped; NotExact = $bad; OnlyOneSide = $only; MoreWork = $more; Pass = $pass }
}
$rows | Format-Table -AutoSize | Out-String | Write-Host
$failed = @($rows | Where-Object { -not $_.Pass })
if ($failed.Count -gt 0) { Write-Host "[sweep] FAIL: $(($failed | ForEach-Object Entry) -join ', ')" -ForegroundColor Red; exit 1 }
Write-Host "[sweep] every grammar PARSE-EXACT, no word more work ($($rows.Count) grammar(s))." -ForegroundColor Green
