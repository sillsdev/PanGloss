<#
  .DESCRIPTION
  Covers: Get-CorpusManifest / Get-CorpusRoot / Test-CorpusPresent (rust/tools/_common.ps1) --
  the PowerShell-side mirror of pg_conformance_fixtures::corpus's Rust reader. Uses a synthetic
  manifest + synthetic corpus files under a temp directory; never reads the real
  rust/tools/corpus-manifest.json or samples/data/.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$fakeRepo = New-TestTempDir -Prefix 'pg-corpus-manifest-repo'
$toolsDir = Join-Path $fakeRepo 'rust\tools'
New-Item -ItemType Directory -Force -Path $toolsDir | Out-Null

$manifestJson = @'
{
  "schema_version": 1,
  "corpora": [
    {
      "logical_name": "synthetic",
      "purpose": "a synthetic corpus used only to exercise the manifest reader in isolation",
      "files": [
        { "path": "present.txt", "role": "corpus", "required": true },
        { "path": "absent.txt", "role": "grammar", "required": true },
        { "path": "optional.txt", "role": "extra", "required": false }
      ],
      "requiring_tests": ["synthetic-suite"]
    }
  ]
}
'@
Set-Content -Path (Join-Path $toolsDir 'corpus-manifest.json') -Value $manifestJson

$corpusRoot = New-TestTempDir -Prefix 'pg-corpus-manifest-data'
# -NoNewline avoids a host line-ending suffix, so the byte-count assertion below depends only on the string.
Set-Content -Path (Join-Path $corpusRoot 'present.txt') -Value 'hello' -NoNewline
# absent.txt and optional.txt deliberately never created.

Test-Case 'Get-CorpusManifest parses the synthetic manifest' {
    $m = Get-CorpusManifest -RepoRoot $fakeRepo
    Assert-Equal 1 $m.schema_version
    Assert-Equal 1 $m.corpora.Count
    Assert-Equal 'synthetic' $m.corpora[0].logical_name
}

Test-Case 'Test-CorpusPresent reports the missing REQUIRED file, ignoring the missing optional one' {
    $m = Get-CorpusManifest -RepoRoot $fakeRepo
    $r = Test-CorpusPresent -RepoRoot $fakeRepo -Manifest $m -CorpusRoot $corpusRoot
    Assert-False $r.Ok
    Assert-Equal 1 $r.Missing.Count
    Assert-Contains $r.Missing 'synthetic:absent.txt'
}

Test-Case 'present files are reported with a name, byte size, and a 12-char sha256 prefix' {
    $m = Get-CorpusManifest -RepoRoot $fakeRepo
    $r = Test-CorpusPresent -RepoRoot $fakeRepo -Manifest $m -CorpusRoot $corpusRoot
    $present = $r.Present | Where-Object { $_.Path -eq 'present.txt' }
    Assert-True ($null -ne $present) 'present.txt must be reported as present'
    Assert-Equal 5 $present.Bytes # "hello" is 5 bytes
    Assert-Equal 12 $present.Sha256Short.Length
}

Test-Case 'once every required file exists, Test-CorpusPresent reports Ok with an empty Missing list' {
    Set-Content -Path (Join-Path $corpusRoot 'absent.txt') -Value 'now present'
    $m = Get-CorpusManifest -RepoRoot $fakeRepo
    $r = Test-CorpusPresent -RepoRoot $fakeRepo -Manifest $m -CorpusRoot $corpusRoot
    Assert-True $r.Ok
    Assert-Equal 0 $r.Missing.Count
}

Test-Case 'PANGLOSS_CORPUS_ROOT overrides the shared default root' {
    $restore = $env:PANGLOSS_CORPUS_ROOT
    try {
        $env:PANGLOSS_CORPUS_ROOT = $corpusRoot
        $root = Get-CorpusRoot -RepoRoot $fakeRepo
        Assert-Equal $corpusRoot $root
    } finally {
        $env:PANGLOSS_CORPUS_ROOT = $restore
    }
}

