<#
  .DESCRIPTION
  Test-DoctestsCannotMatch: a filtered test run skips the doctest step only when no doctest name can match the filter.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

Test-Case 'doctests are provably absent only for an identifier in no library path and in no library file that has a code fence' {
    $d = Join-Path ([IO.Path]::GetTempPath()) "pg-warm-doc-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Force (Join-Path $d 'src'), (Join-Path $d 'tests') | Out-Null
    $fence = '```'
    try {
        [IO.File]::WriteAllText((Join-Path $d 'src/lib.rs'), "/// $fence`n/// run()`n/// $fence`npub fn run() {}`n")
        [IO.File]::WriteAllText((Join-Path $d 'src/other_thing.rs'), "fn t() {}`n")
        [IO.File]::WriteAllText((Join-Path $d 'src/unit.rs'), "#[test] fn only_a_unit_test() {}`n")
        [IO.File]::WriteAllText((Join-Path $d 'tests/it.rs'), "#[test] fn in_tests_dir() { run(); }`n")
        Assert-True (Test-DoctestsCannotMatch -Filter 'never_mentioned_name' -CrateDir $d)
        Assert-True (Test-DoctestsCannotMatch -Filter 'only_a_unit_test' -CrateDir $d) 'a fence-free file holds no doctest'
        Assert-True (Test-DoctestsCannotMatch -Filter 'in_tests_dir' -CrateDir $d) 'tests/ holds no doctests'
        Assert-False (Test-DoctestsCannotMatch -Filter 'run' -CrateDir $d) 'in a file with a fence'
        Assert-False (Test-DoctestsCannotMatch -Filter 'other_thing' -CrateDir $d) 'in a path'
        Assert-False (Test-DoctestsCannotMatch -Filter 'RUN' -CrateDir $d) 'case-insensitively'
        Assert-False (Test-DoctestsCannotMatch -Filter 'a b' -CrateDir $d) 'not an identifier'
        Assert-False (Test-DoctestsCannotMatch -Filter '' -CrateDir $d) 'no filter'
        Assert-False (Test-DoctestsCannotMatch -Filter 'never_mentioned_name' -CrateDir (Join-Path $d 'missing')) 'missing dir'
        $env:PANGLOSS_DOCTEST_SKIP = 'off'
        try { Assert-False (Test-DoctestsCannotMatch -Filter 'never_mentioned_name' -CrateDir $d) 'escape switch' } finally { $env:PANGLOSS_DOCTEST_SKIP = $null }
    } finally { Remove-Item -Recurse -Force $d -ErrorAction SilentlyContinue }
}

Test-Case 'the doctest skip refuses line/rs/src, included docs, macro_rules with fences and files with fences' {
    $d = Join-Path ([IO.Path]::GetTempPath()) "pg-warm-doc2-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Force (Join-Path $d 'src') | Out-Null
    $fence = '```'
    try {
        [IO.File]::WriteAllText((Join-Path $d 'src/inc.rs'), "#[doc = include_str!(`"x.md`")]`npub fn included_item() {}`n")
        [IO.File]::WriteAllText((Join-Path $d 'src/mac.rs'), "macro_rules! m { () => {} }`n/// $fence`nfn z() {}`n")
        [IO.File]::WriteAllText((Join-Path $d 'src/plain.rs'), "fn plain_unit_test() {}`n")
        foreach ($f in 'line', 'rs', 'src', 'lib', 'li', 'crates') { Assert-False (Test-DoctestsCannotMatch -Filter $f -CrateDir $d) $f }
        $named = Join-Path $d 'zzcrate_name'
        New-Item -ItemType Directory -Force (Join-Path $named 'src') | Out-Null
        [IO.File]::WriteAllText((Join-Path $named 'src/plain.rs'), "fn q() {}`n")
        Assert-False (Test-DoctestsCannotMatch -Filter 'zzcrate_name' -CrateDir $named) 'a workspace-relative crates/<package>/ path'
        Assert-True (Test-DoctestsCannotMatch -Filter 'other_ident' -CrateDir $named) 'control: unrelated identifier in a fence-free crate'
        Assert-False (Test-DoctestsCannotMatch -Filter 'included_item' -CrateDir $d) 'included docs'
        Assert-False (Test-DoctestsCannotMatch -Filter 'plain_unit_test' -CrateDir $d) 'a macro_rules plus fence file anywhere blocks the skip'
    } finally { Remove-Item -Recurse -Force $d -ErrorAction SilentlyContinue }
}

Write-TestSummary
