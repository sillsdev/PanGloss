<#
  .DESCRIPTION
  Covers: Get-LintFingerprint, Test-LintCacheHit, Add-LintCacheEntry and Get-LintCacheVerdict (rust/tools/_common.ps1)
  and their wiring in pg.ps1. The lint cache lets a worktree whose exact content, cargo command and toolchain already
  passed clippy skip the lint gate. It must never replay anything but a pass, and any content, argument or
  environment change must miss. Every test uses a temp repository and a temp store; the real store is untouched.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$pgScript = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\pg.ps1')
$script:Git = @('-c', 'user.email=test@example.com', '-c', 'user.name=test')

function New-LintRepo {
    $root = New-TestTempDir -Prefix 'pg-lint-repo'
    git -C $root init -q -b main | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $root 'rust/src') | Out-Null
    Set-Content -Path (Join-Path $root 'rust/src/lib.rs') -Value 'pub fn a() {}'
    Set-Content -Path (Join-Path $root '.gitignore') -Value "target/`n"
    git -C $root add -A | Out-Null
    git -C $root @script:Git commit -q -m one | Out-Null
    return $root
}
function Get-Fp {
    param([string]$Root, [string[]]$CargoArgs = @('clippy', '--all-targets', '--', '-D', 'warnings'))
    Get-LintFingerprint -RepoRoot $Root -RustRoot (Join-Path $Root 'rust') -LintArgs $CargoArgs
}

Test-Case 'the fingerprint is stable and changes with tracked, untracked and reverted content but not ignored files' {
    $root = New-LintRepo
    $base = Get-Fp -Root $root
    Assert-True ($base -match '^[0-9a-f]{64}$') "fingerprint: $base"
    Assert-Equal $base (Get-Fp -Root $root) 'same tree, same fingerprint'
    Set-Content -Path (Join-Path $root 'rust/src/lib.rs') -Value 'pub fn b() {}'
    $edited = Get-Fp -Root $root
    Assert-True ($edited -ne $base) 'a tracked edit must change it'
    Set-Content -Path (Join-Path $root 'rust/src/lib.rs') -Value 'pub fn a() {}'
    Assert-Equal $base (Get-Fp -Root $root) 'reverting restores it'
    Set-Content -Path (Join-Path $root 'rust/src/new.rs') -Value 'x'
    Assert-True ((Get-Fp -Root $root) -ne $base) 'an untracked file must change it'
    Remove-Item (Join-Path $root 'rust/src/new.rs')
    New-Item -ItemType Directory -Force -Path (Join-Path $root 'rust/target') | Out-Null
    Set-Content -Path (Join-Path $root 'rust/target/junk') -Value 'x'
    Assert-Equal $base (Get-Fp -Root $root) 'an ignored build output must not'
}

Test-Case 'an ignored nested clone such as conformance/ neither breaks nor changes the fingerprint' {
    $root = New-LintRepo
    Add-Content -Path (Join-Path $root '.gitignore') -Value '/conformance/'
    git -C $root add -A | Out-Null
    git -C $root @script:Git commit -q -m ignore | Out-Null
    $base = Get-Fp -Root $root
    Assert-True ($base -match '^[0-9a-f]{64}$') "fingerprint: $base"
    $nested = Join-Path $root 'conformance'
    New-Item -ItemType Directory -Force -Path $nested | Out-Null
    git -C $nested init -q | Out-Null
    Set-Content -Path (Join-Path $nested 'constructs.txt') -Value 'x'
    Assert-Equal $base (Get-Fp -Root $root)
}

Test-Case 'two checkouts of the same content share a fingerprint, and the command and environment are part of it' {
    $root = New-LintRepo
    $clone = New-TestTempDir -Prefix 'pg-lint-clone'
    Remove-Item -LiteralPath $clone -Recurse -Force
    git clone -q $root $clone | Out-Null
    $base = Get-Fp -Root $root
    Assert-Equal $base (Get-Fp -Root $clone) 'the path is not part of the key'
    Assert-True ((Get-Fp -Root $root -CargoArgs @('clippy', '-p', 'x', '--', '-D', 'warnings')) -ne $base) 'other cargo args miss'
    $env:RUSTFLAGS = '-C target-cpu=native'
    try { Assert-True ((Get-Fp -Root $root) -ne $base) 'RUSTFLAGS miss' } finally { $env:RUSTFLAGS = $null }
    Assert-Equal $base (Get-Fp -Root $root)
}

