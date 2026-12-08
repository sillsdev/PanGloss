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
        Assert-False (Test-WarmStamp -Key 'k1' -Witness 'w1' -NewestInputTicks 0 -StampDir $sd) 'no stamp yet'
        Write-WarmStamp -Key 'k1' -Witness 'w1' -StampDir $sd
        Assert-True (Test-WarmStamp -Key 'k1' -Witness 'w1' -NewestInputTicks 0 -StampDir $sd)
        Assert-False (Test-WarmStamp -Key 'k2' -Witness 'w1' -NewestInputTicks 0 -StampDir $sd) 'other key'
        Assert-False (Test-WarmStamp -Key 'k1' -Witness 'w2' -NewestInputTicks 0 -StampDir $sd) 'build directory changed'
        Assert-False (Test-WarmStamp -Key $null -Witness 'w1' -NewestInputTicks 0 -StampDir $sd)
        $env:PANGLOSS_WARM = 'off'
        try {
            Assert-False (Test-WarmStamp -Key 'k1' -Witness 'w1' -NewestInputTicks 0 -StampDir $sd) 'off ignores stamps'
            Write-WarmStamp -Key 'k3' -Witness 'w1' -StampDir $sd
        } finally { $env:PANGLOSS_WARM = $null }
        Assert-False (Test-WarmStamp -Key 'k3' -Witness 'w1' -NewestInputTicks 0 -StampDir $sd) 'off wrote nothing'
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
    Assert-True ($pgScript -match '\$warmHit = Test-WarmStamp[^\r\n]*NewestInputTicks') 'lookup with the mtime guard'
    Assert-True ($pgScript -match '(?s)if \(-not \$warmHit -and (-not \$seedProducerLean -and )?\$Mode -in @\(''check''.{0,200}Invoke-RustFmt') 'fmt skipped on a hit'
    Assert-True ($pgScript -match '(?s)elseif \(-not \$warmHit -and (-not \$seedProducerLean -and )?\$Mode -in @\(''check''.{0,400}Invoke-CommentHygieneReport') 'hygiene skipped on a hit'
    Assert-True ($pgScript -match '(?s)if \(\$warmHit\) \{\s*\$freshTree = \$true\s*\$lintArgs = \$null') 'a hit stands in for the probe'
    Assert-True ($pgScript -match '(?s)Save-PgWarmStamp -ExitCodes @\(\$lintCode, \$code\)\s*Exit-ResourceSlot') 'stamped after the compile-only step passed'
    Assert-True ($pgScript -match '\$env:PANGLOSS_WARM -ne ''off''') 'escape switch'
    Assert-False ($pgScript -match 'warmHit[^\r\n]*Invoke-ManagedProcess') 'no hit-conditioned skip of the runner'
}

Test-Case 'a stamp is refused when any build input is newer than the stamp, and accepted when none is' {
    $sd = Join-Path ([IO.Path]::GetTempPath()) "pg-warm-mtime-$([guid]::NewGuid().ToString('N'))"
    try {
        Write-WarmStamp -Key 'k' -Witness 'w' -StampDir $sd
        $stampTicks = [IO.File]::GetLastWriteTimeUtc((Get-WarmStampPath -Key 'k' -StampDir $sd)).Ticks
        Assert-True (Test-WarmStamp -Key 'k' -Witness 'w' -NewestInputTicks $stampTicks -StampDir $sd) 'inputs no newer than the stamp'
        Assert-False (Test-WarmStamp -Key 'k' -Witness 'w' -NewestInputTicks ($stampTicks + 10000000) -StampDir $sd) 'an input one second newer forces the full path and its probe'
    } finally { Remove-Item -Recurse -Force $sd -ErrorAction SilentlyContinue }
}

Test-Case 'PANGLOSS_FRESH_PROBE=off disables the shortcut' {
    $sd = Join-Path ([IO.Path]::GetTempPath()) "pg-warm-probeoff-$([guid]::NewGuid().ToString('N'))"
    try {
        Write-WarmStamp -Key 'k' -Witness 'w' -StampDir $sd
        $env:PANGLOSS_FRESH_PROBE = 'off'
        try { Assert-False (Test-WarmStamp -Key 'k' -Witness 'w' -NewestInputTicks 0 -StampDir $sd) } finally { $env:PANGLOSS_FRESH_PROBE = $null }
        Assert-True ($pgScript -match "\`$env:PANGLOSS_FRESH_PROBE -ne 'off'") 'pg.ps1 makes the path ineligible too'
    } finally { Remove-Item -Recurse -Force $sd -ErrorAction SilentlyContinue }
}

