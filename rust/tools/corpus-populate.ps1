<#
  .DESCRIPTION
  Populates the SHARED corpus root once, so every worktree reads it in place (nothing is copied or
  linked per worktree). Copies one sweep entry's grammar and word list (and a sibling
  WritingSystemStore directory, which a .fwdata grammar needs) into <root>/sweep/<Name>/.
  Root: -Root, else PANGLOSS_CORPUS_ROOT, else ~/.cache/pangloss/corpus. docs/design/shared-corpus.md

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
    [switch]$List
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '_common.ps1')

$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
if (-not $Root) { $Root = Get-CorpusRoot -RepoRoot $repoRoot }
$manifest = Get-SweepManifest -RepoRoot $repoRoot

if ($List -or -not $Name) {
    Write-Host "corpus root: $Root"
    foreach ($e in $manifest.entries) {
        $r = Test-SweepEntryPresent -Entry $e -CorpusRoot $Root
        Write-Host ("  {0,-12} {1}" -f $e.name, $(if ($r.Ok) { 'present' } else { 'MISSING' }))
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
$dest = Join-Path (Join-Path $Root 'sweep') $Name
New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item -LiteralPath $Grammar -Destination (Join-Path $dest $entry.grammar) -Force
Copy-Item -LiteralPath $Words -Destination (Join-Path $dest $entry.words) -Force
$ws = Join-Path (Split-Path $Grammar -Parent) 'WritingSystemStore'
if (Test-Path $ws -PathType Container) { Copy-Item -LiteralPath $ws -Destination $dest -Recurse -Force }
Write-Host "[corpus-populate] $Name -> $dest" -ForegroundColor Green
