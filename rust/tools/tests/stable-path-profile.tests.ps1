<#
  .DESCRIPTION
  Covers: profile selection (Get-PgTestProfile), the pure bwrap command and path rewrites for the stable-path
  namespace, the low-disk incremental guard, and the off switches. No real bwrap or cargo runs.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$repo = '/home/u/work/PanGloss.worktrees/x'
$stable = '/home/u/.cache/pangloss/stable-worktree'

Test-Case 'a local Linux check/test run uses pg-test-local' {
    foreach ($m in 'check', 'quick', 'test', 'corpus-test', 'conformance-test') {
        $p = Get-PgTestProfile -Mode $m -IsLinuxHost $true -InCi $false -DebugProfile $false
        Assert-Equal 'pg-test-local' $p.Profile
        Assert-True $p.Local
    }
}

Test-Case 'CI, Windows, -DebugProfile and build/release/run/doc keep pg-test-opt' {
    Assert-Equal 'pg-test-opt' (Get-PgTestProfile -Mode test -IsLinuxHost $true -InCi $true -DebugProfile $false).Profile
    Assert-Equal 'pg-test-opt' (Get-PgTestProfile -Mode test -IsLinuxHost $false -InCi $false -DebugProfile $false).Profile
    Assert-Equal 'pg-test-opt' (Get-PgTestProfile -Mode test -IsLinuxHost $true -InCi $false -DebugProfile $true).Profile
    foreach ($m in 'build', 'release', 'run', 'doc') {
        Assert-Equal 'pg-test-opt' (Get-PgTestProfile -Mode $m -IsLinuxHost $true -InCi $false -DebugProfile $false).Profile
    }
}

Test-Case 'PANGLOSS_TEST_PROFILE forces a profile for the local modes only' {
    $p = Get-PgTestProfile -Mode test -IsLinuxHost $true -InCi $false -DebugProfile $false -Override 'pg-test-opt'
    Assert-Equal 'pg-test-opt' $p.Profile
    Assert-False $p.Local
    Assert-Equal 'pg-test-opt' (Get-PgTestProfile -Mode build -IsLinuxHost $true -InCi $false -DebugProfile $false -Override 'x').Profile
}

