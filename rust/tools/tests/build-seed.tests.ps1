<#
  .DESCRIPTION
  Covers: rust/tools/build-seed.ps1 restore, with throwaway git repos and a hand-made seed store. A miss exits quietly, an attempted
  restore that fails (corrupt manifest, no reflinks) throws with the fix hint and leaves no rust/target, and an exact or ancestor
  restore stamps only the files the seed's commit shares with HEAD. The copy cases need a reflink filesystem: set
  PANGLOSS_BUILD_SEED_TEST_DIR to a btrfs or XFS folder, otherwise they are skipped with a notice.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\build-seed.ps1"

$env:PANGLOSS_BUILD_SEED = $null
$base = if ($env:PANGLOSS_BUILD_SEED_TEST_DIR) { $env:PANGLOSS_BUILD_SEED_TEST_DIR } else { [IO.Path]::GetTempPath() }
$scratch = Join-Path $base ("pg-build-seed-test-" + [Guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force -Path $scratch | Out-Null

function New-SeedRepo {
    $repo = Join-Path $scratch ([Guid]::NewGuid().ToString('N').Substring(0, 6))
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'rust') | Out-Null
    & git -C $repo init -q -b main
    foreach ($n in 'a.rs', 'b.rs') { Set-Content -Path (Join-Path $repo "rust/$n") -Value $n }
    & git -C $repo -c user.name=t -c user.email=t@t add -A
    & git -C $repo -c user.name=t -c user.email=t@t commit -q -m one
    $repo
}

function Add-FakeSeed {
    param([string]$Repo, [string]$Sha, [switch]$NoTarget, [string]$Manifest = '')
    $dir = Join-Path (Get-BuildSeedStore -Root $Repo) $Sha
    New-Item -ItemType Directory -Force -Path (Join-Path $dir 'target/pg-test-local') | Out-Null
    Set-Content -Path (Join-Path $dir 'target/pg-test-local/out') -Value 'built'
    $mf = if ($Manifest) { $Manifest } else { ([ordered]@{ schema = 1; sha = $Sha; toolchain = (Get-SeedToolchain -Root $Repo) } | ConvertTo-Json) }
    Set-Content -Path (Join-Path $dir 'MANIFEST.json') -Value $mf
    $old = [DateTime]::new(2020, 1, 1, 0, 0, 0, [DateTimeKind]::Utc).Ticks
    Set-Content -Path (Join-Path $dir 'mtimes.tsv') -Value @("$old`trust/a.rs", "$old`trust/b.rs".Replace('trust', 'rust'))
    $dir
}

$reflinks = $false
if ($IsLinux) {
    $probe = Join-Path $scratch 'probe'
    Set-Content -Path $probe -Value 'x'
    & cp --reflink=always $probe "$probe.2" 2>$null
    $reflinks = ($LASTEXITCODE -eq 0)
}

Test-Case 'PANGLOSS_BUILD_SEED=0 is a quiet miss' -LinuxOnly 'seeds are Linux-only' {
    $env:PANGLOSS_BUILD_SEED = '0'
    try { Assert-True ((Restore-BuildSeed -Root (New-SeedRepo)) -match 'disabled') 'disabled' } finally { $env:PANGLOSS_BUILD_SEED = $null }
}

Test-Case 'no store is a miss, not a failure' -LinuxOnly 'seeds are Linux-only' {
    Assert-True ((Restore-BuildSeed -Root (New-SeedRepo)) -match '^build seed: miss') 'matches ^build seed: miss'
}

Test-Case 'a corrupt manifest fails the restore loudly and leaves no rust/target' -LinuxOnly 'seeds are Linux-only' {
    $repo = New-SeedRepo
    $sha = (& git -C $repo rev-parse HEAD)
    $null = Add-FakeSeed -Repo $repo -Sha $sha -Manifest '{ not json'
    $msg = try { Restore-BuildSeed -Root $repo; '' } catch { $_.Exception.Message }
    Assert-True ($msg -match 'restore FAILED.*corrupt.*PANGLOSS_BUILD_SEED=0') 'message'
    Assert-False (Test-Path (Join-Path $repo 'rust/target')) 'no partial copy is left'
}

Test-Case 'a filesystem without reflinks fails the restore with the hint and cleans up' -LinuxOnly 'seeds are Linux-only' {
    if ($reflinks) { return }
    $repo = New-SeedRepo
    $sha = (& git -C $repo rev-parse HEAD)
    $null = Add-FakeSeed -Repo $repo -Sha $sha
    $msg = try { Restore-BuildSeed -Root $repo; '' } catch { $_.Exception.Message }
    Assert-True ($msg -match 'reflink-capable filesystem.*PANGLOSS_BUILD_SEED=0') 'message'
    Assert-False (Test-Path (Join-Path $repo 'rust/target')) 'no partial copy is left'
}

if ($reflinks) {
    Test-Case 'an exact seed is copied and every tracked file gets the recorded mtime' -LinuxOnly 'seeds are Linux-only' {
        $repo = New-SeedRepo
        $sha = (& git -C $repo rev-parse HEAD)
        $null = Add-FakeSeed -Repo $repo -Sha $sha
        Assert-True ((Restore-BuildSeed -Root $repo) -match 'hit exact') 'matches hit exact'
        Assert-True (Test-Path (Join-Path $repo 'rust/target/pg-test-local/out')) 'the target is in place'
        Assert-Equal 2020 ([IO.FileInfo](Join-Path $repo 'rust/a.rs')).LastWriteTimeUtc.Year 'a.rs stamped'
        Assert-True ((Get-Content -Raw (Join-Path (Get-BuildSeedStore -Root $repo) 'restore.log')) -match 'exact') 'matches exact'
    }

    Test-Case 'an ancestor seed leaves files changed since the seed at their new mtime' -LinuxOnly 'seeds are Linux-only' {
        $repo = New-SeedRepo
        $sha = (& git -C $repo rev-parse HEAD)
        $null = Add-FakeSeed -Repo $repo -Sha $sha
        Set-Content -Path (Join-Path $repo 'rust/b.rs') -Value 'changed'
        & git -C $repo -c user.name=t -c user.email=t@t commit -q -am two
        Assert-True ((Restore-BuildSeed -Root $repo) -match 'hit ancestor 1 back') 'matches hit ancestor 1 back'
        Assert-Equal 2020 ([IO.FileInfo](Join-Path $repo 'rust/a.rs')).LastWriteTimeUtc.Year 'a.rs stamped'
        Assert-True (([IO.FileInfo](Join-Path $repo 'rust/b.rs')).LastWriteTimeUtc.Year -ge 2026) 'the changed file keeps its new mtime'
    }

    Test-Case 'a different toolchain is a miss' -LinuxOnly 'seeds are Linux-only' {
        $repo = New-SeedRepo
        $sha = (& git -C $repo rev-parse HEAD)
        $null = Add-FakeSeed -Repo $repo -Sha $sha -Manifest (([ordered]@{ schema = 1; sha = $sha; toolchain = 'rustc 0.0.0' }) | ConvertTo-Json)
        Assert-True ((Restore-BuildSeed -Root $repo) -match 'miss \(toolchain differs') 'matches miss \(toolchain differs'
        Assert-False (Test-Path (Join-Path $repo 'rust/target'))
    }
} else {
    Write-Warning "build-seed tests INCOMPLETE: $base has no reflinks, so the copy and mtime cases were skipped. Set PANGLOSS_BUILD_SEED_TEST_DIR to a btrfs or XFS folder."
}

Remove-Item -Recurse -Force $scratch -ErrorAction SilentlyContinue
Write-TestSummary
