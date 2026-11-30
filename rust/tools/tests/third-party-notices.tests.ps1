<#
  .DESCRIPTION
  Covers rust/tools/third-party-notices.ps1: the cargo-tree line parser, licence-file discovery, and
  the committed THIRD_PARTY_NOTICES.md's required sections. Offline; the staleness diff against
  Cargo.lock is the script's own -Mode Check, run in CI.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\third-party-notices.ps1"

Test-Case 'a registry crate line parses into name, version and licence' {
    $c = ConvertFrom-CargoTreeLine -Line 'spellbook v0.4.2|MPL-2.0'
    Assert-Equal 'spellbook' $c.Name
    Assert-Equal '0.4.2' $c.Version
    Assert-Equal 'MPL-2.0' $c.License
}

Test-Case 'proc-macro and repeated markers are stripped' {
    $c = ConvertFrom-CargoTreeLine -Line 'serde_derive v1.0.228 (proc-macro)|MIT OR Apache-2.0'
    Assert-Equal '1.0.228' $c.Version
    $d = ConvertFrom-CargoTreeLine -Line 'digest v0.10.7|MIT OR Apache-2.0 (*)'
    Assert-Equal 'MIT OR Apache-2.0' $d.License
}

Test-Case 'a repeated-crate marker is stripped wherever whitespace surrounds it' {
    Assert-Equal 'MIT' (ConvertFrom-CargoTreeLine -Line "x v1.0.0|MIT (*) ").License
    Assert-Equal 'MIT' (ConvertFrom-CargoTreeLine -Line "x v1.0.0|MIT(*)").License
}

Test-Case 'ordinal sort ignores culture collation' {
    $sorted = Sort-Ordinal -Items @('ab', 'a_b', 'a-c', 'a-b') -Key { param($s) $s }
    Assert-Equal 'a-b,a-c,a_b,ab' ($sorted -join ',')
}

Test-Case 'workspace crates, which print their path, are not third party' {
    Assert-True ($null -eq (ConvertFrom-CargoTreeLine -Line 'pg-cli v0.1.0 (/home/x/rust/crates/pg-cli)|MIT'))
    Assert-True ($null -eq (ConvertFrom-CargoTreeLine -Line 'pg-cli v0.1.0 (C:\x\rust\crates\pg-cli)|MIT'))
}

Test-Case 'licence files are found by name and CRLF is normalised' {
    $dir = New-TestTempDir -Prefix 'pg-notices-crate'
    [System.IO.File]::WriteAllText((Join-Path $dir 'LICENSE-MIT'), "line one`r`nline two`r`n")
    [System.IO.File]::WriteAllText((Join-Path $dir 'README.md'), 'not a licence')
    $t = @(Get-LicenseTexts -PackageDir $dir)
    Assert-Equal 1 $t.Count
    Assert-Equal "line one`nline two`n" $t[0].Text
}

Test-Case 'the committed notices carry the MPL-2.0 source notice, its text, and a crate table' {
    $repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
    $text = Get-Content -Raw -LiteralPath (Join-Path $repoRoot 'THIRD_PARTY_NOTICES.md')
    Assert-True ($text.Contains('## Source availability (MPL-2.0)')) 'missing: ## Source availability (MPL-2.0)'
    Assert-True ($text.Contains('Mozilla Public License Version 2.0')) 'missing: Mozilla Public License Version 2.0'
    Assert-True ($text.Contains('| spellbook | 0.4.2 | MPL-2.0 |')) 'missing: | spellbook | 0.4.2 | MPL-2.0 |'
    Assert-True ($text.Contains('| foldhash |')) 'missing: | foldhash |'
    Assert-True ($text.Contains('| hashbrown |')) 'missing: | hashbrown |'
}

Write-TestSummary
