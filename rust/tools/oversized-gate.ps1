<#
  .DESCRIPTION
  Line-count ratchet (#975). Product Rust source over 1,500 lines or test Rust files over 3,000 lines are
  oversized. Every oversized file is listed in oversized-files.txt as `path<TAB>max_lines` (path relative to
  the repository root, `/` separators). The gate fails when
    (a) a listed file grew past its recorded count,
    (b) an unlisted file crosses its limit,
    (c) a listed file is no longer oversized, or was deleted: remove its line,
    (d) a listed file shrank but is still oversized: lower the recorded count.
  So the list only shrinks. A test file is one under a tests/, benches/, examples/ or test-support/ directory,
  or named tests.rs, *_test.rs or *_tests.rs; every other .rs under rust/ is product.
  Exit 0 clean, 1 violations.
#>
param(
    [string]$RepoRoot = (Join-Path $PSScriptRoot '..\..'),
    [string]$ListPath = (Join-Path $PSScriptRoot 'oversized-files.txt')
)
$ErrorActionPreference = 'Stop'

$productLimit = 1500
$testLimit = 3000

function Get-OversizeLimit([string]$Path) {
    if ($Path -match '/(tests|benches|examples|test-support)/' -or $Path -match '(^|/)tests\.rs$' -or $Path -match '_tests?\.rs$') { return $testLimit }
    return $productLimit
}

function Get-LineCount([string]$FullPath) {
    $text = [System.IO.File]::ReadAllText($FullPath)
    return $text.Split("`n").Count - 1
}

$root = (Resolve-Path -LiteralPath $RepoRoot).Path
$problems = New-Object System.Collections.Generic.List[string]

$listed = @{}
foreach ($line in (Get-Content -LiteralPath $ListPath)) {
    if ($line -match '^\s*#' -or $line.Trim() -eq '') { continue }
    $cols = $line.Split("`t")
    if ($cols.Count -ne 2 -or $cols[1] -notmatch '^\d+$') {
        $problems.Add("oversized gate: malformed line in the allowlist (want path<TAB>max_lines): '$line'")
        continue
    }
    if ($listed.ContainsKey($cols[0])) { $problems.Add("oversized gate: $($cols[0]) is listed twice"); continue }
    $listed[$cols[0]] = [int]$cols[1]
}

$counts = @{}
$rustDir = Join-Path $root 'rust'
foreach ($f in (Get-ChildItem -LiteralPath $rustDir -Recurse -File -Filter '*.rs')) {
    $rel = $f.FullName.Substring($root.Length).TrimStart('\', '/').Replace('\', '/')
    if ($rel -match '(^|/)(target|node_modules)/') { continue }
    $limit = Get-OversizeLimit $rel
    $n = Get-LineCount $f.FullName
    if ($n -gt $limit -or $listed.ContainsKey($rel)) { $counts[$rel] = $n }
}

$fix = 'split it by concept (#975)'
foreach ($rel in ($counts.Keys | Sort-Object)) {
    $n = $counts[$rel]
    $limit = Get-OversizeLimit $rel
    if (-not $listed.ContainsKey($rel)) {
        $problems.Add("oversized gate: $rel has $n lines, over the $limit limit, and is not in rust/tools/oversized-files.txt; $fix.")
        continue
    }
    $max = $listed[$rel]
    if ($n -gt $max) {
        $problems.Add("oversized gate: $rel grew to $n lines (recorded $max, limit $limit); a listed file may not grow; $fix.")
    } elseif ($n -le $limit) {
        $problems.Add("oversized gate: $rel is down to $n lines, within the $limit limit; remove its line from rust/tools/oversized-files.txt.")
    } elseif ($n -lt $max) {
        $problems.Add("oversized gate: $rel shrank to $n lines (recorded $max, limit $limit); lower the recorded count to $n in rust/tools/oversized-files.txt.")
    }
}
foreach ($rel in ($listed.Keys | Sort-Object)) {
    if (-not $counts.ContainsKey($rel)) {
        $problems.Add("oversized gate: $rel is listed in rust/tools/oversized-files.txt but does not exist; remove its line.")
    }
}

if ($problems.Count -gt 0) {
    foreach ($p in $problems) { Write-Host $p -ForegroundColor Red }
    exit 1
}
Write-Host "oversized gate: clean ($($listed.Count) oversized files listed)."
exit 0
