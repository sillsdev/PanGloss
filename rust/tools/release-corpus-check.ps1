<#
  .DESCRIPTION
  Lane-corpus sample check for a release (docs/development/releasing.md). Runs the last released
  `pangloss` (-Before) and the new build (-After) over a fixed word sample per lane grammar and
  compares readings with parse_compare.py (the same compare sweep.ps1 uses). A word that loses or
  gains a reading fails the check unless the declared-differences file lists it for that lane.

  Lane data is private. Lanes come from a local config outside the repo: -Config, else
  $env:PANGLOSS_RELEASE_CORPUS, else ~/.config/pangloss/release-corpus.toml. With no config the
  step prints "skipped: no lane config" and exits 0 (CI, other machines). Public lanes print their
  differing words; every other lane prints counts only, and its sample and outputs stay in its
  work_dir (never under the repo).

  Config (TOML subset: [lane.NAME] sections, key = "string" | true | integer):
    [lane.sme]
    grammar  = "/path/sme.fwdata"      # required
    words    = "/path/sme.words.txt"   # the fixed sample, one word per line; created from `corpus` when absent
    corpus   = "/path/sme-types.tsv"   # word<TAB>count TSV, a plain list, or a {"word": n} JSON; sample source
    count    = 500                     # sample size when `words` is created (default 500)
    seed     = 940                     # sampling seed (default 940)
    include  = "/path/a.txt,/path/b.txt"  # words always in a created sample (first column; only those found in corpus)
    args     = "--word-timeout-ms 300000"  # extra `pangloss batch` flags
    public   = true                    # print differing words (default false: counts only)
    work_dir = "/path"                 # where this lane's outputs go; required when public is false

  Declared differences (-Declared): lines `lane<TAB>word`, `#` comments and blank lines ignored.

  Exit: 0 pass or skipped, 1 undeclared differences or a failed batch, 2 bad config or arguments.

  Example:
    pwsh -File rust/tools/release-corpus-check.ps1 -Before /path/pangloss-v0.39.19 -After /path/pangloss -Declared declared.tsv
#>
[CmdletBinding()]
param(
    [string]$Before,
    [string]$After,
    [string]$Config,
    [string]$Declared,
    [string]$OutDir,
    [string[]]$Lanes,
    [switch]$DryRun
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '_common.ps1')

if (-not $Config) { $Config = if ($env:PANGLOSS_RELEASE_CORPUS) { $env:PANGLOSS_RELEASE_CORPUS } else { Join-Path $HOME '.config/pangloss/release-corpus.toml' } }
if (-not (Test-Path -LiteralPath $Config -PathType Leaf)) {
    Write-Host '[release-corpus] skipped: no lane config'
    exit 0
}

function Read-LaneConfig([string]$Path) {
    $lanes = [ordered]@{}
    $cur = $null
    foreach ($raw in Get-Content -LiteralPath $Path) {
        $line = $raw.Trim()
        if (-not $line -or $line.StartsWith('#')) { continue }
        $h = [regex]::Match($line, '^\[lane\.([A-Za-z0-9_-]+)\]$')
        if ($h.Success) { $cur = @{}; $lanes[$h.Groups[1].Value] = $cur; continue }
        $kv = [regex]::Match($line, '^([a-z_]+)\s*=\s*(?:"(?<s>[^"]*)"|(?<b>true|false)|(?<i>\d+))\s*(#.*)?$')
        if (-not $kv.Success -or $null -eq $cur) { throw "bad line in ${Path}: $line" }
        $cur[$kv.Groups[1].Value] = if ($kv.Groups['s'].Success) { $kv.Groups['s'].Value } elseif ($kv.Groups['b'].Success) { $kv.Groups['b'].Value -eq 'true' } else { [int]$kv.Groups['i'].Value }
    }
    return $lanes
}

function Get-CorpusWords([string]$Path) {
    if ($Path.EndsWith('.json')) { return @((Get-Content -LiteralPath $Path -Raw -Encoding utf8 | ConvertFrom-Json -AsHashtable).Keys) }
    return @(Get-Content -LiteralPath $Path -Encoding utf8 | ForEach-Object { ($_ -split "`t")[0].Trim() } | Where-Object { $_ })
}

