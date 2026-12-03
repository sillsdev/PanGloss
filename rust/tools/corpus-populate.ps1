<#
  .DESCRIPTION
  Populates the SHARED corpus root once, so every worktree reads it in place (nothing is copied or
  linked per worktree). Copies one sweep entry's grammar and word list (and a sibling
  WritingSystemStore directory, which a .fwdata grammar needs) into <root>/sweep/<Name>/.
  Root: -Root, else PANGLOSS_CORPUS_ROOT, else ~/.cache/pangloss/corpus. docs/design/shared-corpus.md

  The source must match rust/tools/sweep-manifest.json (sha256 of grammar and words, word count);
  a mismatch is refused (exit 11) and nothing is written. The entry is staged in a temp directory
  inside the root and swapped in by rename while holding the exclusive populate lock, so a sweep
  (which holds the lock shared) never sees a partial entry and two populates never interleave.

  Examples:
    pwsh -File rust/tools/corpus-populate.ps1 -Name tam -Grammar /path/tam.fwdata -Words /path/words.txt
    pwsh -File rust/tools/corpus-populate.ps1 -List     # which entries are present, which are missing
#>
[CmdletBinding()]
param(
    [string]$Name,
    [string]$Grammar,
    [string]$Words,
    [string]$Root,
    [switch]$List,
    [string]$RepoRoot,
    [int]$LockTimeoutSeconds = 300
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '_common.ps1')

$repoRoot = if ($RepoRoot) { $RepoRoot } else { Split-Path (Split-Path $PSScriptRoot -Parent) -Parent }
if (-not $Root) { $Root = Get-CorpusRoot -RepoRoot $repoRoot }
$manifest = Get-SweepManifest -RepoRoot $repoRoot

if ($List -or -not $Name) {
    Write-Host "corpus root: $Root"
    foreach ($e in $manifest.entries) {
        $r = Test-SweepEntryPresent -Entry $e -CorpusRoot $Root
        Write-Host ("  {0,-12} {1}" -f $e.name, $(if ($r.Ok) { 'present, verified' } else { "NOT OK: $($r.Problem)" }))
    }
    if (-not $Name) { Write-Host 'populate one with: -Name <entry> -Grammar <file> -Words <file>' }
    exit 0
}

$entry = @($manifest.entries | Where-Object { $_.name -eq $Name })
if ($entry.Count -ne 1) { Write-Host "[corpus-populate] unknown entry '$Name'; entries: $(($manifest.entries | ForEach-Object name) -join ', ')" -ForegroundColor Red; exit 2 }
$entry = $entry[0]
foreach ($f in @($Grammar, $Words)) {
    if (-not $f -or -not (Test-Path $f -PathType Leaf)) { Write-Host "[corpus-populate] -Grammar and -Words must name existing files (got '$f')" -ForegroundColor Red; exit 2 }
}

$lock = Open-CorpusLock -CorpusRoot $Root -TimeoutSeconds $LockTimeoutSeconds
if (-not $lock) { Write-Host "[corpus-populate] another populate or a running sweep holds the lock on $Root; retry when it finishes." -ForegroundColor Red; exit $script:ExitCodeMissingCorpus }
$stage = $null
try {
    $sweepDir = Join-Path $Root 'sweep'
    New-Item -ItemType Directory -Force -Path $sweepDir | Out-Null
    $stage = Join-Path $sweepDir ".stage-$Name-$PID"
    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    New-Item -ItemType Directory -Force -Path $stage | Out-Null
    Copy-Item -LiteralPath $Grammar -Destination (Join-Path $stage $entry.grammar)
    Copy-Item -LiteralPath $Words -Destination (Join-Path $stage $entry.words)
    $ws = Join-Path (Split-Path $Grammar -Parent) 'WritingSystemStore'
    if (Test-Path $ws -PathType Container) { Copy-Item -LiteralPath $ws -Destination $stage -Recurse }

    # Verify the STAGED copy against the manifest before anything becomes visible.
    $check = [PSCustomObject]@{ Ok = $true; Problem = $null }
    foreach ($pair in @(@('grammar', (Join-Path $stage $entry.grammar), $entry.grammar_sha256), @('words', (Join-Path $stage $entry.words), $entry.words_sha256))) {
        $actual = (Get-FileHash -LiteralPath $pair[1] -Algorithm SHA256).Hash.ToLower()
        if ($actual -ne "$($pair[2])".ToLower()) { $check = [PSCustomObject]@{ Ok = $false; Problem = "$($pair[0]) sha256 $actual does not match the manifest's $($pair[2]) -- the source is stale or from another commit" }; break }
    }
    if ($check.Ok) {
        $count = Get-SweepWordCount -Path (Join-Path $stage $entry.words)
        if ($count -ne [int]$entry.word_count) { $check = [PSCustomObject]@{ Ok = $false; Problem = "word count $count does not match the manifest's $($entry.word_count)" } }
    }
    if (-not $check.Ok) {
        Write-Host "[corpus-populate] refused, nothing written: ${Name}: $($check.Problem)" -ForegroundColor Red
        exit $script:ExitCodeMissingCorpus
    }

    $dest = Join-Path $sweepDir $Name
    $old = $null
    if (Test-Path $dest) { $old = Join-Path $sweepDir ".old-$Name-$PID"; Move-Item -LiteralPath $dest -Destination $old }
    Move-Item -LiteralPath $stage -Destination $dest
    $stage = $null
    if ($old) { Remove-Item -Recurse -Force $old }
    Write-Host "[corpus-populate] $Name -> $dest (verified)" -ForegroundColor Green
} finally {
    if ($stage -and (Test-Path $stage)) { Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue }
    $lock.Dispose()
}
