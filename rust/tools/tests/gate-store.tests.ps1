<#
  .DESCRIPTION
  Covers the cross-worktree gate store in rust/tools/_warm.ps1 (Get-WarmContentKey, Get-GateId, Test-GateVerdict,
  Add-GateVerdict) and its wiring in pg.ps1. A worktree whose exact content, environment and toolchain already passed
  rustfmt, comment hygiene or a clippy command skips that gate. The store must never replay anything but a pass, and any
  content, argument or environment change must miss. Every test uses a temp repository and a temp store; the real store
  is untouched. The content key itself is also covered by warm-noop.tests.ps1.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_warm.ps1"

$pgScript = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\pg.ps1')
$script:Git = @('-c', 'user.email=test@example.com', '-c', 'user.name=test')

function New-GateRepo {
    $root = New-TestTempDir -Prefix 'pg-gate-repo'
    git -C $root init -q -b main | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $root 'rust/src') | Out-Null
    Set-Content -Path (Join-Path $root 'rust/src/lib.rs') -Value 'pub fn a() {}'
    Set-Content -Path (Join-Path $root '.gitignore') -Value "target/`n"
    git -C $root add -A | Out-Null
    git -C $root @script:Git commit -q -m one | Out-Null
    return $root
}

Test-Case 'two checkouts of the same content share a content key; edits, ignored files and the environment decide it' -LinuxOnly 'the key shells out to git and cargo on Linux' {
    $root = New-GateRepo
    $clone = New-TestTempDir -Prefix 'pg-gate-clone'
    Remove-Item -LiteralPath $clone -Recurse -Force
    git clone -q $root $clone | Out-Null
    $base = Get-WarmContentKey -RepoRoot $root
    Assert-True ($base -match '^[0-9a-f]{64}$') "key: $base"
    Assert-Equal $base (Get-WarmContentKey -RepoRoot $clone) 'the path is not part of the key'
    Set-Content -Path (Join-Path $root 'rust/src/lib.rs') -Value 'pub fn b() {}'
    Assert-True ((Get-WarmContentKey -RepoRoot $root) -ne $base) 'a tracked edit misses'
    Set-Content -Path (Join-Path $root 'rust/src/lib.rs') -Value 'pub fn a() {}'
    Assert-Equal $base (Get-WarmContentKey -RepoRoot $root) 'reverting restores it'
    New-Item -ItemType Directory -Force -Path (Join-Path $root 'rust/target') | Out-Null
    Set-Content -Path (Join-Path $root 'rust/target/junk') -Value 'x'
    Assert-Equal $base (Get-WarmContentKey -RepoRoot $root) 'an ignored build output does not change it'
    $env:RUSTFLAGS = '-C target-cpu=native'
    try { Assert-True ((Get-WarmContentKey -RepoRoot $root) -ne $base) 'RUSTFLAGS miss' } finally { $env:RUSTFLAGS = $null }
    $env:PANGLOSS_LINT_CACHE = 'off'
    try { Assert-Equal $base (Get-WarmContentKey -RepoRoot $root) 'the switch itself is not part of the key' } finally { $env:PANGLOSS_LINT_CACHE = $null }
}

Test-Case 'an unreadable repository gives no key, never a shared one' {
    $notRepo = New-TestTempDir -Prefix 'pg-gate-norepo'
    Assert-True ($null -eq (Get-WarmContentKey -RepoRoot $notRepo -RustRoot $notRepo 6>$null))
}

Test-Case 'a toolchain that cannot answer gives no key' -LinuxOnly 'uses a fake rustc on PATH' {
    $root = New-GateRepo
    $bin = New-TestTempDir -Prefix 'pg-gate-bin'
    Set-Content -Path (Join-Path $bin 'rustc') -Value "#!/bin/sh`nexit 1"
    chmod +x (Join-Path $bin 'rustc')
    $oldPath = $env:PATH
    $env:PATH = "$bin$([IO.Path]::PathSeparator)$oldPath"
    try { Assert-True ($null -eq (Get-WarmContentKey -RepoRoot $root -RustRoot (Join-Path $root 'rust') 6>$null)) } finally { $env:PATH = $oldPath }
}

