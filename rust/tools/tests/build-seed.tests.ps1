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
    Set-Content -Path (Join-Path $repo '.gitignore') -Value '/rust/target/'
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
    $entries = Get-SeedEntryCount -Path (Join-Path $dir 'target')
    $mf = if ($Manifest) { $Manifest } else { ([ordered]@{ schema = 2; sha = $Sha; target_entries = $entries; toolchain = (Get-SeedToolchain -Root $Repo) } | ConvertTo-Json) }
    Set-Content -Path (Join-Path $dir 'MANIFEST.json') -Value $mf
    $old = [DateTime]::new(2020, 1, 1, 0, 0, 0, [DateTimeKind]::Utc).Ticks
    Set-Content -Path (Join-Path $dir 'mtimes.tsv') -Value @("$old`trust/a.rs", "$old`trust/b.rs".Replace('trust', 'rust'))
    $dir
}

function Add-RepoCommit {
    param([string]$Repo, [string]$Text)
    Set-Content -Path (Join-Path $Repo 'rust/a.rs') -Value $Text
    & git -C $Repo -c user.name=t -c user.email=t@t commit -q -am $Text
    & git -C $Repo update-ref refs/remotes/origin/main HEAD
    (& git -C $Repo rev-parse HEAD)
}

function New-BuiltRepo {
    $repo = New-SeedRepo
    & git -C $repo update-ref refs/remotes/origin/main HEAD
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'rust/target/pg-test-local') | Out-Null
    Set-Content -Path (Join-Path $repo 'rust/target/pg-test-local/x.d') -Value '/elsewhere/src/lib.rs'
    $repo
}

function Get-Failure {
    param([scriptblock]$Body)
    try { & $Body | Out-Null; '' } catch { $_.Exception.Message }
}

$realGit = if ($IsLinux) { (Get-Command git -CommandType Application | Select-Object -First 1).Source } else { 'git' }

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

Test-Case 'a git failure in the middle of the chain fails the restore, it is never a miss' -LinuxOnly 'seeds are Linux-only' {
    $repo = New-SeedRepo
    $first = (& git -C $repo rev-parse HEAD)
    $null = Add-RepoCommit -Repo $repo -Text 'two'
    $null = Add-FakeSeed -Repo $repo -Sha $first
    $script:failGit = 'rev-list'
    function global:git { if ($script:failGit -and ($args -contains $script:failGit)) { $global:LASTEXITCODE = 128; 'fatal: simulated'; return }; & $realGit @args }
    try {
        $msg = Get-Failure { Restore-BuildSeed -Root $repo }
        Assert-True ($msg -match 'git rev-list.*failed.*simulated') "rev-list failure is loud: $msg"
        $script:failGit = 'diff'
        $msg = Get-Failure { Restore-BuildSeed -Root $repo }
        Assert-True ($msg -match 'restore FAILED.*git diff.*PANGLOSS_BUILD_SEED=0') "diff failure is loud: $msg"
        Assert-False (Test-Path (Join-Path $repo 'rust/target')) 'no partial copy is left'
    } finally { $script:failGit = $null; Remove-Item function:global:git -ErrorAction SilentlyContinue }
}

Test-Case 'a failed mode makes produce fail and saves nothing' -LinuxOnly 'seeds are Linux-only' {
    $repo = New-BuiltRepo
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'rust/tools') | Out-Null
    Set-Content -Path (Join-Path $repo 'rust/tools/pg.ps1') -Value 'exit 3'
    $modes = Join-Path $scratch 'modes.txt'
    Set-Content -Path $modes -Value @('# comment', '-Mode check')
    $msg = Get-Failure { Invoke-BuildSeedProduce -Root $repo -File $modes }
    Assert-True ($msg -match 'produce FAILED.*-Mode check exited 3.*no seed was saved') "message: $msg"
    $store = Get-BuildSeedStore -Root $repo
    Assert-False (Test-Path $store) 'no store, so no seed'
}

