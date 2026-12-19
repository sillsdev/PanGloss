<#
  .SYNOPSIS
  Copy-on-write build seeds for rust/target: save one from a producer build, restore one into a new worktree.

  .DESCRIPTION
  A new worktree compiles every workspace crate, proc-macro, build script and test binary again; sccache serves only
  the third-party crates. A seed is a reflink snapshot of a fully built rust/target at one origin/main commit, so a
  worktree that starts from it recompiles only what differs.

  Store: <git common dir>/pangloss-build-seed/<sha>/ holding target/ (the snapshot), MANIFEST.json (sha, toolchain,
  the cargo variant directories, the modes that built it) and mtimes.tsv (the mtime of every tracked file when the
  build ran). Cargo decides freshness by comparing source mtimes with its dep-info outputs, and a fresh checkout stamps
  every source with the checkout time, so restore sets the recorded mtime on every tracked file that is identical
  between the seed's commit and HEAD. Changed files keep their checkout mtime and rebuild, with their dependents.
  Fingerprints name the stable path (pg.ps1 builds under bwrap), so the copy is valid in any worktree.

  Actions (-Action):
    save     snapshot rust/target of a clean HEAD that is on origin/main. A failure leaves no seed and exits 1. Eviction
             to the cap (PANGLOSS_BUILD_SEED_CAP, default 3, least recently used first) runs only after a successful save.
    restore  `.stile/on-worktree-new` runs this. Uses the seed for HEAD, else the nearest ancestor's within 50 commits
             with the same toolchain. No usable seed is a miss: one line, exit 0, cold worktree. A restore that was
             attempted and failed (no reflinks, corrupt manifest, git or copy error) removes what it copied, prints the
             cause and a fix hint, and exits 1.
    produce  the producer (stile follow-main): run each line of rust/tools/build-seed-modes.txt through pg.ps1, then save.
    list     print the seeds and the restore log.
  PANGLOSS_BUILD_SEED=0 opts out of save and restore (exit 0). Every restore appends a line to <store>/restore.log
  (time, result, seed sha, commits back, seconds, worktree) so the hit rate can be measured.

  .EXAMPLE
  pwsh -NoProfile -File rust/tools/build-seed.ps1 -Action produce
#>
[CmdletBinding()]
param(
    [ValidateSet('save', 'restore', 'produce', 'list')][string]$Action = 'list',
    [string]$RepoRoot = '',
    # produce only: a modes file other than rust/tools/build-seed-modes.txt.
    [string]$ModesFile = ''
)

$script:SeedHint = 'set PANGLOSS_BUILD_SEED=0 to skip seeding'
$script:SeedAncestorLimit = 50

function Get-SeedGit {
    param([string]$Root, [string[]]$GitArgs, [switch]$AllowFail)
    $out = & git -C $Root @GitArgs 2>&1
    if ($LASTEXITCODE -ne 0 -and -not $AllowFail) { throw "git $($GitArgs -join ' ') failed: $(($out | Out-String).Trim())" }
    if ($LASTEXITCODE -ne 0) { return $null }
    return ($out | Out-String).TrimEnd("`n")
}

function Test-BuildSeedDisabled { return ($env:PANGLOSS_BUILD_SEED -eq '0' -or -not $IsLinux) }

function Get-BuildSeedStore {
    param([string]$Root)
    $common = Get-SeedGit -Root $Root -GitArgs @('rev-parse', '--path-format=absolute', '--git-common-dir')
    return (Join-Path $common 'pangloss-build-seed')
}

function Get-SeedToolchain {
    param([string]$Root)
    $rustDir = Join-Path $Root 'rust'
    Push-Location $rustDir
    try {
        $v = & rustc -vV 2>&1
        $vCode = $LASTEXITCODE
        $sysroot = (& rustc --print sysroot 2>&1 | Out-String).Trim()
    } finally { Pop-Location }
    if ($vCode -ne 0) { throw "rustc -vV failed in ${rustDir}: $(($v | Out-String).Trim()); install the toolchain rustup names, or $script:SeedHint" }
    # The sysroot is part of the identity: cargo rebuilds every workspace crate when clippy-driver comes from another toolchain directory (stable-* versus a pinned 1.99.0-*), though rustc -vV reads the same.
    return ((($v | Where-Object { $_ -match '^(rustc|host|release|commit-hash|LLVM version)' }) -join '; ') + "; sysroot: $sysroot")
}