Test-Case 'an unreadable repository gives no fingerprint, never a shared one' {
    $notRepo = New-TestTempDir -Prefix 'pg-lint-norepo'
    Assert-True ($null -eq (Get-LintFingerprint -RepoRoot $notRepo -RustRoot $notRepo -LintArgs @('clippy')))
}

Test-Case 'the store records, hits, and keeps only the newest entries' {
    $dir = New-TestTempDir -Prefix 'pg-lint-store'
    $a = 'a' * 64
    Assert-False (Test-LintCacheHit -Fingerprint $a -Dir $dir) 'empty store misses'
    Add-LintCacheEntry -Fingerprint $a -Dir $dir
    Assert-True (Test-LintCacheHit -Fingerprint $a -Dir $dir)
    foreach ($i in 1..5) { Add-LintCacheEntry -Fingerprint ("$i" * 64) -Dir $dir -Keep 3; Start-Sleep -Milliseconds 20 }
    $left = @(Get-ChildItem -LiteralPath $dir -File)
    Assert-Equal 3 $left.Count 'capped at Keep'
    Assert-False (Test-LintCacheHit -Fingerprint $a -Dir $dir) 'the oldest was evicted'
    Assert-True (Test-LintCacheHit -Fingerprint ('5' * 64) -Dir $dir) 'the newest stays'
}

Test-Case 'the verdict misses first, hits after a recorded pass, and is off in CI and with PANGLOSS_LINT_CACHE=off' -Body {
    if (-not $IsLinux) { return }
    $root = New-LintRepo
    $dir = New-TestTempDir -Prefix 'pg-lint-verdict'
    $lint = @('clippy', '--all-targets', '--', '-D', 'warnings')
    $v1 = Get-LintCacheVerdict -RepoRoot $root -RustRoot (Join-Path $root 'rust') -LintArgs $lint -Dir $dir
    Assert-False $v1.Hit
    Assert-True ($null -ne $v1.Fingerprint)
    Add-LintCacheEntry -Fingerprint $v1.Fingerprint -Dir $dir
    Assert-True (Get-LintCacheVerdict -RepoRoot $root -RustRoot (Join-Path $root 'rust') -LintArgs $lint -Dir $dir).Hit
    Set-Content -Path (Join-Path $root 'rust/src/lib.rs') -Value 'pub fn broken( {}'
    Assert-False (Get-LintCacheVerdict -RepoRoot $root -RustRoot (Join-Path $root 'rust') -LintArgs $lint -Dir $dir).Hit 'edited content misses'
    Set-Content -Path (Join-Path $root 'rust/src/lib.rs') -Value 'pub fn a() {}'
    $ci = Get-LintCacheVerdict -RepoRoot $root -RustRoot (Join-Path $root 'rust') -LintArgs $lint -InCi $true -Dir $dir
    Assert-False $ci.Hit 'CI always lints'
    Assert-True ($null -eq $ci.Fingerprint)
    $env:PANGLOSS_LINT_CACHE = 'off'
    try {
        $off = Get-LintCacheVerdict -RepoRoot $root -RustRoot (Join-Path $root 'rust') -LintArgs $lint -Dir $dir 6>$null
        Assert-False $off.Hit 'off always lints'
        Assert-True ($null -eq $off.Fingerprint)
    } finally { $env:PANGLOSS_LINT_CACHE = $null }
}

Test-Case 'pg.ps1 records a pass only after a zero lint exit and drops the lint from the fresh probe when skipped' {
    Assert-True ($pgScript -match '\$lintCode = Invoke-ManagedProcess @lintInvoke\s+if \(\$lintCode -eq 0 -and \$lintFingerprint\) \{ Add-LintCacheEntry') 'record only on exit 0'
    Assert-True ($pgScript -match 'Get-LintCacheVerdict[^\n]*-InCi \$inCi') 'CI is passed through'
    Assert-True ($pgScript -match '(?s)elseif \(\$lintArgs\) \{ @\(,\$lintArgs; ,@\(Get-CompileOnlyArgs') 'probe skips a lint that was cached'
}

Write-TestSummary
