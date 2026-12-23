<#
  .DESCRIPTION
  The rust/tools/fixtures readers that pg.ps1 -Affected selects are the crates that name that directory.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\test-data-ownership.ps1" -DefineOnly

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