Test-Case 'with no override the root is the shared cache path, never inside the repository' {
    $restore = @($env:PANGLOSS_CORPUS_ROOT, $env:XDG_CACHE_HOME)
    try {
        $env:PANGLOSS_CORPUS_ROOT = $null
        $env:XDG_CACHE_HOME = $null
        $root = Get-CorpusRoot -RepoRoot $fakeRepo
        Assert-Equal (Get-DefaultCorpusRoot) $root
        Assert-True ($root -like '*pangloss*corpus') "default root should end in pangloss/corpus: $root"
        Assert-False ($root.StartsWith($fakeRepo)) 'the shared root must not live inside the worktree'
        $env:XDG_CACHE_HOME = $corpusRoot
        if ($env:OS -ne 'Windows_NT') { Assert-Equal (Join-Path (Join-Path $corpusRoot 'pangloss') 'corpus') (Get-CorpusRoot -RepoRoot $fakeRepo) }
    } finally {
        $env:PANGLOSS_CORPUS_ROOT = $restore[0]
        $env:XDG_CACHE_HOME = $restore[1]
    }
}

Test-Case 'the populate hint names the root, the populate script and the env var' {
    $hint = Get-CorpusPopulateHint -CorpusRoot '/x/corpus'
    Assert-True $hint.Contains('/x/corpus') 'hint must mention /x/corpus'
    Assert-True $hint.Contains('corpus-populate.ps1') 'hint must mention corpus-populate.ps1'
    Assert-True $hint.Contains('PANGLOSS_CORPUS_ROOT') 'hint must mention PANGLOSS_CORPUS_ROOT'
}

Test-Case 'Test-SweepEntryPresent resolves <root>/sweep/<name>/, reports missing files, and verifies the pins' {
    $entry = [PSCustomObject]@{ name = 'syn'; grammar = 'syn.xml'; words = 'words.txt'; grammar_sha256 = $null; words_sha256 = $null; word_count = 1 }
    $r = Test-SweepEntryPresent -Entry $entry -CorpusRoot $corpusRoot
    Assert-False $r.Ok
    Assert-True $r.Problem.StartsWith('missing') $r.Problem
    $dir = Join-Path (Join-Path $corpusRoot 'sweep') 'syn'
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Set-Content -Path (Join-Path $dir 'syn.xml') -Value 'g'
    Set-Content -Path (Join-Path $dir 'words.txt') -Value 'w'
    Assert-False (Test-SweepEntryPresent -Entry $entry -CorpusRoot $corpusRoot).Ok   # no pins: never a pass
    $entry.grammar_sha256 = (Get-FileHash (Join-Path $dir 'syn.xml')).Hash.ToLower()
    $entry.words_sha256 = (Get-FileHash (Join-Path $dir 'words.txt')).Hash.ToLower()
    Assert-True (Test-SweepEntryPresent -Entry $entry -CorpusRoot $corpusRoot).Ok
}

Test-Case 'sweep.ps1 refuses a missing corpus with exit 11 and the populate command' {
    $empty = New-TestTempDir -Prefix 'pg-sweep-empty'
    $fakeBin = Join-Path $empty 'pangloss'
    Set-Content -Path $fakeBin -Value 'x'
    $out = & pwsh -NoProfile -File (Join-Path $PSScriptRoot '..\sweep.ps1') -Before $fakeBin -After $fakeBin -CorpusRoot $empty -OutDir (Join-Path $empty 'o') 2>&1 | Out-String
    Assert-Equal 11 $LASTEXITCODE
    Assert-True $out.Contains('sweep corpus missing') 'output must mention sweep corpus missing'
    Assert-True $out.Contains('corpus-populate.ps1') 'output must mention corpus-populate.ps1'
    Remove-Item -Recurse -Force $empty -ErrorAction SilentlyContinue
}