Test-Case 'no stamp is written when the lint or the compile step failed' {
    $sd = Join-Path ([IO.Path]::GetTempPath()) "pg-warm-fail-$([guid]::NewGuid().ToString('N'))"
    try {
        Write-WarmStampIfPassed -Key 'lintfail' -Witness 'w' -ExitCodes @(40, 0) -StampDir $sd
        Write-WarmStampIfPassed -Key 'compilefail' -Witness 'w' -ExitCodes @(0, 101) -StampDir $sd
        Assert-False (Test-Path -LiteralPath (Get-WarmStampPath -Key 'lintfail' -StampDir $sd))
        Assert-False (Test-Path -LiteralPath (Get-WarmStampPath -Key 'compilefail' -StampDir $sd))
        Write-WarmStampIfPassed -Key 'ok' -Witness 'w' -ExitCodes @(0, 0) -StampDir $sd
        Assert-True (Test-Path -LiteralPath (Get-WarmStampPath -Key 'ok' -StampDir $sd))
    } finally { Remove-Item -Recurse -Force $sd -ErrorAction SilentlyContinue }
}

Test-Case 'the key changes with a CARGO_*, RUSTC*, RUSTDOC* or PANGLOSS_* variable, and not with the per-run ones' {
    $d = New-TempGitRepo
    try {
        $k0 = Get-WarmTreeKey -RepoRoot $d
        foreach ($name in 'CARGO_PG_WARM_TEST', 'RUSTC_PG_WARM_TEST', 'RUSTDOC_PG_WARM_TEST', 'PANGLOSS_PG_WARM_TEST') {
            [Environment]::SetEnvironmentVariable($name, '1')
            try { Assert-True ($k0 -ne (Get-WarmTreeKey -RepoRoot $d)) $name } finally { [Environment]::SetEnvironmentVariable($name, [NullString]::Value) }
        }
        foreach ($name in 'CARGO_BUILD_JOBS', 'PANGLOSS_ADMITTED') {
            $old = [Environment]::GetEnvironmentVariable($name)
            [Environment]::SetEnvironmentVariable($name, '77')
            try { Assert-Equal $k0 (Get-WarmTreeKey -RepoRoot $d) "$name varies per run" } finally { [Environment]::SetEnvironmentVariable($name, $(if ($null -eq $old) { [NullString]::Value } else { $old })) }
        }
    } finally { Remove-Item -Recurse -Force $d -ErrorAction SilentlyContinue }
}

Test-Case 'the key changes with the gitignored rust/.cargo/config.toml' {
    $d = New-TempGitRepo
    try {
        New-Item -ItemType Directory -Force (Join-Path $d 'rust/.cargo') | Out-Null
        [IO.File]::WriteAllText((Join-Path $d '.gitignore'), "rust/.cargo/`n")
        & git -C $d -c user.name=t -c user.email=t@t add -A 2>&1 | Out-Null
        & git -C $d -c user.name=t -c user.email=t@t commit -q -m ign 2>&1 | Out-Null
        $k0 = Get-WarmTreeKey -RepoRoot $d
        [IO.File]::WriteAllText((Join-Path $d 'rust/.cargo/config.toml'), "[build]`njobs = 1`n")
        $k1 = Get-WarmTreeKey -RepoRoot $d
        Assert-True ($k0 -ne $k1) 'created'
        [IO.File]::WriteAllText((Join-Path $d 'rust/.cargo/config.toml'), "[build]`njobs = 2`n")
        Assert-True ($k1 -ne (Get-WarmTreeKey -RepoRoot $d)) 'edited'
    } finally { Remove-Item -Recurse -Force $d -ErrorAction SilentlyContinue }
}