function Copy-SeedTree {
    param([string]$From, [string]$To)
    $out = & cp -a --reflink=always -- $From $To 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "seed copy needs a reflink-capable filesystem (btrfs or XFS) holding both $From and $To; cp said: $(($out | Out-String).Trim()); $script:SeedHint"
    }
}

function Get-TrackedFiles {
    param([string]$Root)
    $raw = & git -C $Root ls-files -z 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { throw "git ls-files failed: $($raw.Trim())" }
    return @($raw.TrimEnd("`n").Split([char]0, [StringSplitOptions]::RemoveEmptyEntries))
}

function Assert-SeedStablePath {
    <# A target built without the bwrap stable path names this worktree in its dep-info files and is useless elsewhere. #>
    param([string]$Root)
    $hit = & grep -rlF --include='*.d' -m1 -- $Root (Join-Path $Root 'rust/target') 2>$null | Select-Object -First 1
    if ($hit) {
        throw "save FAILED ($hit names $Root, so this target was not built under the stable path and would be invalid in other worktrees; build through pg.ps1 with bwrap available and PANGLOSS_STABLE_PATH unset, or $script:SeedHint)"
    }
}

function Get-SeedEntryCount {
    param([string]$Path)
    $n = & sh -c 'find "$1" -mindepth 1 -printf x | wc -c' sh $Path
    if ($LASTEXITCODE -ne 0) { throw "cannot count the entries of $Path" }
    return [long]("$n".Trim())
}

function Test-SeedInUse {
    <# A seed is in use while a restore that is still alive has an IN_USE.<pid> marker in it. #>
    param([string]$SeedDir)
    foreach ($m in @(Get-ChildItem -LiteralPath $SeedDir -Filter 'IN_USE.*' -Force -ErrorAction SilentlyContinue)) {
        $procId = $m.Name.Substring('IN_USE.'.Length)
        if ($procId -match '^\d+$' -and (Get-Process -Id ([int]$procId) -ErrorAction SilentlyContinue)) { return $true }
    }
    return $false
}