function New-Sample($Lane) {
    $all = @(Get-CorpusWords $Lane.corpus | Sort-Object -Unique -CaseSensitive)
    $pool = [System.Collections.Generic.HashSet[string]]::new([string[]]$all, [System.StringComparer]::Ordinal)
    $picked = [System.Collections.Generic.List[string]]::new()
    $seen = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
    foreach ($inc in @("$($Lane.include)" -split ',' | Where-Object { $_.Trim() })) {
        foreach ($w in Get-CorpusWords $inc.Trim()) { if ($pool.Contains($w) -and $seen.Add($w)) { $picked.Add($w) } }
    }
    $count = if ($Lane.count) { [int]$Lane.count } else { 500 }
    $seed = if ($Lane.seed) { [int]$Lane.seed } else { 940 }
    $rest = @($all | Where-Object { -not $seen.Contains($_) })
    $take = [Math]::Max(0, [Math]::Min($count - $picked.Count, $rest.Count))
    if ($take -gt 0) { foreach ($w in ($rest | Get-Random -Count $take -SetSeed $seed)) { $picked.Add($w) } }
    return $picked
}

try { $cfg = Read-LaneConfig $Config } catch { Write-Host "[release-corpus] bad config: $_" -ForegroundColor Red; exit 2 }
$names = @($cfg.Keys | Where-Object { -not $Lanes -or $Lanes -contains $_ })
if ($names.Count -eq 0) { Write-Host "[release-corpus] skipped: no lane config (no lane in $Config matches)"; exit 0 }
$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
foreach ($n in $names) {
    $l = $cfg[$n]
    if (-not $l.grammar -or -not (Test-Path -LiteralPath $l.grammar)) { Write-Host "[release-corpus] lane ${n}: grammar missing" -ForegroundColor Red; exit 2 }
    if (-not $l.public -and -not $l.work_dir) { Write-Host "[release-corpus] lane ${n}: a non-public lane needs work_dir (its sample and outputs never go in the repo)" -ForegroundColor Red; exit 2 }
    if (-not $l.words -and -not $l.work_dir) { Write-Host "[release-corpus] lane ${n}: needs words or work_dir" -ForegroundColor Red; exit 2 }
    if (-not $l.words) { $l.words = Join-Path $l.work_dir "$n.words.txt" }
    if (-not (Test-Path -LiteralPath $l.words) -and -not ($l.corpus -and (Test-Path -LiteralPath $l.corpus))) { Write-Host "[release-corpus] lane ${n}: neither words nor corpus exists" -ForegroundColor Red; exit 2 }
    foreach ($p in @($l.words, $l.work_dir)) { if ($p -and (Resolve-Path -LiteralPath (Split-Path $p -Parent) -ErrorAction SilentlyContinue) -and ([IO.Path]::GetFullPath($p) + [IO.Path]::DirectorySeparatorChar).StartsWith($repoRoot.TrimEnd('/', '\') + [IO.Path]::DirectorySeparatorChar)) { Write-Host "[release-corpus] lane ${n}: $p is inside the repo; lane data must stay outside it" -ForegroundColor Red; exit 2 } }
}

$declaredSet = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
if ($Declared) {
    foreach ($d in Get-Content -LiteralPath $Declared -Encoding utf8) {
        if ($d.Trim() -and -not $d.TrimStart().StartsWith('#')) { [void]$declaredSet.Add($d.TrimEnd()) }
    }
}

foreach ($n in $names) {
    $l = $cfg[$n]
    if (-not (Test-Path -LiteralPath $l.words)) {
        if ($DryRun) { Write-Host "[release-corpus] ${n}: sample would be created at $($l.words)"; continue }
        $dir = Split-Path $l.words -Parent
        if ($dir) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
        $s = New-Sample $l
        Set-Content -LiteralPath $l.words -Value $s -Encoding utf8
        Write-Host "[release-corpus] ${n}: created fixed sample of $($s.Count) word(s)"
    }
}
if ($DryRun) {
    foreach ($n in $names) { Write-Host "[release-corpus] DRY RUN lane ${n}: public=$([bool]$cfg[$n].public) words=$(if (Test-Path -LiteralPath $cfg[$n].words) { @(Get-Content -LiteralPath $cfg[$n].words).Count } else { 'n/a' })" }
    exit 0
}
foreach ($bin in @($Before, $After)) {
    if (-not $bin -or -not (Test-Path -LiteralPath $bin -PathType Leaf)) { Write-Host "[release-corpus] binary not found: $bin" -ForegroundColor Red; exit 2 }
}

function Test-SupportsMaxWords([string]$Binary) {
    try {
        $raw = (& $Binary --describe 2>$null | Out-String)
        if ($LASTEXITCODE -ne 0 -or -not $raw.Trim()) { return $false }
        $doc = $raw | ConvertFrom-Json -ErrorAction Stop
        $batch = @($doc.commands | Where-Object { $_.name -eq 'batch' })
        if ($batch.Count -eq 0) { return $false }
        return (@($batch[0].flags | Where-Object { $_.name -eq '--max-words' }).Count -gt 0)
    } catch {
        return $false
    }
}

$supportsMaxWords = @{}
foreach ($bin in @($Before, $After)) {
    if (-not $supportsMaxWords.ContainsKey($bin)) { $supportsMaxWords[$bin] = Test-SupportsMaxWords $bin }
}

$python = if (Get-Command python3 -ErrorAction SilentlyContinue) { 'python3' } else { 'python' }
$compare = Join-Path $PSScriptRoot 'parse_compare.py'
if (-not $OutDir) { $OutDir = Join-Path ([IO.Path]::GetTempPath()) "pangloss-release-corpus-$PID" }
$undeclaredTotal = 0
$staleTotal = 0
foreach ($n in $names) {
    $l = $cfg[$n]
    $extraArgs = @("$($l.args)" -split '\s+' | Where-Object { $_ })
    $hasMaxWords = @($extraArgs | Where-Object { $_ -eq '--max-words' -or $_ -like '--max-words=*' }).Count -gt 0
    $dir = if ($l.public) { Join-Path $OutDir $n } else { Join-Path $l.work_dir 'release-corpus-run' }
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $tsv = @{}
    foreach ($side in @(@('before', $Before), @('after', $After))) {
        $out = Join-Path $dir "$($side[0]).tsv"
        $maxWordsArgs = if ($supportsMaxWords[$side[1]] -and -not $hasMaxWords) { @('--max-words', 'all') } else { @() }
        $batchArgs = @('batch', '--threads=2') + $maxWordsArgs + @('--out', $out) + $extraArgs + @($l.grammar, $l.words)
        & $side[1] @batchArgs *> (Join-Path $dir "$($side[0]).log")
        if ($LASTEXITCODE -ne 0) { Write-Host "[release-corpus] ${n}: $($side[0]) batch failed (exit $LASTEXITCODE)" -ForegroundColor Red; if (-not $l.public) { Remove-Item -LiteralPath $dir -Recurse -Force }; exit 1 }
        $tsv[$side[0]] = $out
    }
    $diffFile = Join-Path $dir 'diff.tsv'
    $text = (& $python -I $compare $tsv.after $tsv.before --multiset --diff-out $diffFile | Out-String)
    if ($LASTEXITCODE -ne 0) {
        Write-Host "[release-corpus] ${n}: parse_compare compared no word (exit $LASTEXITCODE)" -ForegroundColor Red
        $undeclaredTotal++
    }
    $c = Get-ParseCompareSummary -Text $text
    $rows = @(Get-Content -LiteralPath $diffFile -Encoding utf8 | Where-Object { $_ } | ForEach-Object { $f = $_ -split "`t"; [PSCustomObject]@{ Word = $f[0]; Lost = [int]$f[1]; Gained = [int]$f[2] } })
    $undeclared = @($rows | Where-Object { -not $declaredSet.Contains("$n`t$($_.Word)") })
    $declaredHit = $rows.Count - $undeclared.Count
    $lostN = ($undeclared | Measure-Object Lost -Sum).Sum
    $gainedN = ($undeclared | Measure-Object Gained -Sum).Sum
    Write-Host "[release-corpus] ${n}: $($c.Words) words, $($rows.Count) differ ($declaredHit declared, $($undeclared.Count) undeclared: $([int]$lostN) reading(s) lost, $([int]$gainedN) gained), $($c.Capped) capped (not compared)"
    if ($l.public) { foreach ($u in ($undeclared | Select-Object -First 50)) { Write-Host "    $($u.Word)`t-$($u.Lost) +$($u.Gained)" } }
    if ($c.OnlyOneSide -gt 0 -or $c.Words -eq 0) {
        Write-Host "[release-corpus] ${n}: $($c.OnlyOneSide) word(s) present in only one build's output (dropped by a crash or timeout), $($c.Words) compared; every sample word must be in both" -ForegroundColor Red
        $undeclaredTotal += [Math]::Max(1, $c.OnlyOneSide)
    }
    $undeclaredTotal += $undeclared.Count
    $staleTotal += @($declaredSet | Where-Object { $_.StartsWith("$n`t") }).Count - $declaredHit
    if (-not $l.public) { Remove-Item -LiteralPath $dir -Recurse -Force }
}
if ($staleTotal -gt 0) { Write-Host "[release-corpus] note: $staleTotal declared entr(ies) matched no difference" }
if ($undeclaredTotal -gt 0) {
    Write-Host "[release-corpus] FAIL: $undeclaredTotal undeclared difference(s); review them, then list the intended ones in the declared-differences file" -ForegroundColor Red
    exit 1
}
Write-Host "[release-corpus] pass: no undeclared difference across $($names.Count) lane(s)" -ForegroundColor Green
exit 0