Test-Case 'the namespace command binds the worktree at the stable root and maps the cwd' {
    $c = New-StableNamespaceCommand -Exe cargo -CmdArgs @('clippy', '--manifest-path', "$repo/rust/Cargo.toml", '-p', 'pg-rules') `
        -WorkingDirectory "$repo/rust" -RepoRoot $repo -StableRoot $stable
    Assert-Equal 'bwrap' $c.Exe
    $line = $c.CmdArgs -join ' '
    Assert-True ($line.StartsWith("--dev-bind / / --bind $repo $stable --chdir $stable/rust"))
    Assert-True ($line.Contains('--setenv SCCACHE_CLIENT_SIDE 1 --unsetenv SCCACHE_LOG -- cargo clippy'))
    Assert-True ($line.Contains("--manifest-path $stable/rust/Cargo.toml -p pg-rules"))
}

Test-Case 'CARGO_TARGET_DIR is rewritten inside the repo and left alone outside it' {
    $in = New-StableNamespaceCommand -Exe cargo -WorkingDirectory $repo -RepoRoot $repo -StableRoot $stable -CargoTargetDir "$repo/rust/target"
    Assert-True (($in.CmdArgs -join ' ').Contains("--setenv CARGO_TARGET_DIR $stable/rust/target"))
    $out = New-StableNamespaceCommand -Exe cargo -WorkingDirectory $repo -RepoRoot $repo -StableRoot $stable -CargoTargetDir '/mnt/cache/target'
    Assert-True (($out.CmdArgs -join ' ').Contains('--setenv CARGO_TARGET_DIR /mnt/cache/target'))
    $none = New-StableNamespaceCommand -Exe cargo -WorkingDirectory $repo -RepoRoot $repo -StableRoot $stable
    Assert-False (($none.CmdArgs -join ' ').Contains('CARGO_TARGET_DIR'))
}

Test-Case 'a sibling path sharing the repo prefix is not rewritten' {
    Assert-Equal "$repo-other/a" (Convert-ToStablePath -Text "$repo-other/a" -RepoRoot $repo -StableRoot $stable)
    Assert-Equal $stable (Convert-ToStablePath -Text $repo -RepoRoot $repo -StableRoot $stable)
}

Test-Case 'relayed stdout maps the stable root back to the worktree' {
    $t = Convert-FromStablePath -Text "Compiling x ($stable/rust/crates/a)" -RepoRoot $repo -StableRoot $stable
    Assert-Equal "Compiling x ($repo/rust/crates/a)" $t
}

Test-Case 'the disk guard fires only below the floor and only removes the incremental dir' {
    Assert-True (Test-IncrementalDiskLow -FreeGB 12 -MinFreeGB 30)
    Assert-False (Test-IncrementalDiskLow -FreeGB 31 -MinFreeGB 30)
    Assert-False (Test-IncrementalDiskLow -FreeGB $null -MinFreeGB 30)
    $t = Join-Path ([IO.Path]::GetTempPath()) "pg-incr-$([guid]::NewGuid().ToString('N'))"
    $incr = Join-Path $t 'pg-test-local/incremental'
    New-Item -ItemType Directory -Force $incr | Out-Null
    New-Item -ItemType Directory -Force (Join-Path $t 'pg-test-local/deps') | Out-Null
    try {
        $null = Invoke-IncrementalDiskGuard -TargetDir $t -FreeGB 40 -MinFreeGB 30 6>&1
        Assert-True (Test-Path $incr) 'enough space: kept'
        $r = Invoke-IncrementalDiskGuard -TargetDir $t -FreeGB 5 -MinFreeGB 30 6>&1
        Assert-False (Test-Path $incr) 'low space: removed'
        Assert-True (Test-Path (Join-Path $t 'pg-test-local/deps')) 'other output is untouched'
    } finally { Remove-Item -Recurse -Force $t -ErrorAction SilentlyContinue }
}

Test-Case 'PANGLOSS_STABLE_PATH=off leaves no namespace' -LinuxOnly 'the namespace is bwrap, Linux-only' {
    $env:PANGLOSS_STABLE_PATH = 'off'
    try {
        $r = Initialize-StableNamespace -RepoRoot $repo
        Assert-True ($r -match 'PANGLOSS_STABLE_PATH=off')
        Assert-True ($null -eq $global:PgStableNs)
    } finally { $env:PANGLOSS_STABLE_PATH = $null }
}

Test-Case 'pg.ps1 applies the profile choice only to the local modes' {
    $pg = Get-Content -Raw (Join-Path $PSScriptRoot '..\pg.ps1')
    Assert-True ($pg -match 'if \(\$Mode -in \$script:LocalProfileModes\) \{ \$script:TestOptProfile = \$testProfileChoice\.Profile \}')
}

Test-Case 'real bwrap: the namespace command maps the repo to the stable root' -LinuxOnly 'bwrap is Linux-only' {
    if (-not (Get-Command bwrap -ErrorAction SilentlyContinue)) { Write-Host '        (skipped: bwrap not on PATH)'; return }
    $d = Join-Path ([IO.Path]::GetTempPath()) "pg-ns-$([guid]::NewGuid().ToString('N'))"
    $st = Join-Path ([IO.Path]::GetTempPath()) "pg-ns-stable-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Force $d, $st | Out-Null
    try {
        $c = New-StableNamespaceCommand -Exe 'pwd' -WorkingDirectory $d -RepoRoot $d -StableRoot $st
        $out = & bwrap @($c.CmdArgs) 2>&1
        if ($LASTEXITCODE -ne 0) { Write-Host '        (skipped: bwrap cannot create the mount here)'; return }
        Assert-Equal $st ("$out".Trim())
    } finally { Remove-Item -Recurse -Force $d, $st -ErrorAction SilentlyContinue }
}

Write-TestSummary
