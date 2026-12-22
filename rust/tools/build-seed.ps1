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
    prune    prune the live rust/target of the seed producer's tree with the snapshot's rules, holding cargo's own target
             locks; -DryRun removes and creates nothing. -ListFile writes every path it removes. Refused for any other tree
             or a symlinked target; skipped with one line when a build holds a lock.
    restore  `.stile/on-worktree-new` runs this. Uses the seed for HEAD, else the nearest ancestor's within 50 commits
             with the same toolchain. No usable seed is a miss: one line, exit 0, cold worktree. A restore that was
             attempted and failed (no reflinks, corrupt manifest, git or copy error) removes what it copied, prints the
             cause and a fix hint, and exits 1.
    produce  the producer (stile follow-main): run each line of rust/tools/build-seed-modes.txt through pg.ps1, run them
             again to list the units cargo uses (rust/target/.pg-seed-used), save, then prune the live target. A failed
             prune is printed and does not fail the run; the seed is already saved.
    list     print the seeds and the restore log.
  PANGLOSS_BUILD_SEED=0 opts out of save and restore (exit 0). Every restore appends a line to <store>/restore.log
  (time, result, seed sha, commits back, seconds, worktree) so the hit rate can be measured.

  .EXAMPLE
  pwsh -NoProfile -File rust/tools/build-seed.ps1 -Action produce
