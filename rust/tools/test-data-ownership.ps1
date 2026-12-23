<#
  .DESCRIPTION
  Test-selection guard: fails (exit 1) when a crate that names rust/tools/fixtures is missing from FixtureReaders
  (_common.ps1), the map pg.ps1 -Affected selects from when a fixture there changes. Runs in the lint job of rust-gates.yml.
#>
[CmdletBinding()]
param([switch]$DefineOnly)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\_common.ps1"

function Test-FixturesDirRead {
    <# .DESCRIPTION True when source text names rust/tools/fixtures as one literal (either separator, with or without a trailing slash) or as .join("tools").join("fixtures"). #>
    param([string]$Text)
    $flat = $Text.Replace('\\', '/').Replace('\', '/')
    ($flat -match 'tools/fixtures') -or ($flat -match 'join\(\s*"tools"\s*\)\s*\.join\(\s*"fixtures"')
}

if ($DefineOnly) { return }
$rust = (Resolve-Path "$PSScriptRoot\..").Path
$entry = [regex]::Match((Get-Content -Raw (Join-Path $PSScriptRoot '_common.ps1')), "'rust/tools/fixtures/'\s*=\s*@\(([^)]*)\)").Groups[1].Value
$mapped = @([regex]::Matches($entry, "'([^']+)'") | ForEach-Object { $_.Groups[1].Value })
$fixtureReaders = @(Get-ChildItem -Path (Join-Path $rust 'crates') -Recurse -Filter '*.rs' -File |
    Where-Object { $_.FullName -notmatch '[\\/]target[\\/]' -and (Test-FixturesDirRead -Text ([IO.File]::ReadAllText($_.FullName))) } |
    ForEach-Object { ($_.FullName.Substring((Join-Path $rust 'crates').Length).TrimStart('\', '/') -split '[\\/]')[0] } | Sort-Object -Unique)
$unmapped = @($fixtureReaders | Where-Object { $mapped -notcontains $_ })
if ($fixtureReaders.Count -eq 0) { Write-Error 'test-data-ownership: found no reader of rust/tools/fixtures; the scan is broken'; exit 2 }
if ($unmapped.Count -gt 0) {
    Write-Host "test-data-ownership: $($unmapped -join ', ') read rust/tools/fixtures but FixtureReaders in rust/tools/_common.ps1 omits them, so pg.ps1 -Affected skips them when a fixture changes"
    exit 1
}
Write-Host "test-data-ownership: $($fixtureReaders.Count) rust/tools/fixtures readers, all mapped"