Test-Case 'a verdict is per gate and per command, misses before a pass, and the store keeps only the newest entries' {
    $dir = New-TestTempDir -Prefix 'pg-gate-store'
    $k = 'a' * 64
    $clippyA = Get-GateId -Gate clippy -Detail 'clippy --all-targets -- -D warnings'
    $clippyB = Get-GateId -Gate clippy -Detail 'clippy -p x -- -D warnings'
    Assert-True ($clippyA -ne $clippyB) 'a different command is a different gate'
    Assert-False (Test-GateVerdict -ContentKey $k -GateId $clippyA -Dir $dir) 'empty store misses'
    Add-GateVerdict -ContentKey $k -GateId $clippyA -Dir $dir
    Assert-True (Test-GateVerdict -ContentKey $k -GateId $clippyA -Dir $dir)
    Assert-False (Test-GateVerdict -ContentKey $k -GateId $clippyB -Dir $dir) 'another command misses'
    Assert-False (Test-GateVerdict -ContentKey $k -GateId (Get-GateId -Gate fmt) -Dir $dir) 'a clippy pass is no fmt pass'
    Assert-False (Test-GateVerdict -ContentKey ('b' * 64) -GateId $clippyA -Dir $dir) 'another tree misses'
    Assert-False (Test-GateVerdict -ContentKey $null -GateId $clippyA -Dir $dir) 'no key never hits'
    foreach ($i in 1..5) { Add-GateVerdict -ContentKey ("$i" * 64) -GateId 'hygiene' -Dir $dir -Keep 3; Start-Sleep -Milliseconds 20 }
    Assert-Equal 3 @(Get-ChildItem -LiteralPath $dir -File).Count 'capped at Keep'
    Assert-False (Test-GateVerdict -ContentKey $k -GateId $clippyA -Dir $dir) 'the oldest was evicted'
    Assert-True (Test-GateVerdict -ContentKey ('5' * 64) -GateId 'hygiene' -Dir $dir) 'the newest stays'
}

Test-Case 'a killed run temp file older than an hour is evicted, a fresh one is not' {
    $dir = New-TestTempDir -Prefix 'pg-gate-tmp'
    $old = Join-Path $dir ".$('e' * 64).fmt.123"
    $new = Join-Path $dir ".$('f' * 64).fmt.456"
    Set-Content -Path $old -Value x; Set-Content -Path $new -Value x
    (Get-Item -Force -LiteralPath $old).LastWriteTimeUtc = [DateTime]::UtcNow.AddHours(-2)
    Add-GateVerdict -ContentKey ('a' * 64) -GateId 'fmt' -Dir $dir
    Assert-False (Test-Path -LiteralPath $old) 'stale temp removed'
    Assert-True (Test-Path -LiteralPath $new) 'recent temp kept'
}

Test-Case 'PANGLOSS_LINT_CACHE=off neither reads nor writes the store' {
    $dir = New-TestTempDir -Prefix 'pg-gate-off'
    $k = 'c' * 64
    Add-GateVerdict -ContentKey $k -GateId 'fmt' -Dir $dir
    $env:PANGLOSS_LINT_CACHE = 'off'
    try {
        Assert-False (Test-GateVerdict -ContentKey $k -GateId 'fmt' -Dir $dir) 'off never hits'
        Add-GateVerdict -ContentKey ('d' * 64) -GateId 'fmt' -Dir $dir
    } finally { $env:PANGLOSS_LINT_CACHE = $null }
    Assert-False (Test-Path -LiteralPath (Join-Path $dir ('d' * 64 + '.fmt'))) 'off never writes'
}

