<#
  .DESCRIPTION
  Covers the warm no-op path (rust/tools/_warm.ps1): the tree key, the stamp and its build-directory witness,
  the doctest skip proof, the escape switches, and how pg.ps1 wires them.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_warm.ps1"

$pgScript = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\pg.ps1')

function New-TempGitRepo {
    $d = Join-Path ([IO.Path]::GetTempPath()) "pg-warm-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Force (Join-Path $d 'src') | Out-Null
    [IO.File]::WriteAllText((Join-Path $d 'src/lib.rs'), "pub fn a() {}`n")
    & git -C $d init -q 2>&1 | Out-Null
    & git -C $d -c user.name=t -c user.email=t@t add -A 2>&1 | Out-Null
    & git -C $d -c user.name=t -c user.email=t@t commit -q -m init 2>&1 | Out-Null
    $d
}

Test-Case 'the tree key is stable, and changes with dirty content, untracked files, parts and deletions' {
    $d = New-TempGitRepo
    try {
        $k0 = Get-WarmTreeKey -RepoRoot $d -Parts @('a')
        Assert-True ($k0 -match '^[0-9a-f]{64}$')
        Assert-Equal $k0 (Get-WarmTreeKey -RepoRoot $d -Parts @('a'))
        Assert-True ($k0 -ne (Get-WarmTreeKey -RepoRoot $d -Parts @('b'))) 'a different part'
        [IO.File]::WriteAllText((Join-Path $d 'src/lib.rs'), "pub fn a() { 1; }`n")
        $k1 = Get-WarmTreeKey -RepoRoot $d -Parts @('a')
        Assert-True ($k1 -ne $k0) 'dirty content'
        [IO.File]::WriteAllText((Join-Path $d 'src/lib.rs'), "pub fn a() { 2; }`n")
        Assert-True ($k1 -ne (Get-WarmTreeKey -RepoRoot $d -Parts @('a'))) 'same status line, different content'
        [IO.File]::WriteAllText((Join-Path $d 'new.rs'), 'x')
        $k2 = Get-WarmTreeKey -RepoRoot $d -Parts @('a')
        [IO.File]::WriteAllText((Join-Path $d 'new.rs'), 'y')
        Assert-True ($k2 -ne (Get-WarmTreeKey -RepoRoot $d -Parts @('a'))) 'untracked content'
        Remove-Item (Join-Path $d 'src/lib.rs')
        Assert-True ($k2 -ne (Get-WarmTreeKey -RepoRoot $d -Parts @('a'))) 'deletion'
    } finally { Remove-Item -Recurse -Force $d -ErrorAction SilentlyContinue }
}

Test-Case 'a non-git directory has no key' {
    $d = Join-Path ([IO.Path]::GetTempPath()) "pg-warm-nogit-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Force $d | Out-Null
    try { Assert-True ($null -eq (Get-WarmTreeKey -RepoRoot $d)) } finally { Remove-Item -Recurse -Force $d }
}

Test-Case 'a stamp hits only on the exact key and an unchanged witness; PANGLOSS_WARM=off never hits or writes' {
    $sd = Join-Path ([IO.Path]::GetTempPath()) "pg-warm-stamps-$([guid]::NewGuid().ToString('N'))"
    try {
        Assert-False (Test-WarmStamp -Key 'k1' -Witness 'w1' -StampDir $sd) 'no stamp yet'
        Write-WarmStamp -Key 'k1' -Witness 'w1' -StampDir $sd
        Assert-True (Test-WarmStamp -Key 'k1' -Witness 'w1' -StampDir $sd)
        Assert-False (Test-WarmStamp -Key 'k2' -Witness 'w1' -StampDir $sd) 'other key'
        Assert-False (Test-WarmStamp -Key 'k1' -Witness 'w2' -StampDir $sd) 'build directory changed'
        Assert-False (Test-WarmStamp -Key $null -Witness 'w1' -StampDir $sd)
        $env:PANGLOSS_WARM = 'off'
        try {
            Assert-False (Test-WarmStamp -Key 'k1' -Witness 'w1' -StampDir $sd) 'off ignores stamps'
            Write-WarmStamp -Key 'k3' -Witness 'w1' -StampDir $sd
        } finally { $env:PANGLOSS_WARM = $null }
        Assert-False (Test-WarmStamp -Key 'k3' -Witness 'w1' -StampDir $sd) 'off wrote nothing'
    } finally { Remove-Item -Recurse -Force $sd -ErrorAction SilentlyContinue }
}

Test-Case 'the stamp directory keeps only the 64 newest stamps' {
    $sd = Join-Path ([IO.Path]::GetTempPath()) "pg-warm-cap-$([guid]::NewGuid().ToString('N'))"
    try {
        1..70 | ForEach-Object { Write-WarmStamp -Key "k$_" -Witness 'w' -StampDir $sd }
        Assert-True (@(Get-ChildItem -LiteralPath $sd -File).Count -le 64)
    } finally { Remove-Item -Recurse -Force $sd -ErrorAction SilentlyContinue }
}

Test-Case 'the witness changes when the profile deps directory gains a file, and is null when absent' {
    $t = Join-Path ([IO.Path]::GetTempPath()) "pg-warm-target-$([guid]::NewGuid().ToString('N'))"
    try {
        Assert-True ($null -eq (Get-WarmWitness -TargetDir $t -Profile 'p'))
        New-Item -ItemType Directory -Force (Join-Path $t 'p/deps'), (Join-Path $t 'p/.fingerprint') | Out-Null
        $w0 = Get-WarmWitness -TargetDir $t -Profile 'p'
        Assert-True ([bool]$w0)
        [IO.Directory]::SetLastWriteTimeUtc((Join-Path $t 'p/deps'), [DateTime]::UtcNow.AddMinutes(-5))
        $w1 = Get-WarmWitness -TargetDir $t -Profile 'p'
        New-Item -ItemType File (Join-Path $t 'p/deps/x.o') | Out-Null
        Assert-True ($w1 -ne (Get-WarmWitness -TargetDir $t -Profile 'p')) 'a new artifact changes it'
    } finally { Remove-Item -Recurse -Force $t -ErrorAction SilentlyContinue }
}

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

Test-Case 'pg.ps1 wires the warm path: skips fmt, hygiene, probe and lint on a hit, stamps after the gates, never skips the runner' {
    Assert-True ($pgScript -match '\$warmHit = Test-WarmStamp') 'lookup'
    Assert-True ($pgScript -match '(?s)if \(-not \$warmHit -and \$Mode -in @\(''check''.{0,200}Invoke-RustFmt') 'fmt skipped on a hit'
    Assert-True ($pgScript -match '(?s)elseif \(-not \$warmHit -and \$Mode -in @\(''check''.{0,200}Invoke-CommentHygieneReport') 'hygiene skipped on a hit'
    Assert-True ($pgScript -match '(?s)if \(\$warmHit\) \{\s*\$freshTree = \$true\s*\$lintArgs = \$null') 'a hit stands in for the probe'
    Assert-True ($pgScript -match '(?s)Save-PgWarmStamp\s*Exit-ResourceSlot') 'stamped after the compile-only step passed'
    Assert-True ($pgScript -match '\$env:PANGLOSS_WARM -ne ''off''') 'escape switch'
    Assert-False ($pgScript -match 'warmHit[^\r\n]*Invoke-ManagedProcess') 'no hit-conditioned skip of the runner'
}

Write-TestSummary
