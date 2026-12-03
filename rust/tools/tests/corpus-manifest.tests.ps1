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

Test-Case 'Test-SweepEntryPresent resolves <root>/sweep/<name>/ and reports missing files' {
    $entry = [PSCustomObject]@{ name = 'syn'; grammar = 'syn.xml'; words = 'words.txt' }
    Assert-False (Test-SweepEntryPresent -Entry $entry -CorpusRoot $corpusRoot).Ok
    $dir = Join-Path (Join-Path $corpusRoot 'sweep') 'syn'
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Set-Content -Path (Join-Path $dir 'syn.xml') -Value 'g'
    Set-Content -Path (Join-Path $dir 'words.txt') -Value 'w'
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
    foreach ($e in $m.entries) { Assert-False ([IO.Path]::IsPathRooted($e.grammar) -or $e.grammar -like '*..*') "entry $($e.name) grammar must be relative" }
}

Remove-Item -Recurse -Force $fakeRepo -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $corpusRoot -ErrorAction SilentlyContinue

Write-TestSummary