Test-Case 'pg.ps1 records each gate only after it passed and consults the store for fmt, hygiene and clippy' {
    Assert-True ($pgScript -match '\$lintCode = Invoke-ManagedProcess @lintInvoke\s+if \(\$lintCode -eq 0 -and \$lintGate\) \{ Save-GateVerdict') 'clippy recorded only on exit 0'
    Assert-True ($pgScript -match '(?s)Invoke-CommentHygieneReport -ToolRoot \$PSScriptRoot\)\) \{.*?\} else \{\s+Save-GateVerdict[^\n]*hygiene') 'hygiene recorded only when clean'
    Assert-True ($pgScript -match "'Clean' \{\s+Save-GateVerdict[^\n]*fmtGate") 'fmt recorded only when already formatted'
    Assert-True ($pgScript -match '\$storeEligible = \$IsLinux -and -not \$inCi') 'Linux, local only'
    Assert-True ($pgScript -match '(?s)\$script:gateKey = \$null; \$script:warmKey = \$null; \$script:contentKey = \$null') 'an applied reflow drops both keys'
    Assert-True ($pgScript -match '(?s)elseif \(\$lintArgs\) \{ @\(,\$lintArgs; ,@\(Get-CompileOnlyArgs') 'probe skips a lint that was cached'
}

Test-Case 'the content key covers an ignored rust/.cargo config, an ancestor config, CARGO_HOME and the other build environment' -LinuxOnly 'the key shells out to git on Linux' {
    $root = New-GateRepo
    $rust = Join-Path $root 'rust'
    $base = Get-WarmContentKey -RepoRoot $root
    Add-Content -Path (Join-Path $root '.gitignore') -Value "rust/.cargo/`n"
    git -C $root add -A | Out-Null
    git -C $root @script:Git commit -q -m ignore | Out-Null
    $base = Get-WarmContentKey -RepoRoot $root
    New-Item -ItemType Directory -Force -Path (Join-Path $rust '.cargo') | Out-Null
    Set-Content -Path (Join-Path $rust '.cargo/config.toml') -Value '[build]'
    $k1 = Get-WarmContentKey -RepoRoot $root
    Assert-True ($k1 -ne $base) 'an ignored rust/.cargo/config.toml is covered'
    Set-Content -Path (Join-Path $rust '.cargo/config.toml') -Value '[build]
rustflags = ["-C", "x"]'
    Assert-True ((Get-WarmContentKey -RepoRoot $root) -ne $k1) 'a change to it misses'
    Set-Content -Path (Join-Path $rust '.cargo/config.toml') -Value '[build]'
    New-Item -ItemType Directory -Force -Path (Join-Path $root '.cargo') | Out-Null
    Set-Content -Path (Join-Path $root '.cargo/config.toml') -Value '[net]'
    Assert-True ((Get-WarmContentKey -RepoRoot $root) -ne $k1) 'a config in an ancestor directory is covered'
    Remove-Item -Recurse -Force (Join-Path $root '.cargo')
    Assert-Equal $k1 (Get-WarmContentKey -RepoRoot $root)
    $home2 = New-TestTempDir -Prefix 'pg-gate-cargohome'
    $env:CARGO_HOME = $home2
    try {
        $k2 = Get-WarmContentKey -RepoRoot $root
        Set-Content -Path (Join-Path $home2 'config.toml') -Value '[alias]'
        Assert-True ((Get-WarmContentKey -RepoRoot $root) -ne $k2) 'CARGO_HOME/config.toml is covered'
    } finally { $env:CARGO_HOME = $null }
    foreach ($name in 'CARGO_ENCODED_RUSTFLAGS', 'RUSTUP_TOOLCHAIN', 'CLIPPY_CONF_DIR', 'RUSTDOCFLAGS', 'CARGO_BUILD_TARGET', 'PANGLOSS_SOMETHING') {
        [Environment]::SetEnvironmentVariable($name, 'v')
        try { Assert-True ((Get-WarmContentKey -RepoRoot $root) -ne $k1) "$name changes the key" } finally { [Environment]::SetEnvironmentVariable($name, [NullString]::Value) }
    }
    $env:RUSTC_WRAPPER = '/usr/bin/sccache'
    try { Assert-Equal $k1 (Get-WarmContentKey -RepoRoot $root) 'pg sets RUSTC_WRAPPER=<absolute sccache> after the key' } finally { $env:RUSTC_WRAPPER = $null }
    $env:RUSTC_WRAPPER = 'sccache'
    try { Assert-True ((Get-WarmContentKey -RepoRoot $root) -ne $k1) 'a bare sccache wrapper is keyed' } finally { $env:RUSTC_WRAPPER = $null }
    $env:RUSTC_WRAPPER = 'other'
    try { Assert-True ((Get-WarmContentKey -RepoRoot $root) -ne $k1) 'another wrapper is keyed' } finally { $env:RUSTC_WRAPPER = $null }
    foreach ($name in 'CARGO_TARGET_DIR', 'CARGO_MANIFEST_DIR', 'CARGO_BUILD_JOBS', 'PANGLOSS_ADMITTED', 'PANGLOSS_CORPUS_REQUIRED') {
        [Environment]::SetEnvironmentVariable($name, 'v')
        try { Assert-Equal $k1 (Get-WarmContentKey -RepoRoot $root) "$name is bookkeeping" } finally { [Environment]::SetEnvironmentVariable($name, [NullString]::Value) }
    }
    $conf = New-TestTempDir -Prefix 'pg-gate-clippyconf'
    Set-Content -Path (Join-Path $conf 'clippy.toml') -Value 'a = 1'
    $env:CLIPPY_CONF_DIR = $conf
    try {
        $k3 = Get-WarmContentKey -RepoRoot $root
        Set-Content -Path (Join-Path $conf 'clippy.toml') -Value 'a = 2'
        Assert-True ((Get-WarmContentKey -RepoRoot $root) -ne $k3) 'the contents of CLIPPY_CONF_DIR are covered'
    } finally { $env:CLIPPY_CONF_DIR = $null }
}