function Remove-SeedDirectory {
    param([string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { return }
    if ($IsWindows) { Remove-Item -LiteralPath $Path -Recurse -Force }
    else { & rm -rf -- $Path }
}

function Test-SeedProfileDir {
    param([string]$Path)
    foreach ($sub in 'incremental', '.fingerprint', 'deps') {
        if (Test-Path -LiteralPath (Join-Path $Path $sub) -PathType Container) { return $true }
    }
    return $false
}

function Get-SeedProfileDirs {
    <# Finds Cargo profile directories at target/<profile> or target/<triple>/<profile>. #>
    param([Parameter(Mandatory)][string]$TargetPath)
    if (-not (Test-Path -LiteralPath $TargetPath -PathType Container)) { return @() }
    $skip = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($s in 'tmp', 'nextest', '.fingerprint', 'deps', 'build', 'examples', 'incremental') { $null = $skip.Add($s) }
    $profiles = [System.Collections.Generic.List[string]]::new()
    foreach ($dir in [IO.Directory]::EnumerateDirectories($TargetPath)) {
        $name = [IO.Path]::GetFileName($dir)
        if ($name.StartsWith('.') -or $skip.Contains($name)) { continue }
        if (Test-SeedProfileDir -Path $dir) {
            $profiles.Add($dir)
            continue
        }
        foreach ($sub in [IO.Directory]::EnumerateDirectories($dir)) {
            $subName = [IO.Path]::GetFileName($sub)
            if ($subName.StartsWith('.') -or $skip.Contains($subName)) { continue }
            if (Test-SeedProfileDir -Path $sub) { $profiles.Add($sub) }
        }
    }
    return @($profiles)
}

function Prune-SeedTarget {
    <#
      Removes dead incremental/ directories and superseded hashed deps/ artifacts (plus their matching .fingerprint/ dirs)
      inside a seed target snapshot. For each unique Cargo unit identity recorded in .fingerprint/<pkg>-<hash>/*.json, only
      the newest hash (by invoked.timestamp, else json mtime) is kept; unchanged crates, distinct profiles/features,
      unhashed files, orphan hashes, and unreadable fingerprint entries are always preserved.
    #>
    param([Parameter(Mandatory)][string]$TargetPath)
    $incrRemoved = 0
    $depsRemoved = 0
    $fpRemoved = 0
    $fpDirRegex = [regex]'^(?<pkg>.+)-(?<hash>[0-9a-f]{16})$'
    $depsFileRegex = [regex]'^.+-(?<hash>[0-9a-f]{16})(?:\.[^-]+)?$'

    foreach ($profileDir in (Get-SeedProfileDirs -TargetPath $TargetPath)) {
        $incrDir = Join-Path $profileDir 'incremental'
        if (Test-Path -LiteralPath $incrDir -PathType Container) {
            Remove-SeedDirectory -Path $incrDir
            $incrRemoved++
        }

        $fpDir = Join-Path $profileDir '.fingerprint'
        $depsDir = Join-Path $profileDir 'deps'
        if (-not (Test-Path -LiteralPath $fpDir -PathType Container) -or -not (Test-Path -LiteralPath $depsDir -PathType Container)) {
            continue
        }

        $allFpHashes = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        $unclassified = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        $fpPathsByHash = @{}
        $groups = @{}

        foreach ($entry in [IO.Directory]::EnumerateDirectories($fpDir)) {
            $name = [IO.Path]::GetFileName($entry)
            $m = $fpDirRegex.Match($name)
            if (-not $m.Success) { continue }
            $pkg = $m.Groups['pkg'].Value
            $hash = $m.Groups['hash'].Value
            $null = $allFpHashes.Add($hash)
            if (-not $fpPathsByHash.ContainsKey($hash)) {
                $fpPathsByHash[$hash] = [System.Collections.Generic.List[string]]::new()
            }
            $fpPathsByHash[$hash].Add($entry)

            $jsonFiles = @([IO.Directory]::EnumerateFiles($entry, '*.json'))
            if ($jsonFiles.Count -eq 0) {
                $null = $unclassified.Add($hash)
                continue
            }

            $invPath = Join-Path $entry 'invoked.timestamp'
            $invTicks = if ([IO.File]::Exists($invPath)) { [IO.FileInfo]::new($invPath).LastWriteTimeUtc.Ticks } else { $null }
            $classified = $false

            foreach ($jsonPath in $jsonFiles) {
                try {
                    $meta = [IO.File]::ReadAllText($jsonPath) | ConvertFrom-Json -ErrorAction Stop
                } catch {
                    $null = $unclassified.Add($hash)
                    continue
                }
                if ($null -eq $meta) {
                    $null = $unclassified.Add($hash)
                    continue
                }
                $ticks = if ($null -ne $invTicks) { $invTicks } else { [IO.FileInfo]::new($jsonPath).LastWriteTimeUtc.Ticks }
                $unit = [IO.Path]::GetFileNameWithoutExtension($jsonPath)
                $rustflags = if ($null -ne $meta.rustflags) {
                    ConvertTo-Json -InputObject @($meta.rustflags) -Compress
                } else {
                    'null'
                }
                $key = "{0}`0{1}`0{2}`0{3}`0{4}`0{5}`0{6}`0{7}`0{8}`0{9}`0{10}" -f `
                    $pkg, $unit, $meta.rustc, $meta.features, $meta.declared_features, `
                    $meta.target, $meta.profile, $meta.path, $rustflags, $meta.config, $meta.compile_kind
                if (-not $groups.ContainsKey($key)) {
                    $groups[$key] = [System.Collections.Generic.List[object]]::new()
                }
                $groups[$key].Add([PSCustomObject]@{ Ticks = $ticks; Hash = $hash })
                $classified = $true
            }

            if (-not $classified) { $null = $unclassified.Add($hash) }
        }

        $keepHashes = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        foreach ($h in $unclassified) { $null = $keepHashes.Add($h) }
        foreach ($items in $groups.Values) {
            if ($items.Count -eq 1) {
                $null = $keepHashes.Add($items[0].Hash)
            } else {
                $best = $items[0]
                for ($i = 1; $i -lt $items.Count; $i++) {
                    $cur = $items[$i]
                    if ($cur.Ticks -gt $best.Ticks -or ($cur.Ticks -eq $best.Ticks -and [string]::CompareOrdinal($cur.Hash, $best.Hash) -gt 0)) {
                        $best = $cur
                    }
                }
                $null = $keepHashes.Add($best.Hash)
            }
        }

        $staleHashes = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        foreach ($h in $allFpHashes) {
            if (-not $keepHashes.Contains($h)) { $null = $staleHashes.Add($h) }
        }
        if ($staleHashes.Count -eq 0) { continue }

        foreach ($filePath in [IO.Directory]::EnumerateFiles($depsDir)) {
            $fname = [IO.Path]::GetFileName($filePath)
            $dm = $depsFileRegex.Match($fname)
            if (-not $dm.Success) { continue }
            if ($staleHashes.Contains($dm.Groups['hash'].Value)) {
                [IO.File]::Delete($filePath)
                $depsRemoved++
            }
        }
        foreach ($h in $staleHashes) {
            foreach ($fpPath in $fpPathsByHash[$h]) {
                Remove-SeedDirectory -Path $fpPath
                $fpRemoved++
            }
        }
    }

    return [PSCustomObject]@{
        IncrementalDirsRemoved = $incrRemoved
        DepsFilesRemoved       = $depsRemoved
        FingerprintDirsRemoved = $fpRemoved
    }
}

function Save-BuildSeed {
    param([string]$Root)
    if (Test-BuildSeedDisabled) { return 'build seed: not saved (disabled here)' }
    $sha = Get-SeedGit -Root $Root -GitArgs @('rev-parse', 'HEAD')
    $store = Get-BuildSeedStore -Root $Root
    $dest = Join-Path $store $sha
    if (Test-Path (Join-Path $dest 'MANIFEST.json')) { return "build seed: already saved $($sha.Substring(0, 12))" }
    if (-not (Test-Path (Join-Path $Root 'rust/target'))) { throw "save FAILED (rust/target does not exist; build first, or $script:SeedHint)" }
    if (Get-SeedGit -Root $Root -GitArgs @('status', '--porcelain')) {
        throw "save FAILED (the worktree has changes, so the build may not match $($sha.Substring(0, 12)); a producer builds a clean checkout. If pg.ps1's rustfmt reflowed a file, main needs that reflow committed)"
    }
    $null = Get-SeedGit -Root $Root -GitArgs @('rev-parse', '--verify', 'refs/remotes/origin/main')
    & git -C $Root merge-base --is-ancestor HEAD refs/remotes/origin/main 2>$null
    if ($LASTEXITCODE -ne 0) {
        throw "save FAILED (HEAD $($sha.Substring(0, 12)) is not on origin/main; only main commits are seeded)"
    }
    Assert-SeedStablePath -Root $Root
    $toolchain = Get-SeedToolchain -Root $Root
    New-Item -ItemType Directory -Force -Path $store | Out-Null
    $tmp = Join-Path $store ".tmp-$sha-$PID"
    $pruned = $null
    try {
        New-Item -ItemType Directory -Force -Path $tmp | Out-Null
        Copy-SeedTree -From (Join-Path $Root 'rust/target') -To (Join-Path $tmp 'target')
        $pruned = Prune-SeedTarget -TargetPath (Join-Path $tmp 'target')
        $lines = [System.Collections.Generic.List[string]]::new()
        foreach ($f in (Get-TrackedFiles -Root $Root)) {
            $p = Join-Path $Root $f
            $fi = [IO.FileInfo]::new($p)
            if ($fi.Exists -and -not $fi.LinkTarget) { $lines.Add("$($fi.LastWriteTimeUtc.Ticks)`t$f") }
        }
        [IO.File]::WriteAllLines((Join-Path $tmp 'mtimes.tsv'), $lines)
        $entries = Get-SeedEntryCount -Path (Join-Path $tmp 'target')
        $variants = @(Get-ChildItem -Directory (Join-Path $tmp 'target') | ForEach-Object Name | Sort-Object)
        $manifest = [ordered]@{
            schema = 2; sha = $sha; target_entries = $entries; saved_utc = [DateTime]::UtcNow.ToString('o'); toolchain = $toolchain
            variants = $variants; modes = @("$env:PANGLOSS_BUILD_SEED_MODES" -split ';' | Where-Object { $_ }); tracked_files = $lines.Count
        }
        ($manifest | ConvertTo-Json -Depth 4) | Set-Content -Path (Join-Path $tmp 'MANIFEST.json') -Encoding utf8
        Set-Content -Path (Join-Path $tmp 'USED') -Value ([DateTime]::UtcNow.ToString('o'))
        Remove-SeedDirectory -Path $dest
        Move-Item -LiteralPath $tmp -Destination $dest
    } catch {
        Remove-SeedDirectory -Path $tmp
        throw
    }
    # Evict only after the new seed is in place.
    $cap = if ($env:PANGLOSS_BUILD_SEED_CAP -match '^\d+$' -and [int]$env:PANGLOSS_BUILD_SEED_CAP -ge 1) { [int]$env:PANGLOSS_BUILD_SEED_CAP } else { 3 }
    $seeds = @(Get-ChildItem -Directory $store | Where-Object { $_.Name -match '^[0-9a-f]{40}$' -and $_.Name -ne $sha } |
        Sort-Object { (Get-Item (Join-Path $_.FullName 'USED') -ErrorAction SilentlyContinue).LastWriteTimeUtc })
    $evicted = 0
    $kept = $seeds.Count + 1
    foreach ($candidate in $seeds) {
        if ($kept -le $cap) { break }
        if (Test-SeedInUse -SeedDir $candidate.FullName) { continue }  # a restore is reading it; the cap is soft
        # Rename first so a restore that starts now fails its completeness check instead of reading a half-deleted seed, then look again for a marker.
        $gone = Join-Path $store ".del-$($candidate.Name)-$PID"
        Move-Item -LiteralPath $candidate.FullName -Destination $gone
        if (Test-SeedInUse -SeedDir $gone) { Move-Item -LiteralPath $gone -Destination $candidate.FullName; continue }
        Remove-SeedDirectory -Path $gone
        $evicted++
        $kept--
    }
    $pruneNote = if ($pruned -and ($pruned.IncrementalDirsRemoved -gt 0 -or $pruned.DepsFilesRemoved -gt 0 -or $pruned.FingerprintDirsRemoved -gt 0)) {
        "; pruned $($pruned.IncrementalDirsRemoved) incremental, $($pruned.DepsFilesRemoved) dep, $($pruned.FingerprintDirsRemoved) fp"
    } else { '' }
    return "build seed: saved $($sha.Substring(0, 12)) ($($variants -join ', '); $($lines.Count) tracked files; evicted $evicted$pruneNote)"
}

function Write-SeedLog {
    param([string]$Store, [string]$Result, [string]$Seed, $Back, [double]$Seconds, [string]$Worktree)
    try {
        New-Item -ItemType Directory -Force -Path $Store | Out-Null
        $line = "{0}`t{1}`t{2}`t{3}`t{4:N1}`t{5}" -f [DateTime]::UtcNow.ToString('s'), $Result, $Seed, $Back, $Seconds, $Worktree
        Add-Content -Path (Join-Path $Store 'restore.log') -Value $line
    } catch { }  # the log is a measurement aid; never fail a restore over it
}

function Restore-BuildSeed {
    param([string]$Root)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    if (Test-BuildSeedDisabled) { return 'build seed: miss (disabled here)' }
    $store = Get-BuildSeedStore -Root $Root
    $target = Join-Path $Root 'rust/target'
    $miss = {
        param($why)
        Write-SeedLog -Store $store -Result 'miss' -Seed '-' -Back '-' -Seconds $clock.Elapsed.TotalSeconds -Worktree $Root
        return "build seed: miss ($why)"
    }
    if (Test-Path $target) { return (& $miss 'rust/target already exists') }
    if (-not (Test-Path $store)) { return (& $miss 'no seeds saved yet') }
    $head = Get-SeedGit -Root $Root -GitArgs @('rev-parse', 'HEAD')
    $revs = @((Get-SeedGit -Root $Root -GitArgs @('rev-list', "--max-count=$($script:SeedAncestorLimit + 1)", $head)) -split "`n")
    $back = -1
    for ($i = 0; $i -lt $revs.Count; $i++) {
        if (Test-Path (Join-Path $store $revs[$i] 'MANIFEST.json')) { $back = $i; break }
    }
    if ($back -lt 0) { return (& $miss "no seed for HEAD or its $($script:SeedAncestorLimit) nearest ancestors") }
    $seedSha = $revs[$back]
    $seedDir = Join-Path $store $seedSha
    $marker = $null
    try {
        try { $manifest = Get-Content -Raw (Join-Path $seedDir 'MANIFEST.json') | ConvertFrom-Json -ErrorAction Stop }
        catch { throw "the manifest $(Join-Path $seedDir 'MANIFEST.json') is corrupt ($($_.Exception.Message)); delete $seedDir" }
        if ($manifest.sha -ne $seedSha) { throw "the manifest in $seedDir names $($manifest.sha); delete $seedDir" }
        if ($manifest.schema -ne 2) { return (& $miss "seed $($seedSha.Substring(0, 12)) has manifest schema $($manifest.schema), this script reads 2") }
        $toolchain = Get-SeedToolchain -Root $Root
        if ($manifest.toolchain -ne $toolchain) { return (& $miss "toolchain differs from seed $($seedSha.Substring(0, 12))") }
        $changed = [System.Collections.Generic.HashSet[string]]::new()
        if ($back -gt 0) {
            $raw = & git -C $Root diff --name-only -z $seedSha $head 2>&1 | Out-String
            if ($LASTEXITCODE -ne 0) { throw "git diff $($seedSha.Substring(0, 12)) HEAD failed: $($raw.Trim())" }
            foreach ($c in $raw.TrimEnd("`n").Split([char]0, [StringSplitOptions]::RemoveEmptyEntries)) { $null = $changed.Add($c) }
        }
        $tsv = Join-Path $seedDir 'mtimes.tsv'
        if (-not (Test-Path $tsv)) { throw "$tsv is missing; delete $seedDir" }
        # Mark the seed in use so eviction skips it, then make sure it was not evicted between the lookup and the mark.
        $marker = Join-Path $seedDir "IN_USE.$PID"
        Set-Content -Path $marker -Value ([DateTime]::UtcNow.ToString('o'))
        if (-not (Test-Path (Join-Path $seedDir 'MANIFEST.json'))) { throw "seed $($seedSha.Substring(0, 12)) was evicted while the restore started; retry" }
        Copy-SeedTree -From (Join-Path $seedDir 'target') -To $target
        $copied = Get-SeedEntryCount -Path $target
        if ($copied -ne [long]$manifest.target_entries) {
            throw "the copy has $copied entries but the seed recorded $($manifest.target_entries) (the seed was changed or removed while it was read); delete $seedDir and let the producer save it again"
        }
        $stamped = 0
        foreach ($line in [IO.File]::ReadLines($tsv)) {
            $tab = $line.IndexOf("`t")
            if ($tab -lt 1) { throw "$tsv has a malformed line; delete $seedDir" }
            $f = $line.Substring($tab + 1)
            if ($changed.Contains($f)) { continue }
            $p = [IO.Path]::Combine($Root, $f)
            $fi = [IO.FileInfo]::new($p)
            if (-not $fi.Exists -or $fi.LinkTarget) { continue }
            $fi.LastWriteTimeUtc = [DateTime]::new([long]$line.Substring(0, $tab), [DateTimeKind]::Utc)
            $stamped++
        }
        if ($stamped -eq 0) { throw "no tracked file was stamped from $tsv; the mtime restore did nothing" }
        Set-Content -Path (Join-Path $seedDir 'USED') -Value ([DateTime]::UtcNow.ToString('o')) -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $marker -Force -ErrorAction SilentlyContinue
    } catch {
        Remove-SeedDirectory -Path $target
        if ($marker) { Remove-Item -LiteralPath $marker -Force -ErrorAction SilentlyContinue }
        throw "build seed: restore FAILED ($($_.Exception.Message); $script:SeedHint)"
    }
    $result = if ($back -eq 0) { 'exact' } else { "ancestor $back back" }
    Write-SeedLog -Store $store -Result $(if ($back -eq 0) { 'exact' } else { 'ancestor' }) -Seed $seedSha -Back $back -Seconds $clock.Elapsed.TotalSeconds -Worktree $Root
    return ('build seed: hit {0} {1} in {2:N1} s (stamped {3} files, {4} changed since the seed)' -f $result, $seedSha.Substring(0, 12), $clock.Elapsed.TotalSeconds, $stamped, $changed.Count)
}

function Get-ProducerModes {
    param([string]$Root, [string]$File = '')
    $file = if ($File) { $File } else { Join-Path $Root 'rust/tools/build-seed-modes.txt' }
    if (-not (Test-Path $file)) { throw "$file is missing; it lists the pg.ps1 argument lines the producer runs" }
    $modes = @(Get-Content $file | ForEach-Object { $_.Trim() } | Where-Object { $_ -and -not $_.StartsWith('#') })
    if ($modes.Count -eq 0) { throw "$file lists no modes" }
    return $modes
}

function Invoke-BuildSeedProduce {
    param([string]$Root, [string]$File = '')
    $modes = Get-ProducerModes -Root $Root -File $File
    $env:PANGLOSS_BUILD_SEED_MODES = ($modes -join ';')
    # A producer builds a commit CI already gated and must leave the tree clean: pg.ps1 skips rustfmt and hygiene on this flag.
    $env:STILE_SEED_PRODUCER = '1'
    # A cached clippy verdict would skip clippy in test mode and leave its artifacts out of the seed.
    $env:PANGLOSS_LINT_CACHE = 'off'
    $produceClock = [Diagnostics.Stopwatch]::StartNew()
    Push-Location $Root
    try {
        foreach ($m in $modes) {
            Write-Host ("[build-seed] {0:HH:mm:ss}Z +{1:N0}s start pg.ps1 {2}" -f [DateTime]::UtcNow, $produceClock.Elapsed.TotalSeconds, $m)
            $stepClock = [Diagnostics.Stopwatch]::StartNew()
            $args = @($m -split '\s+')
            & pwsh -NoProfile -File (Join-Path $Root 'rust/tools/pg.ps1') @args
            Write-Host ("[build-seed] {0:HH:mm:ss}Z +{1:N0}s end pg.ps1 {2} ({3:N0} s, exit {4}; slot waits are in the pg-runs.jsonl receipt)" -f [DateTime]::UtcNow, $produceClock.Elapsed.TotalSeconds, $m, $stepClock.Elapsed.TotalSeconds, $LASTEXITCODE)
            if ($LASTEXITCODE -ne 0) { throw "produce FAILED: pg.ps1 $m exited $LASTEXITCODE; no seed was saved (the list is rust/tools/build-seed-modes.txt)" }
        }
    } finally { Pop-Location }
    $saveClock = [Diagnostics.Stopwatch]::StartNew()
    $saved = Save-BuildSeed -Root $Root
    Write-Host ("[build-seed] {0:HH:mm:ss}Z +{1:N0}s save took {2:N0} s" -f [DateTime]::UtcNow, $produceClock.Elapsed.TotalSeconds, $saveClock.Elapsed.TotalSeconds)
    return $saved
}

if ($MyInvocation.InvocationName -eq '.') { return }
$RepoRoot = if ($RepoRoot) { (Resolve-Path $RepoRoot).Path } else { (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path }
try {
    switch ($Action) {
        'save' { Write-Host (Save-BuildSeed -Root $RepoRoot) }
        'restore' { Write-Host (Restore-BuildSeed -Root $RepoRoot) }
        'produce' { Write-Host (Invoke-BuildSeedProduce -Root $RepoRoot -File $ModesFile) }
        'list' {
            $store = Get-BuildSeedStore -Root $RepoRoot
            if (Test-Path $store) {
                Get-ChildItem -Directory $store | Where-Object { $_.Name -match '^[0-9a-f]{40}$' } | ForEach-Object {
                    $mf = Get-Content -Raw (Join-Path $_.FullName 'MANIFEST.json') | ConvertFrom-Json
                    "{0}  saved {1}  variants {2}" -f $_.Name, $mf.saved_utc, ($mf.variants -join ',')
                }
                $log = Join-Path $store 'restore.log'
                if (Test-Path $log) { Write-Host '-- restore.log (utc, result, seed, back, s, worktree)'; Get-Content $log -Tail 20 }
            } else { Write-Host "no seeds ($store does not exist)" }
        }
    }
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
exit 0
