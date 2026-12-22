<#
  .DESCRIPTION
  Covers: rust/tools/build-seed.ps1 save, restore and the live-target prune, with throwaway git repos and a hand-made seed store. A miss exits quietly, an attempted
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

function Convert-MarkerHexToUInt64 {
    param([string]$MarkerHex)
    $bytes = [Convert]::FromHexString($MarkerHex)
    return [System.Buffers.Binary.BinaryPrimitives]::ReadUInt64LittleEndian($bytes)
}

function Add-FakeUnit {
    param(
        [string]$ProfileDir,
        [string]$Pkg,
        [string]$Hash,
        [string]$Unit,
        [DateTime]$WhenUtc,
        [long]$ProfileId = 100,
        [string]$Features = '[]',
        [string[]]$DepFiles = @(),
        [string]$MarkerHex = '',
        [uint64[]]$Deps = @(),
        [string]$DepFileName = '',
        [string]$DepFileContent = '',
        [switch]$NoInvokedTimestamp,
        [string]$RawJson = ''
    )
    $fp = Join-Path $ProfileDir ".fingerprint/$Pkg-$Hash"
    $depsDir = Join-Path $ProfileDir 'deps'
    New-Item -ItemType Directory -Force -Path $fp, $depsDir | Out-Null
    $jsonPath = Join-Path $fp "$Unit.json"
    $depsJson = @($Deps | ForEach-Object { "[1,`"dep`",false,$_]" }) -join ','
    $json = if ($RawJson) {
        $RawJson
    } else {
        '{"rustc":5244445300240561903,"features":' + (ConvertTo-Json -InputObject $Features -Compress) +
        ',"declared_features":"[]","target":10076695872926012870,"profile":' + $ProfileId +
        ',"path":4336960977789350747,"deps":[' + $depsJson + '],"rustflags":[],"config":9396254390672932401,"compile_kind":0}'
    }
    Set-Content -Path $jsonPath -Value $json
    [IO.FileInfo]::new($jsonPath).LastWriteTimeUtc = $WhenUtc
    if ($MarkerHex) {
        $markerPath = Join-Path $fp $Unit
        Set-Content -Path $markerPath -Value $MarkerHex
    }
    if ($DepFileName) {
        [IO.File]::WriteAllText((Join-Path $fp $DepFileName), $DepFileContent)
    }
    if (-not $NoInvokedTimestamp) {
        $invPath = Join-Path $fp 'invoked.timestamp'
        Set-Content -Path $invPath -Value 'stamp'
        [IO.FileInfo]::new($invPath).LastWriteTimeUtc = $WhenUtc
    }
    foreach ($df in $DepFiles) {
        $p = Join-Path $depsDir $df
        Set-Content -Path $p -Value $Hash
        [IO.FileInfo]::new($p).LastWriteTimeUtc = $WhenUtc
    }
}

Test-Case 'Prune-SeedTarget removes incremental dirs and superseded deps hashes while keeping current and distinct units' {
    $target = Join-Path $scratch ('prune-' + [Guid]::NewGuid().ToString('N').Substring(0, 6))
    $local = Join-Path $target 'pg-test-local'
    $nested = Join-Path $target 'wasm32-unknown-unknown/pg-test-local'
    New-Item -ItemType Directory -Force -Path (Join-Path $local 'incremental/session'), (Join-Path $nested 'incremental/session'), (Join-Path $local 'deps') | Out-Null
    Set-Content -Path (Join-Path $local 'incremental/session/dead.bin') -Value 'dead'
    Set-Content -Path (Join-Path $nested 'incremental/session/dead.bin') -Value 'dead'

    $oldTime = [DateTime]::new(2026, 12, 1, 0, 0, 0, [DateTimeKind]::Utc)
    $midTime = [DateTime]::new(2026, 12, 10, 0, 0, 0, [DateTimeKind]::Utc)
    $newTime = [DateTime]::new(2026, 12, 19, 0, 0, 0, [DateTimeKind]::Utc)

    # Same unit rebuilt twice: old hash goes, new hash stays (including .exe, .d, extensionless binary).
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-cli' -Hash '1111111111111111' -Unit 'test-bin-pangloss' -WhenUtc $oldTime -DepFiles @('pangloss-1111111111111111', 'pangloss-1111111111111111.d', 'pangloss-1111111111111111.exe')
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-cli' -Hash '2222222222222222' -Unit 'test-bin-pangloss' -WhenUtc $newTime -DepFiles @('pangloss-2222222222222222', 'pangloss-2222222222222222.d', 'pangloss-2222222222222222.exe')

    # Unchanged old third-party crate stays even though its mtime is ancient.
    Add-FakeUnit -ProfileDir $local -Pkg 'serde' -Hash '3333333333333333' -Unit 'lib-serde' -WhenUtc $oldTime -ProfileId 200 -DepFiles @('libserde-3333333333333333.rlib')
    # Same crate with a different profile (e.g., clippy .rmeta vs test .rlib) also stays.
    Add-FakeUnit -ProfileDir $local -Pkg 'serde' -Hash '4444444444444444' -Unit 'lib-serde' -WhenUtc $oldTime -ProfileId 201 -DepFiles @('libserde-4444444444444444.rmeta')
    # Same crate with a different feature set stays.
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-service' -Hash '5555555555555555' -Unit 'lib-pg_service' -WhenUtc $midTime -Features '["screen"]' -DepFiles @('libpg_service-5555555555555555.rmeta')
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-service' -Hash '6666666666666666' -Unit 'lib-pg_service' -WhenUtc $newTime -Features '[]' -DepFiles @('libpg_service-6666666666666666.rlib')

    # Two distinct crates sharing the same integration test binary stem (`all`) both stay.
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-foma' -Hash '7777777777777777' -Unit 'test-integration-test-all' -WhenUtc $oldTime -DepFiles @('all-7777777777777777')
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-rules' -Hash '8888888888888888' -Unit 'test-integration-test-all' -WhenUtc $newTime -DepFiles @('all-8888888888888888')

    # Units without invoked.timestamp fall back to json mtime (old goes, new stays).
    Add-FakeUnit -ProfileDir $local -Pkg 'libc' -Hash '9999999999999999' -Unit 'run-build-script-build-script-build' -WhenUtc $oldTime -NoInvokedTimestamp -DepFiles @('libc_bs-9999999999999999.d')
    Add-FakeUnit -ProfileDir $local -Pkg 'libc' -Hash 'aaaaaaaaaaaaaaaa' -Unit 'run-build-script-build-script-build' -WhenUtc $newTime -NoInvokedTimestamp -DepFiles @('libc_bs-aaaaaaaaaaaaaaaa.d')

    # Unreadable fingerprint JSON, orphan hash, and unhashed file are never deleted.
    Add-FakeUnit -ProfileDir $local -Pkg 'broken' -Hash 'bbbbbbbbbbbbbbbb' -Unit 'lib-broken' -WhenUtc $oldTime -RawJson '{ not json' -DepFiles @('libbroken-bbbbbbbbbbbbbbbb.rlib')
    Set-Content -Path (Join-Path $local 'deps/orphan-cccccccccccccccc.rlib') -Value 'orphan'
    Set-Content -Path (Join-Path $local 'deps/README.txt') -Value 'keep'
    Set-Content -Path (Join-Path $local 'deps/unrelated-old.bin') -Value 'keep'

    $summary = Prune-SeedTarget -TargetPath $target
    Assert-Equal 2 $summary.IncrementalDirsRemoved 'both incremental dirs removed'
    Assert-Equal 4 $summary.DepsFilesRemoved 'only the 4 superseded dep files removed'
    Assert-Equal 2 $summary.FingerprintDirsRemoved 'only the 2 superseded fingerprint dirs removed'

    Assert-False (Test-Path (Join-Path $local 'incremental')) 'local incremental removed'
    Assert-False (Test-Path (Join-Path $nested 'incremental')) 'nested incremental removed'
    foreach ($gone in 'pangloss-1111111111111111', 'pangloss-1111111111111111.d', 'pangloss-1111111111111111.exe', 'libc_bs-9999999999999999.d') {
        Assert-False (Test-Path (Join-Path $local "deps/$gone")) "$gone pruned"
    }
    foreach ($kept in 'pangloss-2222222222222222', 'pangloss-2222222222222222.d', 'pangloss-2222222222222222.exe',
        'libserde-3333333333333333.rlib', 'libserde-4444444444444444.rmeta',
        'libpg_service-5555555555555555.rmeta', 'libpg_service-6666666666666666.rlib',
        'all-7777777777777777', 'all-8888888888888888', 'libc_bs-aaaaaaaaaaaaaaaa.d',
        'libbroken-bbbbbbbbbbbbbbbb.rlib', 'orphan-cccccccccccccccc.rlib', 'README.txt', 'unrelated-old.bin') {
        Assert-True (Test-Path (Join-Path $local "deps/$kept")) "$kept preserved"
    }
    Assert-False (Test-Path (Join-Path $local '.fingerprint/pg-cli-1111111111111111')) 'stale fp dir removed'
    Assert-True (Test-Path (Join-Path $local '.fingerprint/pg-cli-2222222222222222')) 'fresh fp dir kept'
    Assert-True (Test-Path (Join-Path $local '.fingerprint/broken-bbbbbbbbbbbbbbbb')) 'unreadable fp dir kept'
}

Test-Case 'Prune-SeedTarget preserves transitive meta.deps (incl. high-bit u64), dep-* build refs, partial corrupt dirs, and strict-mode optional fields' {
    $target = Join-Path $scratch ('prune-closure-' + [Guid]::NewGuid().ToString('N').Substring(0, 6))
    $local = Join-Path $target 'pg-test-local'
    New-Item -ItemType Directory -Force -Path (Join-Path $local 'deps') | Out-Null

    $oldTime = [DateTime]::new(2026, 12, 1, 0, 0, 0, [DateTimeKind]::Utc)
    $newTime = [DateTime]::new(2026, 12, 19, 0, 0, 0, [DateTimeKind]::Utc)

    # High-bit u64 (>= 2^63) has its last little-endian byte >= 0x80 for 2-hop transitive meta.deps closure.
    $hop2OldMarker = '01020304050607ff'
    $hop2OldVal = Convert-MarkerHexToUInt64 -MarkerHex $hop2OldMarker
    Assert-True ($hop2OldVal -ge ([uint64]1 -shl 63)) "test value has high bit set: $hop2OldVal"
    Add-FakeUnit -ProfileDir $local -Pkg 'tempfile' -Hash '1010101010101010' -Unit 'lib-tempfile' -WhenUtc $oldTime -MarkerHex $hop2OldMarker -DepFiles @('libtempfile-1010101010101010.rlib')
    Add-FakeUnit -ProfileDir $local -Pkg 'tempfile' -Hash '2020202020202020' -Unit 'lib-tempfile' -WhenUtc $newTime -MarkerHex 'aaaaaaaaaaaaaaaa' -DepFiles @('libtempfile-2020202020202020.rlib')
    # Unused older version of tempfile should still be pruned.
    Add-FakeUnit -ProfileDir $local -Pkg 'tempfile' -Hash '0909090909090909' -Unit 'lib-tempfile' -WhenUtc $oldTime -MarkerHex 'bbbbbbbbbbbbbbbb' -DepFiles @('libtempfile-0909090909090909.rlib')

    $hop1OldMarker = '1122334455667788'
    $hop1OldVal = Convert-MarkerHexToUInt64 -MarkerHex $hop1OldMarker
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-service' -Hash '3030303030303030' -Unit 'lib-pg_service' -WhenUtc $oldTime -MarkerHex $hop1OldMarker -Deps @($hop2OldVal) -DepFiles @('libpg_service-3030303030303030.rlib')
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-service' -Hash '4040404040404040' -Unit 'lib-pg_service' -WhenUtc $newTime -MarkerHex 'cccccccccccccccc' -DepFiles @('libpg_service-4040404040404040.rlib')

    # Kept leaf references hop1-old via a different profile so it initially survives and pulls in hop1-old -> hop2-old.
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-cli' -Hash '5050505050505050' -Unit 'bin-pangloss' -WhenUtc $newTime -ProfileId 999 -Deps @($hop1OldVal) -DepFiles @('pangloss-5050505050505050')

    # dep-* reference to build/<pkg>-<hash>/ keeps the older build-script fp dir (and its transitive meta.deps!).
    $bsDepMarker = 'deadbeefcafeba99'
    $bsDepVal = Convert-MarkerHexToUInt64 -MarkerHex $bsDepMarker
    Add-FakeUnit -ProfileDir $local -Pkg 'cc' -Hash '6060606060606060' -Unit 'lib-cc' -WhenUtc $oldTime -MarkerHex $bsDepMarker -DepFiles @('libcc-6060606060606060.rlib')
    Add-FakeUnit -ProfileDir $local -Pkg 'cc' -Hash '6161616161616161' -Unit 'lib-cc' -WhenUtc $newTime -MarkerHex 'dddddddddddddddd' -DepFiles @('libcc-6161616161616161.rlib')
    Add-FakeUnit -ProfileDir $local -Pkg 'serde' -Hash '7070707070707070' -Unit 'run-build-script-build-script-build' -WhenUtc $oldTime -Deps @($bsDepVal) -DepFiles @('serde_bs-7070707070707070.d')
    Add-FakeUnit -ProfileDir $local -Pkg 'serde' -Hash '7171717171717171' -Unit 'run-build-script-build-script-build' -WhenUtc $newTime -DepFiles @('serde_bs-7171717171717171.d')
    Add-FakeUnit -ProfileDir $local -Pkg 'serde' -Hash '7272727272727272' -Unit 'lib-serde' -WhenUtc $newTime -DepFileName 'dep-lib-serde' -DepFileContent "/stable/rust/target/pg-test-local/build/serde-7070707070707070/out/private.rs`0" -DepFiles @('libserde-7272727272727272.rlib')

    # Multi-JSON fp dir with 1 corrupt + 1 valid JSON goes strictly to unclassified and must NOT shadow the older valid hash.
    Add-FakeUnit -ProfileDir $local -Pkg 'mixed' -Hash '8080808080808080' -Unit 'lib-mixed' -WhenUtc $oldTime -DepFiles @('libmixed-8080808080808080.rlib')
    Add-FakeUnit -ProfileDir $local -Pkg 'mixed' -Hash '8181818181818181' -Unit 'lib-mixed' -WhenUtc $newTime -DepFiles @('libmixed-8181818181818181.rlib')
    Set-Content -Path (Join-Path $local '.fingerprint/mixed-8181818181818181/corrupt.json') -Value '{ bad json'

    # Minimal JSON omitting optional fields must not throw under Set-StrictMode -Version Latest.
    Add-FakeUnit -ProfileDir $local -Pkg 'minimal' -Hash '9090909090909090' -Unit 'lib-minimal' -WhenUtc $oldTime -RawJson '{}' -DepFiles @('libminimal-9090909090909090.rlib')

    # .rcgu.o / .rcgu.bc files must NOT be matched as crate hashes even if they contain a stale 16-hex hash.
    Set-Content -Path (Join-Path $local 'deps/tempfile-0909090909090909.0123456789abcdef.rcgu.o') -Value 'obj'
    Set-Content -Path (Join-Path $local 'deps/tempfile-0909090909090909.0123456789abcdef.rcgu.bc') -Value 'bc'

    $summary = & { Set-StrictMode -Version Latest; Prune-SeedTarget -TargetPath $target }
    Assert-Equal 1 $summary.DepsFilesRemoved 'only unreferenced tempfile-0909090909090909.rlib pruned'
    Assert-Equal 1 $summary.FingerprintDirsRemoved 'only unreferenced tempfile-0909090909090909 fp dir pruned'

    Assert-False (Test-Path (Join-Path $local 'deps/libtempfile-0909090909090909.rlib')) 'unreferenced old tempfile pruned'
    foreach ($kept in 'libtempfile-1010101010101010.rlib', 'libtempfile-2020202020202020.rlib',
        'libpg_service-3030303030303030.rlib', 'libpg_service-4040404040404040.rlib',
        'pangloss-5050505050505050', 'libcc-6060606060606060.rlib', 'libcc-6161616161616161.rlib',
        'serde_bs-7070707070707070.d', 'serde_bs-7171717171717171.d', 'libserde-7272727272727272.rlib',
        'libmixed-8080808080808080.rlib', 'libmixed-8181818181818181.rlib',
        'libminimal-9090909090909090.rlib',
        'tempfile-0909090909090909.0123456789abcdef.rcgu.o', 'tempfile-0909090909090909.0123456789abcdef.rcgu.bc') {
        Assert-True (Test-Path (Join-Path $local "deps/$kept")) "$kept preserved"
    }
}

Test-Case 'pg-test-local disables incremental compilation and pg.ps1 sets CARGO_INCREMENTAL=0 under sccache' {
    $cargoToml = Get-Content -Raw (Join-Path $PSScriptRoot '..\..\Cargo.toml')
    $block = [regex]::Match($cargoToml, '(?ms)^\[profile\.pg-test-local\]\s*(?<body>.*?)(?=^\[|\z)').Groups['body'].Value
    Assert-True ($block -match '(?m)^\s*incremental\s*=\s*false\s*$') 'pg-test-local sets incremental = false'
    Assert-True ($block -match '(?m)^\s*debug\s*=\s*false\s*$') 'pg-test-local sets debug = false (#1561)'
    $pg = Get-Content -Raw (Join-Path $PSScriptRoot '..\pg.ps1')
    Assert-False $pg.Contains('SCCACHE_ALLOW_INCREMENTAL') 'SCCACHE_ALLOW_INCREMENTAL removed'
    Assert-True $pg.Contains('if ($usedSccache) { $env:CARGO_INCREMENTAL = ''0'' }') 'CARGO_INCREMENTAL=0 set when sccache is active'
}

if ($reflinks) {
    Test-Case 'save prunes incremental and stale deps inside the snapshot without mutating the source target' -LinuxOnly 'seeds are Linux-only' {
        $repo = New-BuiltRepo
        $srcProfile = Join-Path $repo 'rust/target/pg-test-local'
        New-Item -ItemType Directory -Force -Path (Join-Path $srcProfile 'incremental/sess') | Out-Null
        Set-Content -Path (Join-Path $srcProfile 'incremental/sess/x') -Value 'dead'
        $oldTime = [DateTime]::new(2026, 12, 1, 0, 0, 0, [DateTimeKind]::Utc)
        $newTime = [DateTime]::new(2026, 12, 19, 0, 0, 0, [DateTimeKind]::Utc)
        Add-FakeUnit -ProfileDir $srcProfile -Pkg 'pg-cli' -Hash '1111111111111111' -Unit 'bin-pangloss' -WhenUtc $oldTime -DepFiles @('pangloss-1111111111111111')
        Add-FakeUnit -ProfileDir $srcProfile -Pkg 'pg-cli' -Hash '2222222222222222' -Unit 'bin-pangloss' -WhenUtc $newTime -DepFiles @('pangloss-2222222222222222')
        $sha = (& git -C $repo rev-parse HEAD)
        $msg = Save-BuildSeed -Root $repo
        Assert-True ($msg -match 'saved.*pruned 1 incremental, 1 dep, 1 fp') "message: $msg"
        $dir = Join-Path (Get-BuildSeedStore -Root $repo) $sha
        $snapProfile = Join-Path $dir 'target/pg-test-local'
        Assert-False (Test-Path (Join-Path $snapProfile 'incremental')) 'snapshot incremental removed'
        Assert-False (Test-Path (Join-Path $snapProfile 'deps/pangloss-1111111111111111')) 'snapshot stale dep removed'
        Assert-True (Test-Path (Join-Path $snapProfile 'deps/pangloss-2222222222222222')) 'snapshot fresh dep kept'
        # Source target is untouched.
        Assert-True (Test-Path (Join-Path $srcProfile 'incremental/sess/x')) 'source incremental untouched'
        Assert-True (Test-Path (Join-Path $srcProfile 'deps/pangloss-1111111111111111')) 'source stale dep untouched'
        # Recorded entry count matches the pruned snapshot, so restore passes its completeness check.
        $mf = Get-Content -Raw (Join-Path $dir 'MANIFEST.json') | ConvertFrom-Json
        Assert-Equal (Get-SeedEntryCount -Path (Join-Path $dir 'target')) ([long]$mf.target_entries) 'manifest matches pruned entry count'
    }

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

# ---- live prune of the producer's own target ----

function New-ProducerTree {
    <# A detached linked seed-main with an old and a new pangloss unit, a build output and an incremental dir. #>
    $repo = New-SeedRepo
    New-Item -ItemType Directory -Force -Path (Join-Path $repo '.stile') | Out-Null
    Set-Content -Path (Join-Path $repo '.stile/manifest.toml') -Value @('schema = 1', '[seed]', 'producer = "p"', 'worktree = "seed-main"', '[worktree]')
    & git -C $repo -c user.name=t -c user.email=t@t add -A
    & git -C $repo -c user.name=t -c user.email=t@t commit -q -m manifest
    & git -C $repo update-ref refs/remotes/origin/main HEAD
    $tree = Join-Path (Join-Path $scratch ('wt-' + [Guid]::NewGuid().ToString('N').Substring(0, 6))) 'seed-main'
    & git -C $repo worktree add -q --detach $tree
    $local = Join-Path $tree 'rust/target/pg-test-local'
    New-Item -ItemType Directory -Force -Path (Join-Path $local 'incremental/pg_cli-x'), (Join-Path $local 'build/pg-cli-3333333333333333/out') | Out-Null
    Set-Content -Path (Join-Path $local 'incremental/pg_cli-x/obj') -Value 'dead'
    Set-Content -Path (Join-Path $local 'build/pg-cli-3333333333333333/out/gen.rs') -Value 'generated'
    $old = [DateTime]::new(2026, 12, 1, 0, 0, 0, [DateTimeKind]::Utc)
    $new = [DateTime]::new(2026, 12, 19, 0, 0, 0, [DateTimeKind]::Utc)
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-cli' -Hash '1111111111111111' -Unit 'bin-pangloss' -WhenUtc $old -DepFiles @('pangloss-1111111111111111')
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-cli' -Hash '2222222222222222' -Unit 'bin-pangloss' -WhenUtc $new -DepFiles @('pangloss-2222222222222222')
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-cli' -Hash '3333333333333333' -Unit 'run-build-script-build-script-build' -WhenUtc $old -ProfileId 300 -DepFiles @('bs-3333333333333333.d')
    $tree
}

function Get-TreeListing {
    param([string]$Path)
    (& find -P $Path -printf '%P %s %T@\n' | Sort-Object) -join "`n"
}

Test-Case 'live prune removes superseded copies, keeps the newest and its build outputs, and lists them first' -LinuxOnly 'seeds are Linux-only' {
    $tree = New-ProducerTree
    $local = Join-Path $tree 'rust/target/pg-test-local'
    $list = Join-Path $scratch 'removed.txt'
    $plan = [System.Collections.Generic.List[string]]::new()
    $seen = $null
    $null = Prune-SeedTarget -TargetPath (Join-Path $tree 'rust/target') -DryRun -BeforeRemove { param($p) $script:planSeen = @($p | Where-Object Remove).Count }
    Assert-Equal 3 $script:planSeen 'the plan names incremental, one dep and one fingerprint'
    $out = & pwsh -NoProfile -File (Join-Path $PSScriptRoot '../build-seed.ps1') -Action prune -RepoRoot $tree -ListFile $list 2>&1 | Out-String
    Assert-Equal 0 $LASTEXITCODE "exit: $out"
    Assert-True ($out -match 'prune deps: remove 1 \([\d.]+ GiB\), keep 2') "deps line: $out"
    Assert-True ($out -match 'prune incremental: remove 1 ') "incremental line: $out"
    Assert-True ($out -match 'prune fingerprint: remove 1 .*keep 2') "fingerprint line: $out"
    Assert-True ($out -match 'largest groups(.|\n)*pg-test-local/deps/pangloss') "groups: $out"
    Assert-True ($out -match 'live prune removed 1 incremental, 1 dep, 1 fp') "summary: $out"
    Assert-Equal 3 @(Get-Content $list).Count 'the list names every removed path'
    foreach ($gone in 'deps/pangloss-1111111111111111', '.fingerprint/pg-cli-1111111111111111', 'incremental') {
        Assert-False (Test-Path (Join-Path $local $gone)) "$gone removed"
    }
    foreach ($kept in 'deps/pangloss-2222222222222222', 'deps/bs-3333333333333333.d', '.fingerprint/pg-cli-2222222222222222',
        '.fingerprint/pg-cli-3333333333333333', 'build/pg-cli-3333333333333333/out/gen.rs') {
        Assert-True (Test-Path (Join-Path $local $kept)) "$kept kept"
    }
}

Test-Case 'live prune -DryRun changes nothing, not even by creating a lock file' -LinuxOnly 'seeds are Linux-only' {
    $tree = New-ProducerTree
    $before = Get-TreeListing (Join-Path $tree 'rust/target')
    $out = Invoke-LiveSeedPrune -Root $tree -DryRun
    Assert-True ($out -match 'would remove 1 incremental, 1 dep, 1 fp') "message: $out"
    Assert-Equal $before (Get-TreeListing (Join-Path $tree 'rust/target')) 'no file added, removed or touched'
}

Test-Case 'live prune skips while another process holds a cargo lock, and holds the locks itself' -LinuxOnly 'seeds are Linux-only' {
    $tree = New-ProducerTree
    $local = Join-Path $tree 'rust/target/pg-test-local'
    foreach ($name in '.cargo-lock', '.cargo-build-lock', '.cargo-artifact-lock') {
        $lockFile = Join-Path $local $name
        $start = [Diagnostics.ProcessStartInfo]::new('flock')
        foreach ($a in $lockFile, 'sh', '-c', 'echo held; read x') { $start.ArgumentList.Add($a) }
        $start.RedirectStandardInput = $true; $start.RedirectStandardOutput = $true
        $holder = [Diagnostics.Process]::Start($start)
        try {
            Assert-Equal 'held' $holder.StandardOutput.ReadLine() 'the other process holds the lock'
            $out = Invoke-LiveSeedPrune -Root $tree
            Assert-True ($out -match 'live prune skipped \(another build holds a cargo lock') "$name message: $out"
            Assert-True (Test-Path (Join-Path $local 'deps/pangloss-1111111111111111')) 'nothing removed'
        } finally { $holder.StandardInput.Close(); $holder.WaitForExit() }
    }
    $held = Lock-SeedTarget -ProfileDirs @($local)
    try {
        & flock -n (Join-Path $local '.cargo-lock') true
        Assert-True ($LASTEXITCODE -ne 0) 'a second process cannot take the lock while the prune holds it'
    } finally { foreach ($h in $held) { $h.Dispose() } }
    & flock -n (Join-Path $local '.cargo-lock') true
    Assert-Equal 0 $LASTEXITCODE 'released afterwards'
}

Test-Case 'live prune refuses a foreign path, a tree that is not the producer, and symbolic links' -LinuxOnly 'seeds are Linux-only' {
    $tree = New-ProducerTree
    $other = New-ProducerTree
    $target = Join-Path $tree 'rust/target'
    $before = Get-TreeListing $target
    $msg = Get-Failure { Invoke-LiveSeedPrune -Root $tree -TargetPath (Join-Path $other 'rust/target') }
    Assert-True ($msg -match 'REFUSED .* is not ') "outside the tree: $msg"

    & git -C $tree checkout -q -b topic
    $msg = Get-Failure { Invoke-LiveSeedPrune -Root $tree }
    Assert-True ($msg -match 'REFUSED.*on a branch') "branch: $msg"
    & git -C $tree checkout -q --detach

    $renamed = Join-Path (Split-Path $other) 'agent-tree'
    & git -C $other worktree move $other $renamed
    $msg = Get-Failure { Invoke-LiveSeedPrune -Root $renamed }
    Assert-True ($msg -match 'REFUSED.*folder is not named seed-main') "another worktree: $msg"

    $main = Join-Path $scratch 'main-checkout/seed-main'
    New-Item -ItemType Directory -Force -Path (Join-Path $main '.stile') | Out-Null
    & git -C $main init -q
    Copy-Item (Join-Path $tree '.stile/manifest.toml') (Join-Path $main '.stile/manifest.toml')
    $msg = Get-Failure { Invoke-LiveSeedPrune -Root $main }
    Assert-True ($msg -match 'REFUSED.*main checkout') "main checkout: $msg"

    $outside = Join-Path $scratch ('outside-' + [Guid]::NewGuid().ToString('N').Substring(0, 6))
    New-Item -ItemType Directory -Force -Path $outside | Out-Null
    Set-Content -Path (Join-Path $outside 'precious') -Value 'x'
    foreach ($at in 'pg-test-local/deps/link', 'pg-test-local/.fingerprint/pg-cli-1111111111111111/link', 'debug') {
        $link = Join-Path $target $at
        New-Item -ItemType SymbolicLink -Path $link -Target $outside | Out-Null
        $msg = Get-Failure { Invoke-LiveSeedPrune -Root $tree }
        Assert-True ($msg -match 'REFUSED.*symbolic link') "$at : $msg"
        Remove-Item -LiteralPath $link -Force
    }
    $real = "$target.real"
    Move-Item -LiteralPath $target -Destination $real
    New-Item -ItemType SymbolicLink -Path $target -Target $real | Out-Null
    $msg = Get-Failure { Invoke-LiveSeedPrune -Root $tree }
    Assert-True ($msg -match 'REFUSED.*rust/target is a symbolic link') "linked target: $msg"
    Remove-Item -LiteralPath $target -Force
    Move-Item -LiteralPath $real -Destination $target
    # find -P does not notice a link above its starting point, so rust/ needs its own check.
    $rust = Join-Path $tree 'rust'
    Move-Item -LiteralPath $rust -Destination "$rust.real"
    New-Item -ItemType SymbolicLink -Path $rust -Target "$rust.real" | Out-Null
    $msg = Get-Failure { Invoke-LiveSeedPrune -Root $tree }
    Assert-True ($msg -match 'REFUSED.*/rust is a symbolic link') "linked rust: $msg"
    Remove-Item -LiteralPath $rust -Force
    Move-Item -LiteralPath "$rust.real" -Destination $rust
    Assert-True (Test-Path (Join-Path $outside 'precious')) 'nothing outside was touched'
    Assert-Equal @($before -split "`n" | ForEach-Object { ($_ -split ' ')[0] }).Count @((Get-TreeListing $target) -split "`n").Count 'nothing was removed'
}

Test-Case 'live prune holds the cargo locks until the last removal is done' -LinuxOnly 'seeds are Linux-only' {
    $tree = New-ProducerTree
    $local = Join-Path $tree 'rust/target/pg-test-local'
    $script:probes = [System.Collections.Generic.List[int]]::new()
    $real = ${function:Remove-SeedPruneItem}
    function Remove-SeedPruneItem {
        param($Item)
        foreach ($name in '.cargo-lock', '.cargo-build-lock', '.cargo-artifact-lock') {
            & flock -n (Join-Path $local $name) true
            $script:probes.Add($LASTEXITCODE)
        }
        & $real -Item $Item
    }
    $null = Invoke-LiveSeedPrune -Root $tree
    Assert-Equal 9 $script:probes.Count 'three locks probed at each of the three removals'
    Assert-Equal 0 @($script:probes | Where-Object { $_ -eq 0 }).Count 'no other process could take a lock during a removal'
}

Test-Case 'a used list supersedes units of an old profile, toolchain or dependency version, which newest-per-unit keeps' {
    $target = Join-Path $scratch ('used-' + [Guid]::NewGuid().ToString('N').Substring(0, 6))
    $local = Join-Path $target 'pg-test-local'
    $unlisted = Join-Path $target 'debug'
    $old = [DateTime]::new(2026, 12, 1, 0, 0, 0, [DateTimeKind]::Utc)
    $listed = [DateTime]::new(2026, 12, 10, 0, 0, 0, [DateTimeKind]::Utc)
    $later = [DateTime]::new(2026, 12, 19, 0, 0, 0, [DateTimeKind]::Utc)
    # Another profile value makes another key, so this old unit is the newest of its own.
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-cli' -Hash '1111111111111111' -Unit 'bin-pangloss' -WhenUtc $old -ProfileId 100 -DepFiles @('pangloss-1111111111111111')
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-cli' -Hash '2222222222222222' -Unit 'bin-pangloss' -WhenUtc $old -ProfileId 200 -DepFiles @('pangloss-2222222222222222')
    # A listed unit keeps what it depends on, and a unit built after the list is kept unlisted.
    Add-FakeUnit -ProfileDir $local -Pkg 'serde' -Hash '3333333333333333' -Unit 'lib-serde' -WhenUtc $old -MarkerHex '0102030405060708' -DepFiles @('libserde-3333333333333333.rlib')
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-service' -Hash '4444444444444444' -Unit 'lib-pg_service' -WhenUtc $old -Deps @((Convert-MarkerHexToUInt64 -MarkerHex '0102030405060708')) -DepFiles @('libpg_service-4444444444444444.rlib')
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-rules' -Hash '5555555555555555' -Unit 'lib-pg_rules' -WhenUtc $later -DepFiles @('libpg_rules-5555555555555555.rlib')
    Add-FakeUnit -ProfileDir $unlisted -Pkg 'pg-comment-hygiene' -Hash '6666666666666666' -Unit 'bin-hygiene' -WhenUtc $old -DepFiles @('hygiene-6666666666666666')
    $list = Join-Path $target '.pg-seed-used'
    Set-Content -Path $list -Value @('pg-test-local/2222222222222222', 'pg-test-local/4444444444444444')
    [IO.File]::SetLastWriteTimeUtc($list, $listed)

    $summary = Prune-SeedTarget -TargetPath $target
    Assert-Equal 1 $summary.DepsFilesRemoved 'only the unit of the old profile goes'
    Assert-False (Test-Path (Join-Path $local 'deps/pangloss-1111111111111111')) 'superseded profile removed'
    foreach ($kept in 'pangloss-2222222222222222', 'libserde-3333333333333333.rlib', 'libpg_service-4444444444444444.rlib', 'libpg_rules-5555555555555555.rlib') {
        Assert-True (Test-Path (Join-Path $local "deps/$kept")) "$kept kept"
    }
    Assert-True (Test-Path (Join-Path $unlisted 'deps/hygiene-6666666666666666')) 'a directory the list names nothing of keeps its newest'
}

Test-Case 'a hash listed under one profile directory does not put another one into by-use' {
    $target = Join-Path $scratch ('shared-' + [Guid]::NewGuid().ToString('N').Substring(0, 6))
    $local = Join-Path $target 'pg-test-local'
    $debug = Join-Path $target 'debug'
    $old = [DateTime]::new(2026, 12, 1, 0, 0, 0, [DateTimeKind]::Utc)
    Add-FakeUnit -ProfileDir $local -Pkg 'pg-wasm' -Hash '1111111111111111' -Unit 'doc-lib-pg_wasm' -WhenUtc $old -DepFiles @('pg_wasm-1111111111111111')
    Add-FakeUnit -ProfileDir $debug -Pkg 'pg-wasm' -Hash '1111111111111111' -Unit 'doc-lib-pg_wasm' -WhenUtc $old -DepFiles @('pg_wasm-1111111111111111')
    Add-FakeUnit -ProfileDir $debug -Pkg 'pg-cli' -Hash '2222222222222222' -Unit 'bin-pangloss' -WhenUtc $old -DepFiles @('pangloss-2222222222222222')
    $list = Join-Path $target '.pg-seed-used'
    Set-Content -Path $list -Value 'pg-test-local/1111111111111111'
    [IO.File]::SetLastWriteTimeUtc($list, $old.AddDays(1))
    $summary = Prune-SeedTarget -TargetPath $target
    Assert-Equal 0 $summary.DepsFilesRemoved 'debug/ keeps the newest of each unit'
}

Test-Case 'a list covering under half of the unit names keeps the newest of each and says so; an old generation does not count against it' {
    $target = Join-Path $scratch ('partial-' + [Guid]::NewGuid().ToString('N').Substring(0, 6))
    $local = Join-Path $target 'pg-test-local'
    $old = [DateTime]::new(2026, 12, 1, 0, 0, 0, [DateTimeKind]::Utc)
    # Three names, each in an old and a new profile: the new list covers half of the keys or less, and every name.
    foreach ($n in 1, 2, 3) {
        Add-FakeUnit -ProfileDir $local -Pkg "crate$n" -Hash "$n$n$n$n$($n)00000000000" -Unit "lib-crate$n" -WhenUtc $old -ProfileId 100 -DepFiles @("libcrate$n-$n$n$n$n$($n)00000000000.rlib")
        Add-FakeUnit -ProfileDir $local -Pkg "crate$n" -Hash "$n$n$n$n$($n)11111111111" -Unit "lib-crate$n" -WhenUtc $old -ProfileId 200 -DepFiles @("libcrate$n-$n$n$n$n$($n)11111111111.rlib")
        Add-FakeUnit -ProfileDir $local -Pkg "crate$n" -Hash "$n$n$n$n$($n)22222222222" -Unit "lib-crate$n" -WhenUtc $old -ProfileId 300 -DepFiles @("libcrate$n-$n$n$n$n$($n)22222222222.rlib")
    }
    $list = Join-Path $target '.pg-seed-used'
    Set-Content -Path $list -Value 'pg-test-local/1111111111111111'
    [IO.File]::SetLastWriteTimeUtc($list, $old.AddDays(1))
    $out = Prune-SeedTarget -TargetPath $target -DryRun 6>&1
    Assert-True (($out | Out-String) -match 'covers 1 of 3 unit names, so the newest of each unit is kept') "message: $($out | Out-String)"
    Assert-Equal 0 ($out | Select-Object -Last 1).DepsFilesRemoved 'a partial list removes nothing by use'
    Set-Content -Path $list -Value @('pg-test-local/1111111111111111', 'pg-test-local/2222211111111111', 'pg-test-local/3333311111111111')
    [IO.File]::SetLastWriteTimeUtc($list, $old.AddDays(1))
    Assert-Equal 6 (Prune-SeedTarget -TargetPath $target).DepsFilesRemoved 'two old generations of three names go'
}

Test-Case 'the listing pass reads cargo''s unit log, and a failed pass leaves no list' -LinuxOnly 'seeds are Linux-only' {
    $repo = New-BuiltRepo
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'rust/tools') | Out-Null
    $pg = Join-Path $repo 'rust/tools/pg.ps1'
    Set-Content -Path $pg -Value @(
        'if ($env:CARGO_LOG -notmatch ''compiler::fingerprint=debug'' -or $env:PANGLOSS_WARM -ne ''off'' -or $env:PANGLOSS_FRESH_PROBE -ne ''off'') { exit 9 }'
        '[Console]::Error.WriteLine(''  1.5s DEBUG prepare_target: cargo::compiler::fingerprint: fingerprint at: /s/rust/target/pg-test-local/.fingerprint/serde-derive-0123456789abcdef/lib-serde_derive'')'
        'Write-Output ''0.1s DEBUG cargo::core::compiler::fingerprint: fingerprint at: /s/rust/target/wasm32-unknown-unknown/release/.fingerprint/pg-wasm-fedcba9876543210/lib-pg_wasm'''
        'exit 0')
    $list = Join-Path $repo 'rust/target/.pg-seed-used'
    $env:CARGO_LOG = 'mine'; $env:PANGLOSS_WARM = 'on'; $env:PANGLOSS_FRESH_PROBE = $null
    $out = Write-SeedUsedUnits -Root $repo -Modes @('-Mode test -CompileOnly')
    Assert-True ($out -match 'listed 2 units') "message: $out"
    Assert-Equal 'pg-test-local/0123456789abcdef wasm32-unknown-unknown/release/fedcba9876543210' ((@(Get-Content $list) | Sort-Object) -join ' ') 'units'
    Assert-Equal 'mine|on|' "$env:CARGO_LOG|$env:PANGLOSS_WARM|$env:PANGLOSS_FRESH_PROBE" 'the caller''s variables are restored'
    $env:CARGO_LOG = $null; $env:PANGLOSS_WARM = $null
    Remove-Item -LiteralPath $list -Force
    Set-Content -Path $pg -Value 'exit 3'
    $out = Write-SeedUsedUnits -Root $repo -Modes @('-Mode test -CompileOnly')
    Assert-True ($out -match 'NOT written \(pg.ps1 -Mode test -CompileOnly exited 3') "message: $out"
    Assert-False (Test-Path $list) 'no list'
}

Test-Case 'the list is renamed into place, never written through what is already at its path' -LinuxOnly 'seeds are Linux-only' {
    $repo = New-BuiltRepo
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'rust/tools') | Out-Null
    Set-Content -Path (Join-Path $repo 'rust/tools/pg.ps1') -Value "'fingerprint at: /s/rust/target/pg-test-local/.fingerprint/serde-0123456789abcdef/lib-serde'; exit 0"
    $outside = Join-Path $scratch 'outside-list'
    Set-Content -Path $outside -Value 'precious'
    $list = Join-Path $repo 'rust/target/.pg-seed-used'
    New-Item -ItemType SymbolicLink -Path $list -Target $outside | Out-Null
    $null = Write-SeedUsedUnits -Root $repo -Modes @('-Mode test -CompileOnly')
    Assert-Equal 'precious' (Get-Content $outside) 'nothing written through the link'
    Assert-Equal 'pg-test-local/0123456789abcdef' (Get-Content $list) 'the list is in place'
    Assert-False (Test-Path "$list.tmp") 'no temporary file left'
}

Test-Case 'the listing pass refuses a mode line without -CompileOnly and runs nothing' -LinuxOnly 'seeds are Linux-only' {
    $repo = New-BuiltRepo
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'rust/tools') | Out-Null
    $ran = Join-Path $scratch 'ran.txt'
    Set-Content -Path (Join-Path $repo 'rust/tools/pg.ps1') -Value "Set-Content -Path '$ran' -Value x; 'fingerprint at: /s/rust/target/pg-test-local/.fingerprint/serde-0123456789abcdef/x'; exit 0"
    $out = Write-SeedUsedUnits -Root $repo -Modes @('-Mode test -CompileOnly', '-Mode test')
    Assert-True ($out -match "NOT written \(mode line '-Mode test' has no -CompileOnly") "message: $out"
    Assert-False (Test-Path $ran) 'pg.ps1 was not run'
    Assert-False (Test-Path (Join-Path $repo 'rust/target/.pg-seed-used')) 'no list'
}