Test-Case 'the committed sweep manifest names only relative, unique entries' {
    $m = Get-SweepManifest -RepoRoot (Split-Path (Split-Path (Split-Path $PSScriptRoot -Parent) -Parent) -Parent)
    Assert-True ($m.entries.Count -gt 0)
    Assert-Equal $m.entries.Count @($m.entries | Select-Object -ExpandProperty name -Unique).Count
    foreach ($e in $m.entries) {
        Assert-True ($e.grammar_sha256 -match '^[0-9a-f]{64}$' -and $e.words_sha256 -match '^[0-9a-f]{64}$' -and [int]$e.word_count -gt 0) "entry $($e.name) needs sha256 pins and a word_count"
        if ($e.exclude_words) { Assert-Equal @($e.exclude_words).Count ([int]$e.excluded_count) }
        Assert-False ([IO.Path]::IsPathRooted($e.grammar) -or $e.grammar -like '*..*') "entry $($e.name) grammar must be relative" }
}

# --- verified corpus: synthetic stale / truncated / foreign corpora, populate atomicity and lock ---
function New-SweepFixture {
    param([string]$Words = "a`nb`nc`n", [string]$Grammar = 'grammar-v1', [int]$ExcludedCount = 1)
    $repo = New-TestTempDir -Prefix 'pg-sweep-repo'
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'rust\tools') | Out-Null
    $src = New-TestTempDir -Prefix 'pg-sweep-src'
    Set-Content -Path (Join-Path $src 'g.xml') -Value $Grammar -NoNewline
    Set-Content -Path (Join-Path $src 'w.txt') -Value $Words -NoNewline
    $gh = (Get-FileHash -LiteralPath (Join-Path $src 'g.xml') -Algorithm SHA256).Hash.ToLower()
    $wh = (Get-FileHash -LiteralPath (Join-Path $src 'w.txt') -Algorithm SHA256).Hash.ToLower()
    $m = @{ schema_version = 1; entries = @(@{ name = 'syn'; grammar = 'g.xml'; words = 'words.txt'; args = @(); grammar_sha256 = $gh; words_sha256 = $wh; word_count = 3; exclude_words = @('b'); excluded_count = $ExcludedCount }) }
    $m | ConvertTo-Json -Depth 6 | Set-Content -Path (Join-Path $repo 'rust\tools\sweep-manifest.json')
    return [PSCustomObject]@{ Repo = $repo; Src = $src; Root = (New-TestTempDir -Prefix 'pg-sweep-root') }
}
$populate = Join-Path $PSScriptRoot '..\corpus-populate.ps1'
$sweep = Join-Path $PSScriptRoot '..\sweep.ps1'

Test-Case 'populate installs a source that matches the manifest, leaves no temp directory, and the sweep resolves it' {
    $f = New-SweepFixture
    & pwsh -NoProfile -File $populate -Name syn -Grammar (Join-Path $f.Src 'g.xml') -Words (Join-Path $f.Src 'w.txt') -Root $f.Root -RepoRoot $f.Repo | Out-Null
    Assert-Equal 0 $LASTEXITCODE
    $left = @(Get-ChildItem -Force (Join-Path $f.Root 'sweep') | Where-Object { $_.Name -like '.*' })
    Assert-Equal 0 $left.Count
    $m = Get-SweepManifest -RepoRoot $f.Repo
    Assert-True (Test-SweepEntryPresent -Entry $m.entries[0] -CorpusRoot $f.Root).Ok
}

Test-Case 'populate refuses a stale source (grammar from another commit): exit 11, nothing written' {
    $f = New-SweepFixture
    Set-Content -Path (Join-Path $f.Src 'g.xml') -Value 'grammar-v2-other-commit' -NoNewline
    $out = & pwsh -NoProfile -File $populate -Name syn -Grammar (Join-Path $f.Src 'g.xml') -Words (Join-Path $f.Src 'w.txt') -Root $f.Root -RepoRoot $f.Repo 2>&1 | Out-String
    Assert-Equal 11 $LASTEXITCODE
    Assert-True $out.Contains('grammar sha256') 'must name the grammar mismatch'
    Assert-False (Test-Path (Join-Path (Join-Path $f.Root 'sweep') 'syn')) 'nothing may be installed'
    Assert-Equal 0 @(Get-ChildItem -Force (Join-Path $f.Root 'sweep') | Where-Object { $_.Name -like '.*' }).Count
}