Test-Case 'a submodule gitlink move and dirt inside the submodule change the key' -LinuxOnly 'the key shells out to git on Linux' {
    $sub = New-TestTempDir -Prefix 'pg-gate-sub'
    git -C $sub init -q -b main | Out-Null
    Set-Content -Path (Join-Path $sub 'a.txt') -Value '1'
    git -C $sub add -A | Out-Null
    git -C $sub @script:Git commit -q -m one | Out-Null
    $root = New-GateRepo
    git -C $root -c protocol.file.allow=always submodule add -q $sub machine 2>&1 | Out-Null
    git -C $root @script:Git commit -q -m sub | Out-Null
    $k0 = Get-WarmContentKey -RepoRoot $root
    Set-Content -Path (Join-Path $root 'machine/a.txt') -Value 'dirty'
    $k1 = Get-WarmContentKey -RepoRoot $root
    Assert-True ($k1 -ne $k0) 'dirt inside the submodule'
    git -C (Join-Path $root 'machine') add -A | Out-Null
    git -C (Join-Path $root 'machine') @script:Git commit -q -m two | Out-Null
    $k2 = Get-WarmContentKey -RepoRoot $root
    Assert-True ($k2 -ne $k1 -and $k2 -ne $k0) 'a moved gitlink'
    git -C $root add machine | Out-Null
    git -C $root @script:Git commit -q -m moved | Out-Null
    Assert-True ((Get-WarmContentKey -RepoRoot $root) -ne $k2) 'a committed gitlink move'
}

Test-Case 'pg.ps1 stamps and records only after re-reading an unchanged key' {
    Assert-True ($pgScript -match '(?s)function Test-ContentKeyUnchanged.*?Get-WarmContentKey') 'the key is recomputed after the gate'
    Assert-True ($pgScript -match 'Test-ContentKeyUnchanged -Key \$contentKey\)\) \{ return \}') 'the warm stamp needs the same key'
}

Write-TestSummary