Test-Case 'produce deletes an earlier list before it builds, so a failed run leaves none' -LinuxOnly 'seeds are Linux-only' {
    $repo = New-BuiltRepo
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'rust/tools') | Out-Null
    Set-Content -Path (Join-Path $repo 'rust/tools/pg.ps1') -Value 'exit 3'
    $list = Join-Path $repo 'rust/target/.pg-seed-used'
    Set-Content -Path $list -Value 'pg-test-local/0123456789abcdef'
    $modes = Join-Path $scratch 'modes-stale.txt'
    Set-Content -Path $modes -Value '-Mode test -CompileOnly'
    $msg = Get-Failure { Invoke-BuildSeedProduce -Root $repo -File $modes }
    Assert-True ($msg -match 'produce FAILED') "message: $msg"
    Assert-False (Test-Path $list) 'the stale list is gone'
}

if ($reflinks) {
    Test-Case 'produce prunes the live target after saving, and a failed prune leaves the seed usable' -LinuxOnly 'seeds are Linux-only' {
        $tree = New-ProducerTree
        New-Item -ItemType Directory -Force -Path (Join-Path $tree 'rust/tools') | Out-Null
        # The listing pass reports the current pangloss and its build script, so the old-profile copy added here is unused.
        $unit = 'fingerprint at: /s/rust/target/pg-test-local/.fingerprint/pg-cli-'
        Set-Content -Path (Join-Path $tree 'rust/tools/pg.ps1') -Value "if (`$env:CARGO_LOG) { '$($unit)2222222222222222/x'; '$($unit)3333333333333333/x' }; exit 0"
        Add-FakeUnit -ProfileDir (Join-Path $tree 'rust/target/pg-test-local') -Pkg 'pg-cli' -Hash '4444444444444444' -Unit 'bin-pangloss' -ProfileId 999 -WhenUtc ([DateTime]::new(2026, 12, 2, 0, 0, 0, [DateTimeKind]::Utc)) -DepFiles @('pangloss-4444444444444444')
        & git -C $tree -c user.name=t -c user.email=t@t add -A -- rust/tools
        & git -C $tree -c user.name=t -c user.email=t@t commit -q -m producer
        & git -C $tree update-ref refs/remotes/origin/main HEAD
        $modes = Join-Path $scratch 'modes-prune.txt'
        Set-Content -Path $modes -Value '-Mode test -CompileOnly'
        $sha = (& git -C $tree rev-parse HEAD)
        $local = Join-Path $tree 'rust/target/pg-test-local'
        # The first removal in the live target goes through, the next one fails: the worst case is a half-pruned live target.
        $script = (Join-Path $PSScriptRoot '../build-seed.ps1')
        $fault = ". '$script'; `$real = `${function:Remove-SeedPruneItem}; `$script:n = 0; " +
            "function Remove-SeedPruneItem { param(`$Item) if (`$Item.Path.StartsWith('$tree/rust/') -and ++`$script:n -gt 1) { throw 'injected removal failure' }; & `$real -Item `$Item }; " +
            "Write-Host (Invoke-BuildSeedProduce -Root '$tree' -File '$modes')"
        $out = & pwsh -NoProfile -Command $fault 2>&1 | Out-String
        Assert-Equal 0 $LASTEXITCODE "a failed prune does not fail produce: $out"
        Assert-True ($out -match 'live prune FAILED \(injected removal failure\); the saved seed is unaffected') "message: $out"
        Assert-True ($out -match 'build seed: saved') "saved: $out"
        $stuck = Join-Path $local '.fingerprint/pg-cli-1111111111111111'
        Assert-True (Test-Path $stuck) 'the prune stopped part way'
        $seed = Join-Path (Get-BuildSeedStore -Root $tree) $sha
        Assert-True (Test-Path (Join-Path $seed 'target/pg-test-local/deps/pangloss-2222222222222222')) 'the seed holds the current unit'
        Assert-True (Test-Path (Join-Path $seed 'MANIFEST.json')) 'the seed is complete'
        Assert-False (Test-Path (Join-Path $seed 'target/pg-test-local/deps/pangloss-4444444444444444')) 'the seed holds one generation'
        $out = & pwsh -NoProfile -File $script -Action produce -RepoRoot $tree -ModesFile $modes 2>&1 | Out-String
        Assert-True ($out -match 'live prune removed') "the next run prunes what is left: $out"
        Assert-False (Test-Path $stuck) 'the stale fingerprint is gone'
    }
}

Remove-Item -Recurse -Force $scratch -ErrorAction SilentlyContinue
Write-TestSummary