Test-Case 'the key changes with a submodule commit and with dirty content inside the submodule' {
    $sub = New-TempGitRepo
    $d = New-TempGitRepo
    try {
        & git -C $d -c protocol.file.allow=always -c user.name=t -c user.email=t@t submodule add -q $sub machine 2>&1 | Out-Null
        & git -C $d -c user.name=t -c user.email=t@t commit -q -m sub 2>&1 | Out-Null
        $k0 = Get-WarmTreeKey -RepoRoot $d
        [IO.File]::WriteAllText((Join-Path $d 'machine/src/lib.rs'), "pub fn a() { 9; }`n")
        $k1 = Get-WarmTreeKey -RepoRoot $d
        Assert-True ($k0 -ne $k1) 'dirty inside the submodule'
        [IO.File]::WriteAllText((Join-Path $d 'machine/src/lib.rs'), "pub fn a() { 8; }`n")
        Assert-True ($k1 -ne (Get-WarmTreeKey -RepoRoot $d)) 'different dirty content, same status line'
        & git -C (Join-Path $d 'machine') -c user.name=t -c user.email=t@t commit -qam next 2>&1 | Out-Null
        Assert-True ($k1 -ne (Get-WarmTreeKey -RepoRoot $d)) 'a new submodule commit'
    } finally { Remove-Item -Recurse -Force $d, $sub -ErrorAction SilentlyContinue }
}

Test-Case 'a key that cannot be computed says why and answers null' {
    $d = New-TempGitRepo
    try {
        1..301 | ForEach-Object { [IO.File]::WriteAllText((Join-Path $d "f$_.txt"), "$_") }
        $out = & { Get-WarmTreeKey -RepoRoot $d } 6>&1
        Assert-True ($null -eq @($out | Where-Object { $_ -isnot [Management.Automation.InformationRecord] })[-1] -or -not ($out | Where-Object { $_ -is [string] })) 'null result'
        Assert-True (($out | ForEach-Object { "$_" }) -join "`n" -match 'no key \(over 300 dirty paths') 'one-line reason'
    } finally { Remove-Item -Recurse -Force $d -ErrorAction SilentlyContinue }
}

Test-Case 'the newest-input scan sees a touched tracked file under rust/ that a content key cannot' {
    $d = New-TempGitRepo
    try {
        New-Item -ItemType Directory -Force (Join-Path $d 'rust') | Out-Null
        [IO.File]::WriteAllText((Join-Path $d 'rust/a.rs'), "x")
        & git -C $d -c user.name=t -c user.email=t@t add -A 2>&1 | Out-Null
        & git -C $d -c user.name=t -c user.email=t@t commit -q -m a 2>&1 | Out-Null
        [IO.File]::SetLastWriteTimeUtc((Join-Path $d 'rust/a.rs'), [DateTime]::UtcNow.AddHours(-2))
        [IO.File]::SetLastWriteTimeUtc((Join-Path $d 'src/lib.rs'), [DateTime]::UtcNow.AddHours(-2))
        $before = Get-WarmNewestInputTicks -RepoRoot $d
        $k0 = Get-WarmTreeKey -RepoRoot $d
        [IO.File]::SetLastWriteTimeUtc((Join-Path $d 'rust/a.rs'), [DateTime]::UtcNow)
        Assert-Equal $k0 (Get-WarmTreeKey -RepoRoot $d) 'same content, same key'
        Assert-True ((Get-WarmNewestInputTicks -RepoRoot $d) -gt $before) 'but a newer mtime'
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

Test-Case 'the newest-input scan sees a touched tracked file outside rust/ and in an initialized submodule' {
    $sub = New-TempGitRepo
    $d = New-TempGitRepo
    try {
        & git -C $d -c protocol.file.allow=always -c user.name=t -c user.email=t@t submodule add -q $sub machine 2>&1 | Out-Null
        & git -C $d -c user.name=t -c user.email=t@t commit -q -m sub 2>&1 | Out-Null
        $old = [DateTime]::UtcNow.AddHours(-3)
        foreach ($f in 'src/lib.rs', 'machine/src/lib.rs') { [IO.File]::SetLastWriteTimeUtc((Join-Path $d $f), $old) }
        $base = Get-WarmNewestInputTicks -RepoRoot $d
        [IO.File]::SetLastWriteTimeUtc((Join-Path $d 'src/lib.rs'), [DateTime]::UtcNow)
        $afterOuter = Get-WarmNewestInputTicks -RepoRoot $d
        Assert-True ($afterOuter -gt $base) 'outside rust/'
        [IO.File]::SetLastWriteTimeUtc((Join-Path $d 'src/lib.rs'), $old)
        [IO.File]::SetLastWriteTimeUtc((Join-Path $d 'machine/src/lib.rs'), [DateTime]::UtcNow)
        Assert-True ((Get-WarmNewestInputTicks -RepoRoot $d) -gt $base) 'inside the submodule'
    } finally { Remove-Item -Recurse -Force $d, $sub -ErrorAction SilentlyContinue }
}

Write-TestSummary
