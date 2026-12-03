<#
  .DESCRIPTION
  Test-selection soundness guard. A crate's tests and sources may name a path inside another crate's
  directory only when the crate that owns the path is one it depends on (directly, transitively or as a
  dev-dependency). Selection by crate graph (pg.ps1 -Affected, preland's focused tests, PR path filters)
  runs the owner's reverse dependencies when the owner changes, so those reads are always re-tested. A
  read against the graph (pg-parse reading a pg-cli file) is skipped when only the owner changes, so it
  fails here: move the file to the reader, or to a crate both depend on. Paths outside every crate
  (rust/tools/fixtures, samples, docs, conformance-staging) are not crate reads; preland maps them in
  PrelandFixtureReaders and the guard script checks that map for rust/tools/fixtures.

  Static scan of string literals (include_str!, joins, format! templates): `<crate>/` as a path segment.
  A path assembled at run time from a bare variable is invisible to it.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"
. "$PSScriptRoot\..\test-data-ownership.ps1" -DefineOnly

$rust = (Resolve-Path "$PSScriptRoot\..\..").Path
$repo = (Resolve-Path "$rust\..").Path

$fakePkgs = @(
    [PSCustomObject]@{ Name = 'pg-low'; Dir = 'rust/crates/pg-low'; Deps = @() },
    [PSCustomObject]@{ Name = 'pg-high'; Dir = 'rust/crates/pg-high'; Deps = @('pg-low') }
)
$fakeFiles = { param($p) @("$($p.Name)/a.rs") }

Test-Case 'a read of a dependency is allowed and a read against the graph is reported with file and line' {
    $lines = @{
        'pg-high/a.rs' = @('// "../pg-low/ignored/in-comment"', 'let a = "../pg-low/tests/data/x.xml";')
        'pg-low/a.rs'  = @('let ok = 1;', 'let b = include_str!("../../pg-high/tests/data/y.xml");', 'let c = "pg-high";')
    }
    $reads = @(Get-CrateDataReads -Packages $fakePkgs -ListFiles $fakeFiles -ReadLines { param($f) $lines[$f] })
    Assert-Equal 2 $reads.Count 'one literal per crate; comments and bare crate names are not reads'
    $bad = @(Get-AgainstGraphReads -Packages $fakePkgs -Reads $reads)
    Assert-Equal 1 $bad.Count 'only the pg-low -> pg-high read runs against the graph'
    Assert-Equal 'pg-low' $bad[0].Reader
    Assert-Equal 'pg-high' $bad[0].Owner
    Assert-Equal 2 $bad[0].Line
}

Test-Case 'format templates and repo-root joins naming another crate are reads' {
    $lines = @{ 'pg-low/a.rs' = @('format!("{}/../pg-high/tests/data/{name}", dir)', 'root.join("rust/crates/pg-high/src/x.rs")'); 'pg-high/a.rs' = @() }
    $reads = @(Get-CrateDataReads -Packages $fakePkgs -ListFiles $fakeFiles -ReadLines { param($f) $lines[$f] })
    Assert-Equal 2 @(Get-AgainstGraphReads -Packages $fakePkgs -Reads $reads).Count
}

function Get-FakeReads {
    param([string[]]$HighLines, [string[]]$LowLines = @())
    $lines = @{ 'pg-high/a.rs' = $HighLines; 'pg-low/a.rs' = $LowLines }
    @(Get-CrateDataReads -Packages $fakePkgs -ListFiles $fakeFiles -ReadLines { param($f) $lines[$f] })
}

Test-Case 'a directory literal without a trailing slash is a read' {
    Assert-Equal 1 (Get-FakeReads -LowLines @('let d = "../pg-high";')).Count
}

Test-Case 'a backslash path is a read' {
    Assert-Equal 1 (Get-FakeReads -LowLines @('let d = "..\\pg-high\\tests\\data";')).Count
    Assert-Equal 1 (Get-FakeReads -LowLines @('let d = r"..\pg-high\tests";')).Count
}

Test-Case 'a bare crate name in a join chain is a read when the file anchors on the crate root' {
    $chain = @('let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));', 'let d = root.join("..").join("pg-high").join("tests");')
    Assert-Equal 1 (Get-FakeReads -LowLines $chain).Count
    Assert-Equal 0 (Get-FakeReads -LowLines @('let names = ["pg-high"];')).Count 'a crate-name list is not a read'
    Assert-Equal 0 (Get-FakeReads -LowLines @('let tmp = dir.join("pg-high").join("tests");')).Count 'a synthetic temp tree is not a read'
}

Test-Case 'a block comment line is skipped' {
    Assert-Equal 0 (Get-FakeReads -LowLines @('/* "../pg-high/x" */', ' * "../pg-high/y"')).Count
}

Test-Case 'rust/tools/fixtures is recognised in every spelling' {
    Assert-True (Test-FixturesDirRead -Text 'include_str!("../../../tools/fixtures/a.xml")')
    Assert-True (Test-FixturesDirRead -Text 'Path::new("rust/tools/fixtures")')
    Assert-True (Test-FixturesDirRead -Text 'p.join("tools\\fixtures\\a.xml")')
    Assert-True (Test-FixturesDirRead -Text ('root.join("tools")' + "`n" + '    .join("fixtures")')) 
    Assert-False (Test-FixturesDirRead -Text 'let x = "tools/other";')
}

Test-Case 'the guard script passes on the workspace' {
    $out = & pwsh -NoProfile -File (Join-Path (Join-Path $PSScriptRoot '..') 'test-data-ownership.ps1') 2>&1 | Out-String
    Assert-Equal 0 $LASTEXITCODE $out
}

Write-TestSummary