Test-Case 'populate refuses a truncated word list: exit 11, nothing written' {
    $f = New-SweepFixture
    Set-Content -Path (Join-Path $f.Src 'w.txt') -Value "a`n" -NoNewline
    & pwsh -NoProfile -File $populate -Name syn -Grammar (Join-Path $f.Src 'g.xml') -Words (Join-Path $f.Src 'w.txt') -Root $f.Root -RepoRoot $f.Repo 2>&1 | Out-Null
    Assert-Equal 11 $LASTEXITCODE
    Assert-False (Test-Path (Join-Path (Join-Path $f.Root 'sweep') 'syn'))
}

Test-Case 'a failed populate leaves an already-installed entry untouched' {
    $f = New-SweepFixture
    & pwsh -NoProfile -File $populate -Name syn -Grammar (Join-Path $f.Src 'g.xml') -Words (Join-Path $f.Src 'w.txt') -Root $f.Root -RepoRoot $f.Repo | Out-Null
    $before = (Get-FileHash -LiteralPath (Join-Path $f.Root 'sweep\syn\words.txt')).Hash
    Set-Content -Path (Join-Path $f.Src 'w.txt') -Value "a`n" -NoNewline
    & pwsh -NoProfile -File $populate -Name syn -Grammar (Join-Path $f.Src 'g.xml') -Words (Join-Path $f.Src 'w.txt') -Root $f.Root -RepoRoot $f.Repo 2>&1 | Out-Null
    Assert-Equal 11 $LASTEXITCODE
    Assert-Equal $before (Get-FileHash -LiteralPath (Join-Path $f.Root 'sweep\syn\words.txt')).Hash
}

Test-Case 'sweep refuses an installed entry that went stale or was truncated, with exit 11 and the mismatch' {
    $f = New-SweepFixture
    & pwsh -NoProfile -File $populate -Name syn -Grammar (Join-Path $f.Src 'g.xml') -Words (Join-Path $f.Src 'w.txt') -Root $f.Root -RepoRoot $f.Repo | Out-Null
    $bin = Join-Path $f.Src 'pangloss'; Set-Content -Path $bin -Value 'x'
    $wordsFile = Join-Path $f.Root 'sweep\syn\words.txt'
    Set-Content -Path $wordsFile -Value "a`n" -NoNewline   # truncated
    $out = & pwsh -NoProfile -File $sweep -Before $bin -After $bin -CorpusRoot $f.Root -RepoRoot $f.Repo -OutDir (Join-Path $f.Src 'o') 2>&1 | Out-String
    Assert-Equal 11 $LASTEXITCODE
    Assert-True $out.Contains('words sha256 mismatch') 'truncated words must be named'
    Set-Content -Path $wordsFile -Value "a`nb`nX`n" -NoNewline   # right count, wrong bytes
    $out = & pwsh -NoProfile -File $sweep -Before $bin -After $bin -CorpusRoot $f.Root -RepoRoot $f.Repo -OutDir (Join-Path $f.Src 'o') 2>&1 | Out-String
    Assert-Equal 11 $LASTEXITCODE
    Assert-True $out.Contains('sha256 mismatch') 'stale bytes must be named'
}

Test-Case 'a matching hash with the wrong word count is refused' {
    $f = New-SweepFixture
    & pwsh -NoProfile -File $populate -Name syn -Grammar (Join-Path $f.Src 'g.xml') -Words (Join-Path $f.Src 'w.txt') -Root $f.Root -RepoRoot $f.Repo | Out-Null
    $m = Get-SweepManifest -RepoRoot $f.Repo
    $m.entries[0].word_count = 99
    $r = Test-SweepEntryPresent -Entry $m.entries[0] -CorpusRoot $f.Root
    Assert-False $r.Ok
    Assert-True $r.Problem.Contains('word count mismatch') $r.Problem
}

Test-Case 'sweep refuses when the excluded-word count differs from the manifest' {
    $f = New-SweepFixture -ExcludedCount 2
    & pwsh -NoProfile -File $populate -Name syn -Grammar (Join-Path $f.Src 'g.xml') -Words (Join-Path $f.Src 'w.txt') -Root $f.Root -RepoRoot $f.Repo | Out-Null
    $bin = Join-Path $f.Src 'pangloss'; Set-Content -Path $bin -Value 'x'
    $out = & pwsh -NoProfile -File $sweep -Before $bin -After $bin -CorpusRoot $f.Root -RepoRoot $f.Repo -OutDir (Join-Path $f.Src 'o') 2>&1 | Out-String
    Assert-Equal 11 $LASTEXITCODE
    Assert-True $out.Contains('exclude_words removed 1') 'must report the actual count'
}