Test-Case 'produce sets STILE_SEED_PRODUCER=1 for pg.ps1 and logs a timestamp per step' -LinuxOnly 'seeds are Linux-only' {
    $repo = New-BuiltRepo
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'rust/tools') | Out-Null
    $seen = Join-Path $scratch 'producer-env.txt'
    Set-Content -Path (Join-Path $repo 'rust/tools/pg.ps1') -Value "Set-Content -Path '$seen' -Value `"`$env:STILE_SEED_PRODUCER `$env:PANGLOSS_LINT_CACHE`"; exit 0"
    $modes = Join-Path $scratch 'modesenv.txt'
    Set-Content -Path $modes -Value @('-Mode test -CompileOnly')
    $env:STILE_SEED_PRODUCER = $null
    $log = & pwsh -NoProfile -Command ". '$(Join-Path $PSScriptRoot '../build-seed.ps1')'; Invoke-BuildSeedProduce -Root '$repo' -File '$modes'" 2>&1 | Out-String
    Assert-Equal '1 off' ((Get-Content $seen -Raw).Trim()) 'pg.ps1 sees STILE_SEED_PRODUCER=1 and PANGLOSS_LINT_CACHE=off'
    Assert-True ($log -match '\d\d:\d\d:\d\dZ \+\d+s start pg\.ps1 -Mode test -CompileOnly') "start line: $log"
    Assert-True ($log -match 'end pg\.ps1 -Mode test -CompileOnly \(\d+ s, exit 0') "end line: $log"
}

Test-Case 'the shipped producer list runs no second check pass and pg.ps1 gates fmt and hygiene on the producer flag' {
    $modesText = Get-Content -Raw (Join-Path $PSScriptRoot '..\build-seed-modes.txt')
    Assert-False ($modesText -match '(?m)^\s*-Mode check') 'no -Mode check line'
    $pg = Get-Content -Raw (Join-Path $PSScriptRoot '..\pg.ps1')
    Assert-True $pg.Contains('if (-not $warmHit -and -not $seedProducerLean -and $Mode -in @(') 'rustfmt is skipped by the producer flag'
    Assert-True $pg.Contains('} elseif (-not $warmHit -and -not $seedProducerLean -and $Mode -in @(') 'hygiene is skipped by the producer flag'
    Assert-True $pg.Contains('$env:STILE_SEED_PRODUCER -eq ''1'' -and $Mode -eq ''test'' -and $CompileOnly') 'flag needs -Mode test -CompileOnly'
}

if ($reflinks) { return }
    $repo = New-SeedRepo
    $sha = (& git -C $repo rev-parse HEAD)
    $null = Add-FakeSeed -Repo $repo -Sha $sha
    $msg = try { Restore-BuildSeed -Root $repo; '' } catch { $_.Exception.Message }
    Assert-True ($msg -match 'reflink-capable filesystem.*PANGLOSS_BUILD_SEED=0') 'message'
    Assert-False (Test-Path (Join-Path $repo 'rust/target')) 'no partial copy is left'
}

Test-Case 'a git failure in the middle of the chain fails the restore, it is never a miss' -LinuxOnly 'seeds are Linux-only' {
    $repo = New-SeedRepo
    $first = (& git -C $repo rev-parse HEAD)
    $null = Add-RepoCommit -Repo $repo -Text 'two'
    $null = Add-FakeSeed -Repo $repo -Sha $first
    $script:failGit = 'rev-list'
    function global:git { if ($script:failGit -and ($args -contains $script:failGit)) { $global:LASTEXITCODE = 128; 'fatal: simulated'; return }; & $realGit @args }
    try {
        $msg = Get-Failure { Restore-BuildSeed -Root $repo }
        Assert-True ($msg -match 'git rev-list.*failed.*simulated') "rev-list failure is loud: $msg"
        $script:failGit = 'diff'
        $msg = Get-Failure { Restore-BuildSeed -Root $repo }
        Assert-True ($msg -match 'restore FAILED.*git diff.*PANGLOSS_BUILD_SEED=0') "diff failure is loud: $msg"
        Assert-False (Test-Path (Join-Path $repo 'rust/target')) 'no partial copy is left'
    } finally { $script:failGit = $null; Remove-Item function:global:git -ErrorAction SilentlyContinue }
}

Test-Case 'a failed mode makes produce fail and saves nothing' -LinuxOnly 'seeds are Linux-only' {
    $repo = New-BuiltRepo
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'rust/tools') | Out-Null
    Set-Content -Path (Join-Path $repo 'rust/tools/pg.ps1') -Value 'exit 3'
    $modes = Join-Path $scratch 'modes.txt'
    Set-Content -Path $modes -Value @('# comment', '-Mode check')
    $msg = Get-Failure { Invoke-BuildSeedProduce -Root $repo -File $modes }
    Assert-True ($msg -match 'produce FAILED.*-Mode check exited 3.*no seed was saved') "message: $msg"
    $store = Get-BuildSeedStore -Root $repo
    Assert-False (Test-Path $store) 'no store, so no seed'
}

Test-Case 'produce sets STILE_SEED_PRODUCER=1 for pg.ps1 and logs a timestamp per step' -LinuxOnly 'seeds are Linux-only' {
    $repo = New-BuiltRepo
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'rust/tools') | Out-Null
    $seen = Join-Path $scratch 'producer-env.txt'
    Set-Content -Path (Join-Path $repo 'rust/tools/pg.ps1') -Value "Set-Content -Path '$seen' -Value `"`$env:STILE_SEED_PRODUCER `$env:PANGLOSS_LINT_CACHE`"; exit 0"
    $modes = Join-Path $scratch 'modesenv.txt'
    Set-Content -Path $modes -Value @('-Mode test -CompileOnly')
    $env:STILE_SEED_PRODUCER = $null
    $log = & pwsh -NoProfile -Command ". '$(Join-Path $PSScriptRoot '../build-seed.ps1')'; Invoke-BuildSeedProduce -Root '$repo' -File '$modes'" 2>&1 | Out-String
    Assert-Equal '1 off' ((Get-Content $seen -Raw).Trim()) 'pg.ps1 sees STILE_SEED_PRODUCER=1 and PANGLOSS_LINT_CACHE=off'
    Assert-True ($log -match '\d\d:\d\d:\d\dZ \+\d+s start pg\.ps1 -Mode test -CompileOnly') "start line: $log"
    Assert-True ($log -match 'end pg\.ps1 -Mode test -CompileOnly \(\d+ s, exit 0') "end line: $log"
}