#>
[CmdletBinding()]
param(
    [ValidateSet('save', 'restore', 'produce', 'prune', 'list')][string]$Action = 'list',
    # prune only.
    [switch]$DryRun,
    [string]$ListFile = '',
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

function Remove-SeedPruneItem {
    <# Removes one planned file or directory and fails if it is still there: rm's failure is otherwise silent. #>
    param([Parameter(Mandatory)]$Item)
    if ($Item.IsDirectory) { Remove-SeedDirectory -Path $Item.Path } else { [IO.File]::Delete($Item.Path) }
    if (Test-Path -LiteralPath $Item.Path) { throw "could not remove $($Item.Path)" }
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

function Get-JsonRawPropertyText {
    <# Reads an optional JSON property as its raw JSON text, returning '' if absent (safe under Set-StrictMode -Version Latest). #>
    param([System.Text.Json.JsonElement]$Element, [string]$Name)
    $prop = [System.Text.Json.JsonElement]::new()
    if ($Element.ValueKind -eq [System.Text.Json.JsonValueKind]::Object -and $Element.TryGetProperty($Name, [ref]$prop)) {
        return $prop.GetRawText()
    }
    return ''
}

function Convert-UInt64ToLeHex {
    param([uint64]$Value)
    $bytes = [byte[]]::new(8)
    [System.Buffers.Binary.BinaryPrimitives]::WriteUInt64LittleEndian($bytes, $Value)
    return [Convert]::ToHexString($bytes).ToLowerInvariant()
}

$script:SeedUsedFile = '.pg-seed-used'

function Get-SeedUsedUnits {
    <# The <profile dir>/<hash> units the producer's last listing pass asked cargo for, and when it was written; $null without one. #>
    param([Parameter(Mandatory)][string]$TargetPath)
    $path = Join-Path $TargetPath $script:SeedUsedFile
    if (-not [IO.File]::Exists($path)) { return $null }
    $units = [System.Collections.Generic.HashSet[string]]::new([string[]]@([IO.File]::ReadAllLines($path)), [StringComparer]::Ordinal)
    return [PSCustomObject]@{ Units = $units; Ticks = [IO.File]::GetLastWriteTimeUtc($path).Ticks }
}

# Prunes dead incremental/ dirs and superseded hashed deps/+.fingerprint/ entries in a seed target, keeping the transitive deps and build/ closures of the units the producer used (else of the newest per unit).
function Prune-SeedTarget {
    param(
        [Parameter(Mandatory)][string]$TargetPath,
        [switch]$DryRun,
        # The caller's locked profile directories; default: every profile under TargetPath.
        [string[]]$ProfileDirs,
        # Receives every planned item (removed and kept) before the first removal.
        [scriptblock]$BeforeRemove
    )
    $plan = [System.Collections.Generic.List[object]]::new()
    $addItem = {
        param([string]$Category, [string]$Path, [string]$Group, [bool]$Remove, [bool]$IsDirectory)
        $plan.Add([PSCustomObject]@{ Category = $Category; Path = $Path; Group = $Group; Remove = $Remove; IsDirectory = $IsDirectory })
    }
    $fpDirRegex = [regex]'^(?<pkg>.+)-(?<hash>[0-9a-f]{16})$'
    $depsFileRegex = [regex]'^.+-(?<hash>[0-9a-f]{16})(?:\.(?:d|rmeta|rlib|so|dylib|dll|a|pdb|exp|ilk|lib|exe))?$'
    $markerHexRegex = [regex]'^[0-9a-f]{16}$'
    $buildRefRegex = [regex]'build[\\/](?<pkg>[^\\/]+)-(?<hash>[0-9a-f]{16})[\\/]'

    $used = Get-SeedUsedUnits -TargetPath $TargetPath
    if (-not $PSBoundParameters.ContainsKey('ProfileDirs')) { $ProfileDirs = @(Get-SeedProfileDirs -TargetPath $TargetPath) }
    foreach ($profileDir in $ProfileDirs) {
        $label = [IO.Path]::GetRelativePath($TargetPath, $profileDir)
        $incrDir = Join-Path $profileDir 'incremental'
        if (Test-Path -LiteralPath $incrDir -PathType Container) {
            & $addItem 'incremental' $incrDir "$label/incremental" $true $true
        }

        $fpDir = Join-Path $profileDir '.fingerprint'
        $depsDir = Join-Path $profileDir 'deps'
        if (-not (Test-Path -LiteralPath $fpDir -PathType Container) -or -not (Test-Path -LiteralPath $depsDir -PathType Container)) {
            continue
        }

        $allFpHashes = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        $unclassified = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        $fpPathsByHash = @{}
        $fpHashesByMarker = @{}
        $depMarkersByHash = @{}
        $groups = @{}
        $hashesByName = @{}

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
            $dirCandidates = [System.Collections.Generic.List[object]]::new()
            $dirCorrupt = $false

            foreach ($jsonPath in $jsonFiles) {
                $doc = $null
                try {
                    $doc = [System.Text.Json.JsonDocument]::Parse([IO.File]::ReadAllText($jsonPath))
                    $root = $doc.RootElement
                    if ($root.ValueKind -ne [System.Text.Json.JsonValueKind]::Object) {
                        $dirCorrupt = $true
                        continue
                    }
                    $unit = [IO.Path]::GetFileNameWithoutExtension($jsonPath)
                    $markerPath = Join-Path $entry $unit
                    if ([IO.File]::Exists($markerPath)) {
                        $markerText = [IO.File]::ReadAllText($markerPath).Trim()
                        if ($markerHexRegex.IsMatch($markerText)) {
                            if (-not $fpHashesByMarker.ContainsKey($markerText)) {
                                $fpHashesByMarker[$markerText] = [System.Collections.Generic.List[string]]::new()
                            }
                            $fpHashesByMarker[$markerText].Add($hash)
                        }
                    }

                    $depsElem = [System.Text.Json.JsonElement]::new()
                    if ($root.TryGetProperty('deps', [ref]$depsElem) -and $depsElem.ValueKind -eq [System.Text.Json.JsonValueKind]::Array) {
                        foreach ($depItem in $depsElem.EnumerateArray()) {
                            if ($depItem.ValueKind -eq [System.Text.Json.JsonValueKind]::Array -and $depItem.GetArrayLength() -ge 4) {
                                $u64Elem = $depItem[3]
                                [uint64]$depVal = 0
                                if ($u64Elem.ValueKind -eq [System.Text.Json.JsonValueKind]::Number -and $u64Elem.TryGetUInt64([ref]$depVal)) {
                                    $leHex = Convert-UInt64ToLeHex -Value $depVal
                                    if (-not $depMarkersByHash.ContainsKey($hash)) {
                                        $depMarkersByHash[$hash] = [System.Collections.Generic.List[string]]::new()
                                    }
                                    $depMarkersByHash[$hash].Add($leHex)
                                }
                            }
                        }
                    }

                    $ticks = if ($null -ne $invTicks) { $invTicks } else { [IO.FileInfo]::new($jsonPath).LastWriteTimeUtc.Ticks }
                    $key = "{0}`0{1}`0{2}`0{3}`0{4}`0{5}`0{6}`0{7}`0{8}`0{9}`0{10}" -f `
                        $pkg, $unit, `
                        (Get-JsonRawPropertyText -Element $root -Name 'rustc'), `
                        (Get-JsonRawPropertyText -Element $root -Name 'features'), `
                        (Get-JsonRawPropertyText -Element $root -Name 'declared_features'), `
                        (Get-JsonRawPropertyText -Element $root -Name 'target'), `
                        (Get-JsonRawPropertyText -Element $root -Name 'profile'), `
                        (Get-JsonRawPropertyText -Element $root -Name 'path'), `
                        (Get-JsonRawPropertyText -Element $root -Name 'rustflags'), `
                        (Get-JsonRawPropertyText -Element $root -Name 'config'), `
                        (Get-JsonRawPropertyText -Element $root -Name 'compile_kind')
                    $dirCandidates.Add([PSCustomObject]@{ Key = $key; Name = "$pkg/$unit"; Ticks = $ticks; Hash = $hash })
                } catch {
                    $dirCorrupt = $true
                } finally {
                    if ($null -ne $doc) { $doc.Dispose() }
                }
            }

            if ($dirCorrupt -or $dirCandidates.Count -eq 0) {
                $null = $unclassified.Add($hash)
                continue
            }
            foreach ($cand in $dirCandidates) {
                if (-not $groups.ContainsKey($cand.Key)) {
                    $groups[$cand.Key] = [System.Collections.Generic.List[object]]::new()
                }
                $groups[$cand.Key].Add([PSCustomObject]@{ Ticks = $cand.Ticks; Hash = $cand.Hash })
                if (-not $hashesByName.ContainsKey($cand.Name)) { $hashesByName[$cand.Name] = [System.Collections.Generic.List[string]]::new() }
                $hashesByName[$cand.Name].Add($cand.Hash)
            }
        }

        $keepHashes = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        $worklist = [System.Collections.Generic.Queue[string]]::new()
        foreach ($h in $unclassified) {
            if ($keepHashes.Add($h)) { $worklist.Enqueue($h) }
        }
        # A new profile, toolchain or dependency version changes the key, so only the used list supersedes it.
        $byUse = $false
        if ($null -ne $used) {
            $unitDir = $label.Replace('\', '/')
            # Counted by unit name, not key: an old generation doubles the keys but adds no name, while a partial log misses names.
            $covered = 0
            foreach ($hashes in $hashesByName.Values) {
                foreach ($h in $hashes) { if ($used.Units.Contains("$unitDir/$h")) { $covered++; break } }
            }
            $byUse = $covered -gt 0 -and $covered * 2 -ge $hashesByName.Count
            if (-not $byUse) { Write-Host "[build-seed] prune ${unitDir}: the used list covers $covered of $($hashesByName.Count) unit names, so the newest of each unit is kept" }
        }
        foreach ($items in $groups.Values) {
            if ($byUse) {
                foreach ($cand in $items) {
                    if (($used.Units.Contains("$unitDir/$($cand.Hash)") -or $cand.Ticks -gt $used.Ticks) -and $keepHashes.Add($cand.Hash)) { $worklist.Enqueue($cand.Hash) }
                }
                continue
            }
            $best = $items[0]
            for ($i = 1; $i -lt $items.Count; $i++) {
                $cur = $items[$i]
                if ($cur.Ticks -gt $best.Ticks -or ($cur.Ticks -eq $best.Ticks -and [string]::CompareOrdinal($cur.Hash, $best.Hash) -gt 0)) {
                    $best = $cur
                }
            }
            if ($keepHashes.Add($best.Hash)) { $worklist.Enqueue($best.Hash) }
        }

        # Expand kept hashes to their transitive closure across meta.deps and dep-* build/<pkg>-<hash>/ references.
        while ($worklist.Count -gt 0) {
            $curHash = $worklist.Dequeue()
            if ($depMarkersByHash.ContainsKey($curHash)) {
                foreach ($marker in $depMarkersByHash[$curHash]) {
                    if ($fpHashesByMarker.ContainsKey($marker)) {
                        foreach ($targetHash in $fpHashesByMarker[$marker]) {
                            if ($keepHashes.Add($targetHash)) { $worklist.Enqueue($targetHash) }
                        }
                    }
                }
            }
            if ($fpPathsByHash.ContainsKey($curHash)) {
                foreach ($fpPath in $fpPathsByHash[$curHash]) {
                    foreach ($depInfoPath in [IO.Directory]::EnumerateFiles($fpPath, 'dep-*')) {
                        $raw = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($depInfoPath))
                        foreach ($bm in $buildRefRegex.Matches($raw)) {
                            $buildHash = $bm.Groups['hash'].Value
                            if ($fpPathsByHash.ContainsKey($buildHash) -and $keepHashes.Add($buildHash)) {
                                $worklist.Enqueue($buildHash)
                            }
                        }
                    }
                }
            }
        }

        $staleHashes = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        foreach ($h in $allFpHashes) {
            if (-not $keepHashes.Contains($h)) { $null = $staleHashes.Add($h) }
        }
        foreach ($filePath in [IO.Directory]::EnumerateFiles($depsDir)) {
            $fname = [IO.Path]::GetFileName($filePath)
            $dm = $depsFileRegex.Match($fname)
            $stale = $dm.Success -and $staleHashes.Contains($dm.Groups['hash'].Value)
            & $addItem 'deps' $filePath "$label/deps/$($fname -replace '-[0-9a-f]{16}(?=\.|$)', '')" $stale $false
        }
        foreach ($h in $allFpHashes) {
            foreach ($fpPath in $fpPathsByHash[$h]) {
                $pkgName = $fpDirRegex.Match([IO.Path]::GetFileName($fpPath)).Groups['pkg'].Value
                & $addItem 'fingerprint' $fpPath "$label/.fingerprint/$pkgName" $staleHashes.Contains($h) $true
            }
        }
    }

    if ($BeforeRemove) { & $BeforeRemove $plan }
    $removals = @($plan | Where-Object Remove)
    if (-not $DryRun) {
        foreach ($item in $removals) { Remove-SeedPruneItem -Item $item }
    }

    return [PSCustomObject]@{
        IncrementalDirsRemoved = @($removals | Where-Object Category -EQ 'incremental').Count
        DepsFilesRemoved       = @($removals | Where-Object Category -EQ 'deps').Count
        FingerprintDirsRemoved = @($removals | Where-Object Category -EQ 'fingerprint').Count
    }
}

function Get-SeedPlanSizes {
    <# Disk bytes per path from one du run, so a hard link shared by two items counts once, for the item listed first. #>
    param([string[]]$Paths)
    $sizes = [System.Collections.Generic.Dictionary[string, long]]::new([StringComparer]::Ordinal)
    if (-not $Paths) { return $sizes }
    $list = New-TemporaryFile
    try {
        [IO.File]::WriteAllText($list.FullName, (($Paths -join "`0") + "`0"))
        $out = & du -s -0 -B1 "--files0-from=$($list.FullName)"
        if ($LASTEXITCODE -ne 0) { throw 'du failed while sizing the prune plan' }
        foreach ($rec in (($out -join "`n").Split([char]0, [StringSplitOptions]::RemoveEmptyEntries))) {
            $tab = $rec.IndexOf("`t")
            $sizes[$rec.Substring($tab + 1)] = [long]$rec.Substring(0, $tab)
        }
    } finally { Remove-Item -LiteralPath $list.FullName -Force }
    return $sizes
}

function Format-SeedPrunePlan {
    <# The counts and disk sizes per category, what is kept, and the largest groups to be removed. #>
    param($Plan, [int]$Top = 25)
    # Kept items are sized first, so a hard link shared with one is never reported as freed.
    $sizes = Get-SeedPlanSizes -Paths @(@($Plan | Where-Object { -not $_.Remove }) + @($Plan | Where-Object Remove) | ForEach-Object Path)
    $bytes = {
        param($Items)
        $sum = [long]0
        foreach ($i in $Items) { if ($sizes.ContainsKey($i.Path)) { $sum += $sizes[$i.Path] } }
        return $sum
    }
    $gib = { param([long]$n) '{0:N2} GiB' -f ($n / 1GB) }
    $lines = [System.Collections.Generic.List[string]]::new()
    foreach ($category in 'incremental', 'deps', 'fingerprint') {
        $of = @($Plan | Where-Object Category -EQ $category)
        $rm = @($of | Where-Object Remove)
        $keep = @($of | Where-Object { -not $_.Remove })
        $lines.Add(('{0}: remove {1} ({2}), keep {3} ({4})' -f $category, $rm.Count, (& $gib (& $bytes $rm)), $keep.Count, (& $gib (& $bytes $keep))))
    }
    $all = @($Plan | Where-Object Remove)
    $lines.Add(('total: remove {0} items ({1}); build/, examples/ and uplifted binaries are not touched' -f $all.Count, (& $gib (& $bytes $all))))
    if ($all.Count) {
        $lines.Add("largest groups to remove:")
        $all | Group-Object Group |
            ForEach-Object { [PSCustomObject]@{ Name = $_.Name; Count = $_.Count; Bytes = (& $bytes $_.Group) } } |
            Sort-Object Bytes -Descending | Select-Object -First $Top |
            ForEach-Object { $lines.Add(('  {0}  {1} x {2}' -f (& $gib $_.Bytes), $_.Count, $_.Name)) }
    }
    return @($lines)
}

function Assert-SeedProducerTree {
    <# The producer's tree is the linked, detached worktree named by [seed] worktree in its own .stile/manifest.toml. #>
    param([string]$Root)
    $manifest = Join-Path $Root '.stile/manifest.toml'
    $name = 'seed-main'
    if (-not (Test-Path -LiteralPath $manifest)) { throw "live prune REFUSED ($manifest is missing)" }
    $section = [regex]::Match((Get-Content -Raw $manifest), '(?ms)^\[seed\]\s*$(.*?)(?=^\[|\z)')
    if (-not $section.Success) { throw "live prune REFUSED ($manifest has no [seed] table)" }
    $named = [regex]::Match($section.Groups[1].Value, '(?m)^\s*worktree\s*=\s*"([^"]+)"')
    if ($named.Success) { $name = $named.Groups[1].Value }
    $dirs = (Get-SeedGit -Root $Root -GitArgs @('rev-parse', '--path-format=absolute', '--git-dir', '--git-common-dir', '--show-toplevel')) -split "`n"
    $why = if ([IO.Path]::GetFileName($dirs[2]) -cne $name) { "its folder is not named $name" }
    elseif ($dirs[2] -cne [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath($Root))) { 'it is not the top of a worktree' }
    elseif ($dirs[0] -ceq $dirs[1]) { 'it is the main checkout, not a linked worktree' }
    elseif ($null -ne (Get-SeedGit -Root $Root -GitArgs @('symbolic-ref', '-q', 'HEAD') -AllowFail)) { 'it is on a branch' }
    if ($why) { throw "live prune REFUSED ($Root is not the seed producer's tree: $why)" }
}

function Assert-SeedTargetUnlinked {
    <# Refuses a target reached or laid out through a symbolic link, so the prune cannot act outside the tree. #>
    param([string]$Root, [string]$TargetPath)
    foreach ($p in (Join-Path $Root 'rust'), $TargetPath) {
        if ([IO.DirectoryInfo]::new($p).LinkTarget) { throw "live prune REFUSED ($p is a symbolic link)" }
    }
    # Depth 3 covers target/<triple>/<profile>/{incremental,deps,.fingerprint} and the lock files.
    $link = & find -P $TargetPath -maxdepth 3 -type l -print -quit
    if ($LASTEXITCODE -ne 0) { throw "live prune REFUSED (cannot walk $TargetPath)" }
    if (-not $link) {
        foreach ($profileDir in (Get-SeedProfileDirs -TargetPath $TargetPath)) {
            $sub = @('.fingerprint', 'deps' | ForEach-Object { Join-Path $profileDir $_ } | Where-Object { Test-Path -LiteralPath $_ })
            if ($sub) { $link = & find -P @sub -type l -print -quit }
            if ($link) { break }
        }
    }
    if ($link) { throw "live prune REFUSED ($link is a symbolic link)" }
}

function Lock-SeedTarget {
    <# Takes cargo's own flocks (.NET's FileShare.None is flock) without waiting: $null if any is held. #>
    param([string[]]$ProfileDirs)
    $held = [System.Collections.Generic.List[IDisposable]]::new()
    foreach ($dir in $ProfileDirs) {
        foreach ($name in '.cargo-lock', '.cargo-build-lock', '.cargo-artifact-lock') {
            $path = Join-Path $dir $name
            try { $held.Add([IO.File]::Open($path, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)) }
            catch [IO.IOException] {
                foreach ($h in $held) { $h.Dispose() }
                return $null
            }
            # Verified by effect: .NET takes no flock under DOTNET_SYSTEM_IO_DISABLEFILELOCKING or on some file systems.
            & flock -n $path true
            if ($LASTEXITCODE -eq 0) {
                foreach ($h in $held) { $h.Dispose() }
                throw "live prune REFUSED (the lock on $path does not exclude other processes)"
            }
        }
    }
    return , $held
}

function Invoke-LiveSeedPrune {
    <# Prunes the producer tree's own rust/target with Prune-SeedTarget, printing the plan first. Returns one summary line. #>
    param([Parameter(Mandatory)][string]$Root, [string]$TargetPath = '', [switch]$DryRun, [string]$ListFile = '')
    if (Test-BuildSeedDisabled) { return 'build seed: live prune skipped (disabled here)' }
    $Root = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath($Root))
    $own = Join-Path $Root 'rust/target'
    if (-not $TargetPath) { $TargetPath = $own }
    if ([IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath($TargetPath)) -cne $own) {
        throw "live prune REFUSED ($TargetPath is not $own)"
    }
    Assert-SeedProducerTree -Root $Root
    if (-not (Test-Path -LiteralPath $own -PathType Container)) { return 'build seed: live prune skipped (no rust/target)' }
    Assert-SeedTargetUnlinked -Root $Root -TargetPath $own
    $profiles = @(Get-SeedProfileDirs -TargetPath $own)
    $locks = $null
    if (-not $DryRun) {
        $locks = Lock-SeedTarget -ProfileDirs $profiles
        if ($null -eq $locks) { return 'build seed: live prune skipped (another build holds a cargo lock on rust/target)' }
    }
    try {
        $report = {
            param($Plan)
            Format-SeedPrunePlan -Plan $Plan | ForEach-Object { Write-Host "[build-seed] prune $_" }
            if ($ListFile) { [IO.File]::WriteAllLines($ListFile, [string[]]@($Plan | Where-Object Remove | ForEach-Object Path)) }
        }
        $r = Prune-SeedTarget -TargetPath $own -ProfileDirs $profiles -BeforeRemove $report -DryRun:$DryRun
    } finally {
        foreach ($h in $locks) { $h.Dispose() }
    }
    $verb = if ($DryRun) { 'would remove' } else { 'removed' }
    return "build seed: live prune $verb $($r.IncrementalDirsRemoved) incremental, $($r.DepsFilesRemoved) dep, $($r.FingerprintDirsRemoved) fp"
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

function Write-SeedUsedUnits {
    <#
      .DESCRIPTION
      Runs the producer's modes again, now that everything is built, with cargo logging each unit it checks, and writes
      their <profile dir>/<hash> to rust/target for the prune. A second pass because CARGO_LOG set on a compiling pass
      would enter sccache's key. Runs only -CompileOnly lines, so it never runs a test. Returns a summary line; on any
      failure no list is left and the prune keeps the newest of each unit.
    #>
    param([string]$Root, [string[]]$Modes)
    $target = Join-Path $Root 'rust/target'
    foreach ($m in $Modes) {
        if (@($m -split '\s+') -notcontains '-CompileOnly') {
            return "build seed: used-unit list NOT written (mode line '$m' has no -CompileOnly, so running it again could run tests); the prune keeps the newest of each unit"
        }
    }
    $units = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $callers = @{ CARGO_LOG = $env:CARGO_LOG; PANGLOSS_WARM = $env:PANGLOSS_WARM; PANGLOSS_FRESH_PROBE = $env:PANGLOSS_FRESH_PROBE }
    # The module is cargo::core::compiler::fingerprint before cargo 1.9x and cargo::compiler::fingerprint after.
    $env:CARGO_LOG = 'cargo::compiler::fingerprint=debug,cargo::core::compiler::fingerprint=debug'
    # pg.ps1 skips clippy on a warm or fresh tree, which would leave clippy's units unlisted and pruned.
    $env:PANGLOSS_WARM = 'off'
    $env:PANGLOSS_FRESH_PROBE = 'off'
    try {
        foreach ($m in $Modes) {
            $args = @($m -split '\s+')
            $tail = [System.Collections.Generic.Queue[string]]::new()
            & pwsh -NoProfile -File (Join-Path $Root 'rust/tools/pg.ps1') @args *>&1 | ForEach-Object {
                $line = "$_"
                if ($line -match 'fingerprint at: .*?[\\/]rust[\\/]target[\\/](.+)[\\/]\.fingerprint[\\/][^\\/]+-([0-9a-f]{16})[\\/]') { $null = $units.Add("$($Matches[1].Replace('\', '/'))/$($Matches[2])") }
                elseif ($line -notmatch 'compiler::fingerprint') { $tail.Enqueue($line); if ($tail.Count -gt 40) { $null = $tail.Dequeue() } }
            }
            if ($LASTEXITCODE -ne 0) {
                $tail | ForEach-Object { Write-Host $_ }
                return "build seed: used-unit list NOT written (pg.ps1 $m exited $LASTEXITCODE on the listing pass); the prune keeps the newest of each unit"
            }
        }
    } finally {
        foreach ($name in $callers.Keys) { [Environment]::SetEnvironmentVariable($name, $callers[$name]) }
    }
    if ($units.Count -eq 0) { return 'build seed: used-unit list NOT written (cargo logged no unit); the prune keeps the newest of each unit' }
    # Renamed into place, so a killed or disk-full write never leaves a partial list to prune by.
    $list = Join-Path $target $script:SeedUsedFile
    [IO.File]::WriteAllLines("$list.tmp", [string[]]@($units))
    [IO.File]::Move("$list.tmp", $list, $true)
    return "build seed: listed $($units.Count) units in use"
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
    # A list from an earlier run must not outlive a failed listing pass.
    Remove-Item -LiteralPath (Join-Path $Root "rust/target/$script:SeedUsedFile") -Force -ErrorAction SilentlyContinue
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
        Write-Host (Write-SeedUsedUnits -Root $Root -Modes $modes)
    } finally { Pop-Location }
    $saveClock = [Diagnostics.Stopwatch]::StartNew()
    $saved = Save-BuildSeed -Root $Root
    Write-Host ("[build-seed] {0:HH:mm:ss}Z +{1:N0}s save took {2:N0} s" -f [DateTime]::UtcNow, $produceClock.Elapsed.TotalSeconds, $saveClock.Elapsed.TotalSeconds)
    # Only once a seed for this commit exists. The seed is a separate copy, so no prune failure may fail the run.
    if ($saved -match '^build seed: (already )?saved') {
        try { Write-Host (Invoke-LiveSeedPrune -Root $Root) }
        catch { Write-Host "build seed: live prune FAILED ($($_.Exception.Message)); the saved seed is unaffected" }
    }
    return $saved
}

if ($MyInvocation.InvocationName -eq '.') { return }
$RepoRoot = if ($RepoRoot) { (Resolve-Path $RepoRoot).Path } else { (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path }
try {
    switch ($Action) {
        'save' { Write-Host (Save-BuildSeed -Root $RepoRoot) }
        'restore' { Write-Host (Restore-BuildSeed -Root $RepoRoot) }
        'produce' { Write-Host (Invoke-BuildSeedProduce -Root $RepoRoot -File $ModesFile) }
        'prune' { Write-Host (Invoke-LiveSeedPrune -Root $RepoRoot -DryRun:$DryRun -ListFile $ListFile) }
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