Test-Case 'the populate lock is exclusive against sweeps and populates, and shared among sweeps' {
    $root = New-TestTempDir -Prefix 'pg-lock-root'
    $ex = Open-CorpusLock -CorpusRoot $root -TimeoutSeconds 2
    Assert-True ($null -ne $ex) 'exclusive lock on a free root'
    Assert-True ($null -eq (Open-CorpusLock -CorpusRoot $root -Shared -TimeoutSeconds 1)) 'a sweep must wait while a populate holds the lock'
    Assert-True ($null -eq (Open-CorpusLock -CorpusRoot $root -TimeoutSeconds 1)) 'a second populate must wait'
    $ex.Dispose()
    $s1 = Open-CorpusLock -CorpusRoot $root -Shared -TimeoutSeconds 2
    $s2 = Open-CorpusLock -CorpusRoot $root -Shared -TimeoutSeconds 2
    Assert-True (($null -ne $s1) -and ($null -ne $s2)) 'sweeps share the lock'
    Assert-True ($null -eq (Open-CorpusLock -CorpusRoot $root -TimeoutSeconds 1)) 'a populate must wait for running sweeps'
    $s1.Dispose(); $s2.Dispose()
    Remove-Item -Recurse -Force $root -ErrorAction SilentlyContinue
}

Test-Case 'sweep omits --max-words all when manifest args already include --max-words' {
    $f = New-SweepFixture
    & pwsh -NoProfile -File $populate -Name syn -Grammar (Join-Path $f.Src 'g.xml') -Words (Join-Path $f.Src 'w.txt') -Root $f.Root -RepoRoot $f.Repo | Out-Null
    $manifestPath = Join-Path $f.Repo 'rust\tools\sweep-manifest.json'
    $m = Get-Content -Raw $manifestPath | ConvertFrom-Json
    $m.entries[0].args = @('--max-words', '2')
    ConvertTo-Json -Depth 6 $m | Set-Content -LiteralPath $manifestPath
    $argLog = Join-Path $f.Src 'args.log'
    $bin = Join-Path $f.Src 'fake.ps1'
    Set-Content -LiteralPath $bin -Value @"
Add-Content -LiteralPath '$argLog' -Value (`$args -join ' ')
`$out = `$args[(`$args.IndexOf('--out')) + 1]
Set-Content -LiteralPath `$out -Value "0`ta`t1`tok`tr1`t0`n1`tb`t1`tok`tr1`t0"
exit 0
"@
    & pwsh -NoProfile -File $sweep -Before $bin -After $bin -CorpusRoot $f.Root -RepoRoot $f.Repo -OutDir (Join-Path $f.Src 'o') | Out-Null
    Assert-Equal 0 $LASTEXITCODE
    foreach ($line in Get-Content -LiteralPath $argLog) {
        Assert-Equal 1 ([regex]::Matches($line, '--max-words').Count) "duplicate --max-words: $line"
        Assert-True ($line -match '--max-words 2') "expected caller --max-words 2: $line"
    }
}

Test-Case 'compare-hermitcrab omits --max-words all when extraArgs already includes --max-words' {
    $cmp = Join-Path $PSScriptRoot '..\..\..\tools\bench\compare-hermitcrab.ps1'
    $text = Get-Content -Raw -LiteralPath $cmp
    Assert-True ($text -match '\$hasMaxWords\s*=') 'compare-hermitcrab must guard --max-words all with $hasMaxWords'
    Assert-True ($text -match '\$maxWordsArgs\s*=') 'compare-hermitcrab must pass $maxWordsArgs'
}

Remove-Item -Recurse -Force $fakeRepo -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $corpusRoot -ErrorAction SilentlyContinue

Write-TestSummary