Test-Case 'the shipped producer list runs no second check pass and pg.ps1 gates fmt and hygiene on the producer flag' {
    $modesText = Get-Content -Raw (Join-Path $PSScriptRoot '..\build-seed-modes.txt')
    Assert-False ($modesText -match '(?m)^\s*-Mode check') 'no -Mode check line'
    $pg = Get-Content -Raw (Join-Path $PSScriptRoot '..\pg.ps1')
    Assert-True $pg.Contains('if (-not $warmHit -and -not $seedProducerLean -and $Mode -in @(') 'rustfmt is skipped by the producer flag'
    Assert-True $pg.Contains('} elseif (-not $warmHit -and -not $seedProducerLean -and $Mode -in @(') 'hygiene is skipped by the producer flag'
    Assert-True $pg.Contains('$env:STILE_SEED_PRODUCER -eq ''1'' -and $Mode -eq ''test'' -and $CompileOnly') 'flag needs -Mode test -CompileOnly'
}

Test-Case 'a deferred mode (pg.ps1 exit 30) makes produce exit 30 and saves nothing' -LinuxOnly 'seeds are Linux-only' {
    $repo = New-BuiltRepo
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'rust/tools') | Out-Null
    Set-Content -Path (Join-Path $repo 'rust/tools/pg.ps1') -Value 'exit 30'
    $modes = Join-Path $scratch 'modes30.txt'
    Set-Content -Path $modes -Value @('-Mode check')
    $null = & pwsh -NoProfile -File (Join-Path $PSScriptRoot '../build-seed.ps1') -Action produce -RepoRoot $repo -ModesFile $modes 2>&1
    Assert-Equal 30 $LASTEXITCODE 'produce exits 30 unchanged'
    Assert-False (Test-Path (Get-BuildSeedStore -Root $repo)) 'no store, so no seed'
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

    Test-Case 'save snapshots a clean main build once and records the entry count' -LinuxOnly 'seeds are Linux-only' {
        $repo = New-BuiltRepo
        $sha = (& git -C $repo rev-parse HEAD)
        Assert-True ((Save-BuildSeed -Root $repo) -match 'saved') 'saved'
        $dir = Join-Path (Get-BuildSeedStore -Root $repo) $sha
        $mf = Get-Content -Raw (Join-Path $dir 'MANIFEST.json') | ConvertFrom-Json
        Assert-Equal 2 $mf.target_entries 'entries below target: the variant dir and its file'
        Assert-True (Test-Path (Join-Path $dir 'target/pg-test-local/x.d')) 'snapshot has the file'
        Assert-True ((Save-BuildSeed -Root $repo) -match 'already saved') 'a second save is a no-op'
    }

    Test-Case 'save refuses a dirty tree, a commit not on origin/main and a target naming the worktree' -LinuxOnly 'seeds are Linux-only' {
        $repo = New-BuiltRepo
        Set-Content -Path (Join-Path $repo 'rust/b.rs') -Value 'dirty'
        Assert-True ((Get-Failure { Save-BuildSeed -Root $repo }) -match 'worktree has changes') 'dirty'
        & git -C $repo checkout -q -- rust/b.rs
        $null = Add-RepoCommit -Repo $repo -Text 'on main'
        & git -C $repo update-ref refs/remotes/origin/main HEAD~1
        Assert-True ((Get-Failure { Save-BuildSeed -Root $repo }) -match 'not on origin/main') 'not on main'
        & git -C $repo update-ref refs/remotes/origin/main HEAD
        Set-Content -Path (Join-Path $repo 'rust/target/pg-test-local/x.d') -Value "$repo/rust/crates/a.rs"
        Assert-True ((Get-Failure { Save-BuildSeed -Root $repo }) -match 'stable path') 'stable path'
        Assert-False (Test-Path (Join-Path (Get-BuildSeedStore -Root $repo) (& git -C $repo rev-parse HEAD))) 'nothing saved'
    }

    Test-Case 'eviction runs after a successful save, oldest first, and never before one' -LinuxOnly 'seeds are Linux-only' {
        $repo = New-BuiltRepo
        $env:PANGLOSS_BUILD_SEED_CAP = '2'
        try {
            $store = Get-BuildSeedStore -Root $repo
            $shas = @((& git -C $repo rev-parse HEAD))
            $null = Save-BuildSeed -Root $repo
            $shas += Add-RepoCommit -Repo $repo -Text 'two'
            $null = Save-BuildSeed -Root $repo
            (Get-Item (Join-Path $store $shas[0] 'USED')).LastWriteTimeUtc = [DateTime]::UtcNow.AddDays(-2)
            # A failed save evicts nothing.
            $shas += Add-RepoCommit -Repo $repo -Text 'three'
            Set-Content -Path (Join-Path $repo 'rust/b.rs') -Value 'dirty'
            $null = Get-Failure { Save-BuildSeed -Root $repo }
            Assert-True ((Test-Path (Join-Path $store $shas[0])) -and (Test-Path (Join-Path $store $shas[1]))) 'a failed save keeps every seed'
            & git -C $repo checkout -q -- rust/b.rs
            Assert-True ((Save-BuildSeed -Root $repo) -match 'evicted 1') 'the third save evicts one'
            Assert-False (Test-Path (Join-Path $store $shas[0])) 'the least recently used went'
            Assert-True ((Test-Path (Join-Path $store $shas[1])) -and (Test-Path (Join-Path $store $shas[2]))) 'the newer two stay'
        } finally { $env:PANGLOSS_BUILD_SEED_CAP = $null }
    }

    Test-Case 'eviction never removes a seed a live restore marked in use' -LinuxOnly 'seeds are Linux-only' {
        $repo = New-BuiltRepo
        $env:PANGLOSS_BUILD_SEED_CAP = '1'
        try {
            $store = Get-BuildSeedStore -Root $repo
            $old = (& git -C $repo rev-parse HEAD)
            $null = Save-BuildSeed -Root $repo
            (Get-Item (Join-Path $store $old 'USED')).LastWriteTimeUtc = [DateTime]::UtcNow.AddDays(-2)
            Set-Content -Path (Join-Path $store $old "IN_USE.$PID") -Value 'x'
            $null = Add-RepoCommit -Repo $repo -Text 'two'
            $out = Save-BuildSeed -Root $repo
            Assert-True ($out -match 'evicted 0') "nothing evicted: $out"
            Assert-True (Test-Path (Join-Path $store $old 'MANIFEST.json')) 'the in-use seed is intact'
            Remove-Item (Join-Path $store $old "IN_USE.$PID")
            $null = Add-RepoCommit -Repo $repo -Text 'three'
            Assert-True ((Save-BuildSeed -Root $repo) -match 'evicted 2') 'once unmarked it can go'
        } finally { $env:PANGLOSS_BUILD_SEED_CAP = $null }
    }

    Test-Case 'a short copy fails the restore and a finished restore leaves no marker' -LinuxOnly 'seeds are Linux-only' {
        $repo = New-SeedRepo
        $sha = (& git -C $repo rev-parse HEAD)
        $dir = Add-FakeSeed -Repo $repo -Sha $sha -Manifest (([ordered]@{ schema = 2; sha = $sha; target_entries = 99; toolchain = (Get-SeedToolchain -Root $repo) }) | ConvertTo-Json)
        $msg = Get-Failure { Restore-BuildSeed -Root $repo }
        Assert-True ($msg -match 'restore FAILED.*copy has 2 entries but the seed recorded 99') "message: $msg"
        Assert-False (Test-Path (Join-Path $repo 'rust/target')) 'no partial copy is left'
        Assert-False (@(Get-ChildItem $dir -Filter 'IN_USE.*').Count -gt 0) 'marker removed after a failure'
        $repo2 = New-SeedRepo
        $sha2 = (& git -C $repo2 rev-parse HEAD)
        $dir2 = Add-FakeSeed -Repo $repo2 -Sha $sha2
        Assert-True ((Restore-BuildSeed -Root $repo2) -match 'hit exact') 'restores'
        Assert-False (@(Get-ChildItem $dir2 -Filter 'IN_USE.*').Count -gt 0) 'marker removed after success'
    }

    Test-Case 'a different toolchain is a miss' -LinuxOnly 'seeds are Linux-only' {
        $repo = New-SeedRepo
        $sha = (& git -C $repo rev-parse HEAD)
        $null = Add-FakeSeed -Repo $repo -Sha $sha -Manifest (([ordered]@{ schema = 2; sha = $sha; target_entries = 2; toolchain = 'rustc 0.0.0' }) | ConvertTo-Json)
        Assert-True ((Restore-BuildSeed -Root $repo) -match 'miss \(toolchain differs') 'matches miss \(toolchain differs'
        Assert-False (Test-Path (Join-Path $repo 'rust/target'))
    }
} else {
    Write-Warning "build-seed tests INCOMPLETE: $base has no reflinks, so the copy and mtime cases were skipped. Set PANGLOSS_BUILD_SEED_TEST_DIR to a btrfs or XFS folder."
}

Remove-Item -Recurse -Force $scratch -ErrorAction SilentlyContinue
Write-TestSummary
