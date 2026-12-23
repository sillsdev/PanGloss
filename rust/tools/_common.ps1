<#
  .DESCRIPTION
  Shared helpers for build.ps1 / test.ps1 / pg.ps1: worktree/path resolution, disk- and memory-aware
  target-dir redirection, sccache wiring, a cross-worktree build-concurrency gate, resource admission,
  worktree-scoped cleanup of orphaned processes and stale build caches,
  and the preflight surface (exit codes, worktree base-commit contract, target ownership, corpus
  manifest validation, conformance-suite fetch) that pg.ps1 gates a run on.

  Dot-source from build.ps1/test.ps1/pg.ps1: . "$PSScriptRoot\_common.ps1"

  Full design rationale for the resource-governance mechanisms below (target-dir SSD/HDD placement,
  the CPU/memory reserve model, the build-slot mutex design, and orphan reaping) is consolidated in
  docs/research/build-resource-governance.md, alongside the measured incidents in the repo's own
  CLAUDE.md that motivated each one. Comments in this file point there rather than re-deriving the
  argument at every call site.

  Worktree base-commit contract (Test-WorktreeBase / Write-WorktreeMeta): every worktree records the
  commit it was created from in a gitignored `.pangloss-worktree.json` at its root. `-BaseMode`
  strict rejects ANY drift from that recorded commit, even a clean fast-forward -- for read-only
  assessment tasks where "this isn't the snapshot you asked about" must fail loudly.
  `development` (the default) accepts new commits on top of the recorded base -- ordinary work -- but
  rejects the base having been rewound or rebased out of history entirely (`git merge-base
  --is-ancestor`, not a HEAD-equality check, which would also reject normal forward progress). `off`
  is an explicit opt-out for a worktree nobody has bootstrapped. Absent metadata is always
  "unverified", never a failure: it predates this contract or the file is unreadable, and a preflight
  check must never crash a build over its own diagnostic.

  Target ownership markers (Write-TargetOwnership, `.pangloss-owner.json` inside a managed target
  dir): identify which repository and worktree a shared-cache target dir belongs to, keyed by
  worktree SLUG (leaf directory name) rather than an absolute path or repository identity, because
  cache roots are shared across independent clones. A marker naming a different repository_id is
  refused rather than silently adopted, since reusing it would mix build artifacts across repos.
  Get-TargetClassification sorts every managed target dir under the configured roots into exactly one
  of four classes -- unknown (no marker), other-repo, live (marker's worktree still exists),
  disposable (this repo's, worktree gone) -- and Invoke-TargetGc (`pg.ps1 -Mode gc -Apply`) ever
  deletes only the last one, after checking its process and recent-write claims. A target dir is a
  CACHE and carries no deliverable: `-Mode release` copies the binary
  out to dist/ (Export-ReleaseArtifact) precisely so nothing here has to survive its worktree.
  There was a fifth class, `preserved`, set on any target dir a release build had ever touched and
  never cleared. It protected 16 research caches (~110 GB) that held nothing, and did not protect the
  one v0.3.0 binary that mattered, because that build ran in a worktree whose marker predated the
  flag. Export the file; let the cache be a cache.

  Preflight exit codes (10-19), one per distinct failure so a caller can branch without parsing text:
  10 wrong worktree base, 11 missing corpus file, 12 low disk, 13 sccache unavailable (also: wrong cache dir, malformed or unserved SCCACHE_SERVER_PORT), 14 bad target
  ownership, 15 build-slot wait timeout, 16 zero corpus cases executed, 17 low memory, 18 conformance
  suite missing and could not be fetched, 19 the invoked script and the caller's cwd resolve to
  different worktrees. Picked to avoid colliding with cargo's own exit codes (101 on build failure)
  and PowerShell's reserved low range.

  Linux sccache preflight (31-32, beside 13 for an unhealthy probe): 31 sccache not installed, 32 target on a
  9p /mnt drive.

  Up-front gate exit codes (40-41), raised before tests or a build start so a tree CI would refuse
  never gets that far: 40 clippy failed (`-D warnings`, the same command CI runs), 41 comment
  hygiene found violations or could not run.

  Exit code 19 (Assert-ScriptAndCwdAgreeOnWorktree) deserves special caution: `Get-RepoRoot` resolves
  via `git rev-parse --show-toplevel`, which answers for whichever worktree the CALLER IS STANDING IN,
  so `pwsh -File <worktreeA>\rust\tools\pg.ps1` run from worktreeB silently builds and tests B while
  every visible part of the command names A. This fails in the *reassuring* direction -- the run
  passes, the command text names the tree you meant -- so it reads as "I DID look" and can silently
  void a completed verification. Agents are especially exposed, since a shell's cwd persists across
  tool calls and a `Set-Location` many calls earlier retargets everything after it. The guard refuses
  rather than silently preferring `$PSScriptRoot`'s own tree: a caller who genuinely wants worktree B
  should invoke B's own copy of the script.
#>

$ErrorActionPreference = 'Stop'

# SSD preferred for an active target-dir (scattered small-file I/O); HDD for sccache's cache (blob reads).
# docs/research/build-resource-governance.md
$script:SsdCacheRoot = if ($env:PANGLOSS_SSD_CACHE_ROOT) { $env:PANGLOSS_SSD_CACHE_ROOT } else { 'C:\cargo-targets' }
$script:HddCacheRoot = if ($env:PANGLOSS_CARGO_CACHE_ROOT) { $env:PANGLOSS_CARGO_CACHE_ROOT } else { 'G:\cargo-build-cache' }
# The guard against refilling the disk-space crisis that motivated moving target-dirs off C: at all.
$script:MinFreeGBOnSsd = if ($env:PANGLOSS_MIN_FREE_SSD_GB) { [double]$env:PANGLOSS_MIN_FREE_SSD_GB } else { 35 }

function Import-PanGlossPlatformAdapter {
    # Installs the platform-native seam functions (global scope, since a dot-source inside a function would discard them on return); -Platform exists for fixture tests, and load-time dispatch only selects Linux on a real Linux host.
    param(
        [ValidateSet('Windows', 'Linux')][string]$Platform = $(if ($IsLinux) { 'Linux' } else { 'Windows' }),
        [string]$ToolRoot = $PSScriptRoot
    )
    if ($Platform -eq 'Windows') {
        $global:PanGlossPlatformAdapter = [PSCustomObject]@{ Platform = 'Windows'; Overrides = @() }
        return $global:PanGlossPlatformAdapter
    }
    $adapterPath = Join-Path $ToolRoot '_platform_linux.ps1'
    if (-not (Test-Path -LiteralPath $adapterPath -PathType Leaf)) {
        throw "Linux platform adapter not found: $adapterPath"
    }
    . $adapterPath
    $global:PanGlossPlatformAdapter = [PSCustomObject]@{
        Platform  = 'Linux'
        Overrides = @(
            'ConvertFrom-LinuxMountField', 'ConvertTo-LinuxCanonicalPath', 'Read-LinuxPlatformText',
            'Convert-LinuxKiBToBytes', 'Get-LinuxMemorySnapshot', 'Get-AvailableMemoryGB',
            'Get-TotalMemoryGB', 'Get-CommitChargeGB', 'Read-LinuxUnifiedMembership',
            'Get-LinuxCgroupMounts', 'Test-LinuxPathContains', 'Join-LinuxMappedCgroupPath',
            'Read-LinuxCgroupMemoryCap', 'Get-LinuxHostCgroupPreflight', 'Get-LinuxFreeSpaceGB',
            'Resolve-LinuxTargetDir', 'Use-LinuxSccache', 'Invoke-LinuxDirectProcess',
            'Invoke-ManagedProcess'
        )
    }
    return $global:PanGlossPlatformAdapter
}

# Logical processors left unclaimed by compiler work, machine-wide, so latency-sensitive daemons (sshd,
# Chrome Remote Desktop) keep headroom. docs/research/build-resource-governance.md
$script:InteractiveReserveThreads = if ($env:PANGLOSS_INTERACTIVE_RESERVE) { [int]$env:PANGLOSS_INTERACTIVE_RESERVE } else { 2 }

# The memory analogue of the thread reserve above, proportional to installed RAM rather than a flat
# figure. docs/research/build-resource-governance.md
$script:InteractiveReserveFraction = if ($env:PANGLOSS_MEM_RESERVE_FRACTION) { [double]$env:PANGLOSS_MEM_RESERVE_FRACTION } else { 0.10 }
$script:InteractiveReserveFloorGB = 1.5
$script:InteractiveReserveCeilingGB = 6
# Room a build needs to make actual progress, on top of the daemon reserve above -- a different question.
$script:MinBuildRoomGB = if ($env:PANGLOSS_MIN_BUILD_ROOM_GB) { [double]$env:PANGLOSS_MIN_BUILD_ROOM_GB } else { 2 }

function Get-InteractiveReserveGB {
    param([Nullable[double]]$TotalGB = (Get-TotalMemoryGB))
    if ($env:PANGLOSS_MIN_FREE_MEM_GB) { return [double]$env:PANGLOSS_MIN_FREE_MEM_GB }
    # Unmeasurable machines get the floor, not the ceiling.
    if ($null -eq $TotalGB) { return $script:InteractiveReserveFloorGB }
    $r = $TotalGB * $script:InteractiveReserveFraction
    if ($r -lt $script:InteractiveReserveFloorGB) { $r = $script:InteractiveReserveFloorGB }
    if ($r -gt $script:InteractiveReserveCeilingGB) { $r = $script:InteractiveReserveCeilingGB }
    return [math]::Round($r, 1)
}

function Get-SpawnFloorGB {
    <#
      .DESCRIPTION
      The "do not start a build" line: a flat 2GB of available physical memory
      ($script:MinBuildRoomGB), overridable with PANGLOSS_MIN_FREE_MEM_GB.

      It only turns a hopeless start into a clear message instead of a mid-build allocation
      failure. The interactive reserve narrows -j (Get-MemoryProcessBudget); it does not refuse
      the build, because a larger floor refused ordinary builds while a local model held RAM.
    #>
    param([Nullable[double]]$TotalGB)
    if ($env:PANGLOSS_MIN_FREE_MEM_GB) { return [double]$env:PANGLOSS_MIN_FREE_MEM_GB }
    return [math]::Round($script:MinBuildRoomGB, 1)
}
# Working-set allowance per concurrent process (compile / fat-LTO link / test).
# docs/research/build-resource-governance.md

$script:MemoryPerCompileJobGB = if ($env:PANGLOSS_MEM_PER_JOB_GB) { [double]$env:PANGLOSS_MEM_PER_JOB_GB } else { 1.5 }
$script:MemoryPerLtoLinkJobGB = if ($env:PANGLOSS_MEM_PER_LTO_JOB_GB) { [double]$env:PANGLOSS_MEM_PER_LTO_JOB_GB } else { 2 }
# Test-process ceiling (this PC froze above it); -TestThreads or PANGLOSS_MAX_TEST_THREADS overrides.
$script:MaxTestThreads = if ($env:PANGLOSS_MAX_TEST_THREADS) { [int]$env:PANGLOSS_MAX_TEST_THREADS } else { 6 }
$script:MemoryPerTestProcessGB = if ($env:PANGLOSS_MEM_PER_TEST_GB) { [double]$env:PANGLOSS_MEM_PER_TEST_GB } else { 2.5 }

function Get-MemoryPerProcessGB {
    <#
      .DESCRIPTION
      Which of the two compile-side allowances applies, decided by whether the run's PROFILE turns on
      fat LTO rather than by mode name: `build` and `release` both reach the fat-LTO profile, and
      `-DebugProfile` takes `build` back off it, so a mode-name test would be wrong twice.
    #>
    param([switch]$FatLto)
    if ($FatLto) { return $script:MemoryPerLtoLinkJobGB }
    return $script:MemoryPerCompileJobGB
}

function Get-CargoJobBudget {
    <#
      .DESCRIPTION
      Per-invocation `-j` such that ALL concurrently-permitted builds AND runs together still leave
      $script:InteractiveReserveThreads logical processors free. Divided by MaxConcurrent rather than
      handed out whole, because the build-slot mutex is machine-wide: if two worktrees can each hold a
      slot, each one's job count has to be sized for the case where both do. The run pool's allotment
      comes off the top for exactly the same reason -- it can be fully occupied while both builds run.
    #>
    param(
        [int]$MaxConcurrent = 1,
        # -1 means "the machine's configured run pool"; an explicit 0 models a machine with no run pool.
        [int]$RunSlots = -1,
        [int]$RunThreadsPerSlot = -1
    )
    $logical = [Environment]::ProcessorCount
    if ($MaxConcurrent -lt 1) { $MaxConcurrent = 1 }
    if ($RunSlots -lt 0) { $RunSlots = $script:DefaultRunSlots }
    if ($RunThreadsPerSlot -lt 0) { $RunThreadsPerSlot = $script:RunThreadsPerSlot }
    $budget = $logical - $script:InteractiveReserveThreads - ($RunSlots * $RunThreadsPerSlot)
    # Floor of 2: a single-job cargo serializes codegen workspace-wide, which in practice gets the cap disabled rather than tuned.
    if ($budget -lt 2) { $budget = 2 }
    return [Math]::Max(2, [Math]::Floor($budget / $MaxConcurrent))
}

function Get-PgDefaultJobs {
    <#
      .DESCRIPTION
      The cargo job count a run uses when -Jobs is not given: the CPU budget capped by what memory allows.
      pg.ps1 sets CARGO_BUILD_JOBS from it.
    #>
    param([double]$AvailableMemGB, [double]$PerJobMemGB)
    return (Resolve-ConcurrencyBudget -CpuBudget (Get-CargoJobBudget -MaxConcurrent 1 -RunSlots 0) `        -MemoryBudget (Get-MemoryProcessBudget -AvailableGB $AvailableMemGB -PerProcessGB $PerJobMemGB -MaxConcurrent 1) -Explicit:$false).Value
}

function Get-AvailableMemoryGB {
    <#
      .DESCRIPTION
      "Available", not "free": Win32_PerfRawData_PerfOS_Memory's AvailableBytes (the counter Task
      Manager itself labels "Available") includes the standby list, unlike
      Win32_OperatingSystem.FreePhysicalMemory, which counts only the free list and understates by
      whatever sits in standby -- often most of a box that has been building for a while. Both CIM
      classes are used, not Get-Counter's '\Memory\Available MBytes' path, because CIM property names
      are not localized and Get-Counter's path throws on a non-English Windows.

      Returns $null, never 0, if neither source answers -- see docs/research/build-resource-governance.md.
    #>
    try {
        $perf = Get-CimInstance Win32_PerfRawData_PerfOS_Memory -ErrorAction Stop
        if ($perf -and $null -ne $perf.AvailableBytes) {
            return [math]::Round(([double]$perf.AvailableBytes) / 1GB, 1)
        }
    } catch {}
    try {
        $os = Get-CimInstance Win32_OperatingSystem -ErrorAction Stop
        if ($os -and $null -ne $os.FreePhysicalMemory) {
            # KB units in this class; understates by the standby list, hence the fallback ordering.
            return [math]::Round(([double]$os.FreePhysicalMemory) * 1KB / 1GB, 1)
        }
    } catch {}
    return $null
}

function Get-CommitChargeGB {
    <#
      .DESCRIPTION
      Committed bytes and the commit LIMIT -- a different resource from available physical memory,
      and the one that actually matters here: a `git` fork can fail on MEM_COMMIT while available
      PHYSICAL memory reads generously high, because the commit charge was near its limit even though
      RAM was free. Resource-Exhaustion-Detector event 2004 is commit-denominated, not
      physical-memory-denominated -- see
      docs/research/build-resource-governance.md.

      Win32_OperatingSystem's TotalVirtualMemorySize/FreeVirtualMemory are the commit limit and its
      free remainder, in KB; non-localized property names, same reason as Get-AvailableMemoryGB.
    #>
    try {
        $os = Get-CimInstance Win32_OperatingSystem -ErrorAction Stop
        if ($os -and $null -ne $os.TotalVirtualMemorySize -and $null -ne $os.FreeVirtualMemory) {
            $limitExact = ([double]$os.TotalVirtualMemorySize) * 1KB / 1GB
            $freeExact = ([double]$os.FreeVirtualMemory) * 1KB / 1GB
            $committedExact = $limitExact - $freeExact
            $limit = [math]::Round($limitExact, 1)
            $free = [math]::Round($freeExact, 1)
            return [PSCustomObject]@{
                LimitGB     = $limit
                FreeGB      = $free
                FreeGBExact = $freeExact
                CommittedGB = [math]::Round($committedExact, 1)
                PercentUsed = if ($limitExact -gt 0) { [int][math]::Round(($committedExact / $limitExact) * 100) } else { $null }
            }
        }
    } catch {}
    return $null
}

function Get-TotalMemoryGB {
    try {
        $os = Get-CimInstance Win32_OperatingSystem -ErrorAction Stop
        if ($os -and $null -ne $os.TotalVisibleMemorySize) {
            return [math]::Round(([double]$os.TotalVisibleMemorySize) * 1KB / 1GB, 1)
        }
    } catch {}
    return $null
}

function Test-MemoryReserve {
    <#
      .DESCRIPTION
      The spawn gate: is there enough headroom to start this run at all. Pure decision logic taking a
      number, like Test-DiskReserve, so it is unit-testable without a real machine state.

      This is the hard floor, distinct from Get-MemoryProcessBudget's narrowing below: under the
      floor there is no concurrency low enough to be safe, because even ONE test process here can be a
      multi-GB grammar compile. Refusing outright is the conservative direction, and it is the
      direction that leaves a machine you can still SSH into.
    #>
    param(
        [Nullable[double]]$AvailableGB,
        [double]$MinFreeGB = (Get-SpawnFloorGB)
    )
    if ($null -eq $AvailableGB) {
        return [PSCustomObject]@{ Ok = $true; Detail = 'available memory unknown (not queryable) -- not blocking on it'; AvailableGB = $null }
    }
    $ok = $AvailableGB -ge $MinFreeGB
    return [PSCustomObject]@{
        Ok          = $ok
        Detail      = if ($ok) {
            "${AvailableGB}GB available (>= ${MinFreeGB}GB reserve)"
        } else {
            "${AvailableGB}GB available (< ${MinFreeGB}GB reserve) -- refusing to start a build that could take the machine to zero memory"
        }
        AvailableGB = $AvailableGB
    }
}

function Get-MemoryProcessBudget {
    <#
      .DESCRIPTION
      How many concurrent processes of a given weight the CURRENTLY available memory supports, after
      setting the interactive reserve aside. Pure; the caller supplies the measurement.

      Returns $null for "no opinion" when memory is unqueryable, so a caller combining this with the
      CPU budget can tell "memory says 3" from "memory has nothing to say" instead of silently
      clamping every build to a fabricated number.

      Divided by MaxConcurrent for the same reason Get-CargoJobBudget is: the build-slot mutex is
      machine-wide, so each permitted build has to be sized for the case where all of them run. That
      is deliberately conservative even though the measurement is live -- a build that started one
      second ago has allocated almost nothing yet, so a live reading cannot see the peak the other slot
      is about to reach.
    #>
    param(
        [Nullable[double]]$AvailableGB,
        [double]$PerProcessGB,
        [double]$ReserveGB = (Get-InteractiveReserveGB),
        [int]$MaxConcurrent = 1
    )
    if ($null -eq $AvailableGB) { return $null }
    if ($PerProcessGB -le 0) { return $null }
    if ($MaxConcurrent -lt 1) { $MaxConcurrent = 1 }
    $usable = $AvailableGB - $ReserveGB
    if ($usable -lt 0) { $usable = 0 }
    $n = [Math]::Floor($usable / $PerProcessGB / $MaxConcurrent)
    # Floor of 1, never 0: 0 would report as a concurrency setting rather than as the refusal it really is.
    return [int][Math]::Max(1, $n)
}

function Resolve-ConcurrencyBudget {
    <#
      .DESCRIPTION
      Combine the CPU-derived and memory-derived caps, keeping WHICH ONE bound the result, so the
      preflight record can state the real reason a run is narrower than the core count. Never print a
      derivation that did not produce the number shown beside it.
    #>
    param(
        [int]$CpuBudget,
        [Nullable[int]]$MemoryBudget,
        [switch]$Explicit
    )
    if ($Explicit) {
        return [PSCustomObject]@{ Value = $CpuBudget; Bound = 'explicit'; Detail = 'explicit override' }
    }
    if ($null -eq $MemoryBudget) {
        return [PSCustomObject]@{ Value = $CpuBudget; Bound = 'cpu'; Detail = 'cpu budget (available memory not queryable)' }
    }
    if ($MemoryBudget -lt $CpuBudget) {
        return [PSCustomObject]@{ Value = [int]$MemoryBudget; Bound = 'memory'; Detail = "memory-bound (cpu budget would allow $CpuBudget)" }
    }
    return [PSCustomObject]@{ Value = $CpuBudget; Bound = 'cpu'; Detail = "cpu-bound (memory would allow $MemoryBudget)" }
}

function Split-ExtraArgsSpec {
    <#
      .DESCRIPTION
      Tokenizes ONE string into an argv array, honoring double quotes so a value containing spaces (a
      path, a filter expression) survives as a single argument.

      This exists because `pwsh -File script.ps1 -Mode test -- --nocapture` fails at parameter-binding
      time ("the parameter name '' is ambiguous"): under -File the bare `--` reaches the binder, which
      reads it as a parameter with an empty name, rather than being consumed by PowerShell's own parser
      the way it is via the call operator (`& .\pg.ps1 ... -- --nocapture`).

      Worse, omitting the separator SILENTLY MISBINDS any single-dash argument meant for the wrapped
      tool that happens to prefix-match a script parameter (`-p foo` intended for cargo binding to
      -Package instead, so cargo never receives it) -- see
      docs/research/build-resource-governance.md. An environment variable is immune because it never
      passes through the parameter binder at all, matching how this repo already handles other
      binder-proof escape hatches (PANGLOSS_ALLOW_BARE_CARGO).
    #>
    param([string]$Spec)
    if (-not $Spec) { return @() }
    $out = @()
    # Quoted run first so it wins over the bare-token alternative; the unquoted branch then takes any run of non-whitespace.
    foreach ($m in [regex]::Matches($Spec, '"([^"]*)"|(\S+)')) {
        $out += if ($m.Groups[1].Success) { $m.Groups[1].Value } else { $m.Groups[2].Value }
    }
    return $out
}

function Get-TopMemoryConsumers {
    <#
      .DESCRIPTION
      Only ever used to make a refusal actionable: "8GB available, under the reserve" is a dead end
      unless it also says what ate the memory. Read-only -- never kills anything, because the process
      holding the memory may well belong to another worktree's healthy build.
    #>
    param([int]$Top = 5)
    try {
        Get-Process -ErrorAction Stop |
            Sort-Object -Property WorkingSet64 -Descending |
            Select-Object -First $Top -Property Id, ProcessName, @{ Name = 'WorkingSetGB'; Expression = { [math]::Round($_.WorkingSet64 / 1GB, 2) } }
    } catch {
        @()
    }
}

function Split-CargoFeatureArgs {
    <# .DESCRIPTION Splits Cargo feature selection from other passthrough args, stopping at libtest's `--` separator. #>
    param([string[]]$ExtraArgs = @())
    $cargo = @()
    for ($i = 0; $i -lt $ExtraArgs.Count; $i++) {
        $arg = $ExtraArgs[$i]
        if ($arg -eq '--') { break }
        if ($arg -eq '--features' -or $arg -eq '-F') {
            if ($i + 1 -ge $ExtraArgs.Count -or $ExtraArgs[$i + 1].StartsWith('-')) {
                throw "Cargo feature selection $arg requires a feature list"
            }
            $cargo += @($arg, $ExtraArgs[++$i])
        } elseif ($arg -match '^(--features|-F)=' -or $arg -in @('--all-features', '--no-default-features')) {
            $cargo += $arg
        }
    }
    [PSCustomObject]@{ CargoArgs = @($cargo) }
}

function ConvertTo-NextestRunnerArgs {
    <#
      .DESCRIPTION
      libtest spells ignored-test selection `--ignored` / `--include-ignored`; nextest spells it
      `--run-ignored ignored-only|all`, and passes a bare libtest flag through to the binary where it
      selects nothing useful. Translate so a caller's flags mean the same on both runners. A lone `--`
      left with nothing after it is dropped.
    #>
    param([string[]]$ExtraArgs = @(), [bool]$AlreadyRunsIgnored = $false)
    $pre = @()
    $post = @()
    $afterSeparator = $false
    foreach ($arg in $ExtraArgs) {
        if ($arg -eq '--' -and -not $afterSeparator) { $afterSeparator = $true; continue }
        if ($arg -eq '--ignored') { $pre += @('--run-ignored', 'ignored-only') }
        elseif ($arg -eq '--include-ignored') { if (-not $AlreadyRunsIgnored) { $pre += @('--run-ignored', 'all') } }
        elseif ($afterSeparator) { $post += $arg }
        else { $pre += $arg }
    }
    if ($post.Count -gt 0) { return @($pre) + @('--') + @($post) }
    return $pre
}

function Get-WorkspacePackages {
    <# .DESCRIPTION Workspace members from `cargo metadata`: name, repo-relative dir, whether a library target with doctests exists, and the workspace crates it depends on (Deps) and dev-depends on (DevDeps). #>
    param([Parameter(Mandatory)][string]$RustRoot, [Parameter(Mandatory)][string]$RepoRoot)
    $json = & cargo metadata --format-version 1 --no-deps --locked --manifest-path (Join-Path $RustRoot 'Cargo.toml') 2>$null
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
    $meta = ($json -join "`n") | ConvertFrom-Json
    $repo = (Resolve-Path -LiteralPath $RepoRoot).ProviderPath.TrimEnd('/', '\')
    $names = @($meta.packages | ForEach-Object { $_.name })
    foreach ($pkg in $meta.packages) {
        $dir = (Split-Path -Parent $pkg.manifest_path).Replace('\', '/')
        $rel = $dir.Substring($repo.Length).TrimStart('/')
        [PSCustomObject]@{
            Name   = $pkg.name
            Dir    = $rel
            HasDoctests = [bool]($pkg.targets | Where-Object { ($_.kind -contains 'lib' -or $_.kind -contains 'rlib' -or $_.kind -contains 'proc-macro') -and $_.doctest })
            Deps   = @($pkg.dependencies | Where-Object { $_.kind -ne 'dev' -and $names -contains $_.name } | ForEach-Object { $_.name } | Sort-Object -Unique)
            DevDeps = @($pkg.dependencies | Where-Object { $_.kind -eq 'dev' -and $names -contains $_.name } | ForEach-Object { $_.name } | Sort-Object -Unique)
        }
    }
}

# Non-crate inputs that crates' tests read, with the crates that read them. Get-AffectedScope selects from this one map, and test-data-ownership.ps1 checks it against the sources.
$script:FixtureReaders = [ordered]@{
    'samples/data/'             = @('pg-cli')
    'conformance-staging/'      = @('pg-conformance-fixtures', 'pg-cli')
    'docs/divergences/'         = @('pg-cli')
    'docs/formats/'             = @('pg-cli')
    'rust/tools/fixtures/'      = @('pg-cli', 'pg-ffi', 'pg-lexicon', 'pg-rules', 'pg-service', 'pg-wasm')
    'rust/tools/corpus-manifest.json' = @('pg-conformance-fixtures', 'pg-parse')
}

$script:ConformancePackage = 'pg-conformance-fixtures'

function Get-ConformanceCrates {
    <# .DESCRIPTION The workspace crates the conformance package is built from: itself, its dependencies and dev-dependencies, and what those depend on. #>
    param([Parameter(Mandatory)]$Packages)
    $root = $Packages | Where-Object { $_.Name -eq $script:ConformancePackage }
    if (-not $root) { return }
    $seen = @{ $root.Name = $true }
    $queue = @($root.Deps) + @($root.DevDeps)
    while ($queue.Count -gt 0) {
        $name, $queue = $queue
        if (-not $name -or $seen[$name]) { continue }
        $seen[$name] = $true
        $queue = @($queue) + @(($Packages | Where-Object { $_.Name -eq $name }).Deps)
    }
    $seen.Keys
}

function Get-AffectedScope {
    <#
      .DESCRIPTION
      Map repo-relative changed paths to workspace packages. Global = the change can alter any test
      (workspace manifest/lock, toolchain, nextest config, shared fixtures), so the caller runs the
      whole suite. Docs, CI files and PowerShell tooling touch no Rust test and map to nothing.
      Test = the changed packages, plus the conformance package when it is built from one of them.
      Crates that depend on a change are not tested locally; the merge queue tests them.
    #>
    param([string[]]$ChangedPaths = @(), [Parameter(Mandatory)]$Packages)
    $globalPrefixes = @('rust/Cargo.toml', 'rust/Cargo.lock', 'rust/rust-toolchain.toml', 'rust/.config/', 'rust/.cargo/', '.cargo/',
        'conformance-staging/', 'conformance.commit', 'machine/', 'samples/', 'rust/examples/')
    $inert = @('rust/README.md', 'rust/tools/', 'rust/docs/', 'docs/', '.github/', '.claude/', 'openspec/', 'research/', 'reports/')
    $changed = @{}
    foreach ($raw in $ChangedPaths) {
        $path = $raw.Replace('\', '/') -replace '^\./', ''
        if (-not $path) { continue }
        foreach ($g in $globalPrefixes) {
            if ($path -eq $g.TrimEnd('/') -or $path.StartsWith($g)) {
                return [PSCustomObject]@{ Global = $true; Reason = "$path is shared by every crate"; Changed = @(); Test = @() }
            }
        }
        $owner = $Packages | Where-Object { $path.StartsWith($_.Dir + '/') } | Sort-Object { $_.Dir.Length } -Descending | Select-Object -First 1
        if ($owner) { $changed[$owner.Name] = $true; continue }
        $fixtureOwners = @(foreach ($k in $script:FixtureReaders.Keys) { if ($path.StartsWith($k)) { $script:FixtureReaders[$k] } })
        if ($fixtureOwners.Count -gt 0) { foreach ($n in $fixtureOwners) { $changed[$n] = $true }; continue }
        if ($inert | Where-Object { $path.StartsWith($_) }) { continue }
        if ($path.StartsWith('rust/')) {
            return [PSCustomObject]@{ Global = $true; Reason = "$path is under rust/ but belongs to no crate"; Changed = @(); Test = @() }
        }
    }
    $test = @($changed.Keys)
    if (@(Get-ConformanceCrates -Packages $Packages | Where-Object { $changed[$_] }).Count -gt 0) { $test += $script:ConformancePackage }
    [PSCustomObject]@{ Global = $false; Reason = ''; Changed = @($changed.Keys | Sort-Object); Test = @($test | Sort-Object -Unique) }
}

function Get-ChangedPaths {
    <# .DESCRIPTION Paths changed since the merge-base with $Base, committed or not, including untracked files. #>
    param([Parameter(Mandatory)][string]$RepoRoot, [string]$Base = 'origin/main')
    $mb = (& git -C $RepoRoot merge-base $Base HEAD 2>$null)
    if ($LASTEXITCODE -ne 0 -or -not $mb) { throw "cannot find a merge-base with '$Base'; pass -AffectedBase <ref>" }
    @(& git -C $RepoRoot diff --name-only --no-renames $mb) + @(& git -C $RepoRoot ls-files --others --exclude-standard) | Where-Object { $_ } | Sort-Object -Unique
}

function Get-ExplicitPackageNames {
    <# .DESCRIPTION Package names a test run is scoped to by -Package and by -p/--package/--package= in ExtraArgs (stops at `--`). #>
    param([string]$Package = '', [string[]]$ExtraArgs = @())
    $names = @()
    if ($Package) { $names += $Package }
    for ($i = 0; $i -lt $ExtraArgs.Count; $i++) {
        $arg = $ExtraArgs[$i]
        if ($arg -eq '--') { break }
        if ($arg -in @('-p', '--package') -and $i + 1 -lt $ExtraArgs.Count) { $names += $ExtraArgs[++$i] }
        elseif ($arg -match '^--package=(.+)$') { $names += $Matches[1] }
    }
    return @($names | Select-Object -Unique)
}

function Remove-DroppedPackageFeatures {
    <# .DESCRIPTION Drops `pkg/feature` entries naming a package the doctest run no longer selects: cargo rejects a package-qualified feature for an unselected package ("none of the selected packages contains this feature"). Unqualified and other packages' entries stay. #>
    param([string]$Features, [string[]]$Dropped = @())
    $keep = @($Features -split '[,\s]+' | Where-Object { $_ } | Where-Object {
        $f = $_
        -not ($Dropped | Where-Object { $f.StartsWith("$_/") -or $f.StartsWith("$_?/") })
    })
    return ($keep -join ',')
}

function Get-DoctestInvocation {
    <#
      .DESCRIPTION
      The `cargo test --doc` run that accompanies a nextest run, scoped like it. With -WorkspacePackages,
      explicitly scoped packages without doctests (no library target, or `doctest = false`; `cargo test --doc`
      errors on a bin-only one) are dropped, and $null is returned when the run was scoped to packages and none has any.
    #>
    param(
        [Parameter(Mandatory)][bool]$DebugProfile,
        [Parameter(Mandatory)][int]$TestThreads,
        [string]$Package = '',
        [string]$Filter = '',
        [bool]$FailFast = $false,
        [string[]]$ExtraArgs = @(),
        $WorkspacePackages = $null
    )
    $testProfile = if ($script:TestOptProfile) { $script:TestOptProfile } else { 'pg-test-opt' }
    $cargoArgs = @('test', '--doc', '--locked')
    if (-not $DebugProfile) { $cargoArgs += @('--profile', $testProfile) }
    $named = @(Get-ExplicitPackageNames -Package $Package -ExtraArgs $ExtraArgs)
    $droppedNoDocs = @()
    if ($null -ne $WorkspacePackages) {
        # Only a name known to be a workspace package without doctests is dropped; globs and name@version specs pass through.
        $noDocs = @($WorkspacePackages | Where-Object { -not $_.HasDoctests } | ForEach-Object { $_.Name })
        $kept = @($named | Where-Object { $noDocs -notcontains $_ })
        $droppedNoDocs = @($named | Where-Object { $noDocs -contains $_ })
        $wholeWorkspace = @($ExtraArgs | Where-Object { $_ -in @('--workspace', '--all') }).Count -gt 0
        if ($named.Count -gt 0 -and $kept.Count -eq 0 -and -not $wholeWorkspace) { return $null }
        $named = $kept
    }
    foreach ($name in $named) { $cargoArgs += @('-p', $name) }
    # Only cargo-level scope flags carry over (nextest-only flags error here); -p/--package were resolved above.
    for ($i = 0; $i -lt $ExtraArgs.Count; $i++) {
        $arg = $ExtraArgs[$i]
        if ($arg -eq '--') { break }
        if ($arg -in @('--workspace', '--all', '--all-features', '--no-default-features')) { $cargoArgs += $arg }
        elseif ($arg -in @('-p', '--package') -and $i + 1 -lt $ExtraArgs.Count) { $i++ }
        elseif ($arg -match '^--package=') { }
        elseif ($arg -in @('--features', '-F') -and $i + 1 -lt $ExtraArgs.Count) {
            $list = Remove-DroppedPackageFeatures -Features $ExtraArgs[++$i] -Dropped $droppedNoDocs
            if ($list) { $cargoArgs += @($arg, $list) }
        }
        elseif ($arg -match '^(--features|-F)=(.*)$') {
            $list = Remove-DroppedPackageFeatures -Features $Matches[2] -Dropped $droppedNoDocs
            if ($list) { $cargoArgs += "$($Matches[1])=$list" }
        }
        elseif ($arg -eq '--exclude' -and $i + 1 -lt $ExtraArgs.Count) { $cargoArgs += @($arg, $ExtraArgs[++$i]) }
        elseif ($arg -match '^--exclude=') { $cargoArgs += $arg }
    }
    if (-not $FailFast) { $cargoArgs += '--no-fail-fast' }
    $trailing = @('--test-threads', "$TestThreads")
    if ($Filter) { $trailing = @($Filter) + $trailing }
    return @($cargoArgs + @('--') + $trailing)
}

function Get-CargoTestInvocation {
    param(
        [ValidateSet('test', 'corpus-test', 'conformance-test')][Parameter(Mandatory)][string]$Mode,
        [Parameter(Mandatory)][bool]$UseNextest,
        [Parameter(Mandatory)][bool]$DebugProfile,
        [Parameter(Mandatory)][int]$TestThreads,
        [string]$Package = '',
        [string]$TestTarget = '',
        [string]$Filter = '',
        [bool]$FailFast = $false,
        [string]$HarnessModule = '',
        [string[]]$ExtraArgs = @()
    )

    $cargoArgs = @()
    $testProfile = if ($script:TestOptProfile) { $script:TestOptProfile } else { 'pg-test-opt' }
    switch ($Mode) {
        'test' {
            if ($UseNextest) {
                $cargoArgs += @('nextest', 'run', '--test-threads', "$TestThreads")
                if (-not $DebugProfile) { $cargoArgs += @('--cargo-profile', $testProfile) }
            } else {
                $cargoArgs += 'test'
                if (-not $DebugProfile) { $cargoArgs += @('--profile', $testProfile) }
            }
        }
        'corpus-test' {
            if ($UseNextest) {
                $cargoArgs += @('nextest', 'run', '--run-ignored', 'all', '--test-threads', "$TestThreads")
                if (-not $DebugProfile) { $cargoArgs += @('--cargo-profile', $testProfile) }
            } else {
                $cargoArgs += 'test'
                if (-not $DebugProfile) { $cargoArgs += @('--profile', $testProfile) }
            }
        }
        'conformance-test' {
            if ($UseNextest) {
                $cargoArgs += @('nextest', 'run', '--test-threads', "$TestThreads")
                if (-not $DebugProfile) { $cargoArgs += @('--cargo-profile', $testProfile) }
            } else {
                $cargoArgs += 'test'
                if (-not $DebugProfile) { $cargoArgs += @('--profile', $testProfile) }
            }
        }
    }

    $cargoArgs += '--locked'
    if ($Package) { $cargoArgs += @('-p', $Package) }
    if ($TestTarget -eq 'lib') { $cargoArgs += '--lib' } elseif ($TestTarget) { $cargoArgs += @('--test', $TestTarget) }

    $cargoExtraArgs = @()
    $runnerExtraArgs = @()
    if ($UseNextest) {
        $runnerExtraArgs = @(ConvertTo-NextestRunnerArgs -ExtraArgs $ExtraArgs -AlreadyRunsIgnored ($Mode -eq 'corpus-test'))
    } else {
        # Cargo flags belong before cargo test's `--`; a caller uses its own `--` to start libtest args.
        $runnerSeparator = [array]::IndexOf([string[]]$ExtraArgs, '--')
        if ($runnerSeparator -ge 0) {
            if ($runnerSeparator -gt 0) { $cargoExtraArgs = @($ExtraArgs[0..($runnerSeparator - 1)]) }
            if ($runnerSeparator + 1 -lt $ExtraArgs.Count) { $runnerExtraArgs = @($ExtraArgs[($runnerSeparator + 1)..($ExtraArgs.Count - 1)]) }
        } else {
            $cargoExtraArgs = @($ExtraArgs)
        }
    }

    if (-not $UseNextest -and -not $FailFast -and $ExtraArgs -notcontains '--no-fail-fast') { $cargoArgs += '--no-fail-fast' }
    if ($cargoExtraArgs) { $cargoArgs += $cargoExtraArgs }
    if ($UseNextest) {
        if ((-not $FailFast) -and ($ExtraArgs -notcontains '--no-fail-fast')) { $cargoArgs += '--no-fail-fast' }
        if ($HarnessModule) {
            $expr = "test(/^$HarnessModule`::/)"
            if ($Filter) { $expr += " & test($Filter)" }
            $cargoArgs += @('-E', $expr)
        } elseif ($Filter) {
            $cargoArgs += $Filter
        }
        if (($Mode -eq 'corpus-test') -and ($ExtraArgs -notcontains '--no-capture')) { $cargoArgs += '--no-capture' }
    } else {
        $trailing = @()
        if ($Filter) { $trailing += $Filter } elseif ($HarnessModule) { $trailing += "$HarnessModule`::" }
        if ($Mode -in @('test', 'corpus-test', 'conformance-test')) { $trailing += @('--test-threads', "$TestThreads") }
        if ($Mode -eq 'corpus-test') {
            $trailing += '--nocapture'
            $trailing += '--include-ignored'
        }
        if ($trailing.Count -gt 0) { $cargoArgs += @('--') + $trailing }
    }
    if ($runnerExtraArgs) { $cargoArgs += $runnerExtraArgs }

    return [PSCustomObject]@{
        CargoArgs   = @($cargoArgs)
        RunnerLabel = if ($UseNextest) { 'nextest' } else { 'cargo test' }
    }
}

function Get-CompileOnlyArgs {
    <#
      .DESCRIPTION
      Pure: the cargo arguments that build exactly what Get-CargoTestInvocation's arguments would run, and run
      nothing (`--no-run`, inserted before any `--` runner separator). pg.ps1 uses it to compile inside a build
      slot, release the slot, and run the tests in the run pool: a long fuzz or -Full test run is CPU-bound on
      test threads, not building, and must not pin one of the two build slots. The second, running invocation
      finds every artifact fresh, so it compiles nothing.
    #>
    param([Parameter(Mandatory)][string[]]$CargoArgs)
    $subIndex = if ($CargoArgs.Count -ge 2 -and $CargoArgs[0] -eq 'nextest' -and $CargoArgs[1] -eq 'run') { 1 } elseif ($CargoArgs.Count -ge 1 -and $CargoArgs[0] -eq 'test') { 0 } else { -1 }
    if ($subIndex -lt 0) { throw "Get-CompileOnlyArgs: not a cargo test / cargo nextest run invocation: $($CargoArgs -join ' ')" }
    $out = @($CargoArgs[0..$subIndex]) + '--no-run'
    # nextest refuses --no-run together with either failure-mode flag, and neither changes what is built.
    if ($CargoArgs.Count -gt $subIndex + 1) { $out += @($CargoArgs[($subIndex + 1)..($CargoArgs.Count - 1)] | Where-Object { $_ -notin @('--no-fail-fast', '--fail-fast') }) }
    return @($out)
}

function Test-FreshBuildTree {
    <#
      .DESCRIPTION
      True when every command in -Commands (arrays of cargo arguments) succeeds with nothing to compile, so the
      caller may skip admission and the build slot. Each runs with RUSTC_WRAPPER=pg-fresh-probe.sh, which refuses
      any real compile and records it in PG_PROBE_MARK; success with no mark means all artifacts were fresh.
      A refused compile makes cargo fail without touching artifacts, so a later normal build is unaffected.
      PANGLOSS_FRESH_PROBE=off disables it. -Runner(CargoArgs, Env) returns cargo's exit code (tests inject it).
    #>
    param(
        [Parameter(Mandatory)][object[]]$Commands,
        [string]$WrapperPath = (Join-Path $PSScriptRoot 'pg-fresh-probe.sh'),
        [string]$WorkingDirectory = (Get-Location).Path,
        [scriptblock]$Runner = $null
    )
    if ($env:PANGLOSS_FRESH_PROBE -eq 'off') { Write-Host '[pg] fresh probe: off (PANGLOSS_FRESH_PROBE=off)'; return $false }
    # The wrapper is a /bin/sh script: Linux and macOS only; elsewhere pg.ps1 behaves as before. A test-injected runner still runs.
    if (-not $Runner -and $IsWindows) { return $false }
    if (-not $Runner) {
        $Runner = {
            param($CargoArgs, $ProbeEnv)
            $saved = @{}
            foreach ($k in $ProbeEnv.Keys) { $saved[$k] = [Environment]::GetEnvironmentVariable($k); [Environment]::SetEnvironmentVariable($k, $ProbeEnv[$k]) }
            Push-Location $WorkingDirectory
            try {
                if ($global:PgStableNs) {
                    $ns = New-StableNamespaceCommand -Exe 'cargo' -CmdArgs $CargoArgs -WorkingDirectory $WorkingDirectory `
                        -RepoRoot $global:PgStableNs.RepoRoot -StableRoot $global:PgStableNs.StableRoot -CargoTargetDir "$env:CARGO_TARGET_DIR"
                    & $ns.Exe @($ns.CmdArgs) *> $null
                } else { & cargo @CargoArgs *> $null }
                $LASTEXITCODE
            } finally {
                Pop-Location
                foreach ($k in $saved.Keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k]) }
            }
        }
    }
    $mark = Join-Path ([IO.Path]::GetTempPath()) "pg-probe-$([guid]::NewGuid().ToString('N')).mark"
    $probeEnv = @{ RUSTC_WRAPPER = $WrapperPath; PG_PROBE_MARK = $mark }
    $fresh = $true
    try {
        foreach ($cargoArgs in $Commands) {
            $code = & $Runner @($cargoArgs) $probeEnv
            if ($code -ne 0 -or ((Test-Path -LiteralPath $mark) -and (Get-Item -LiteralPath $mark).Length -gt 0)) { $fresh = $false; break }
        }
    } finally {
        Remove-Item -LiteralPath $mark -Force -ErrorAction SilentlyContinue
    }
    if ($fresh) { Write-Host '[pg] fresh: nothing to compile -- skipping admit and the build slot' -ForegroundColor Green }
    else { Write-Host '[pg] fresh probe: compile needed -- normal admission' }
    return $fresh
}

$script:LocalProfileModes = @('check', 'test', 'corpus-test', 'conformance-test')

function Get-PgTestProfile {
    <#
      .DESCRIPTION
      Pure: the cargo profile the check/test modes build with. pg-test-local (non-incremental, opt-level 1) only on a
      local Linux run; CI, Windows, -DebugProfile and other modes keep pg-test-opt. -Override forces a profile name.
    #>
    param([string]$Mode, [bool]$IsLinuxHost, [bool]$InCi, [bool]$DebugProfile, [string]$Override = '')
    if ($Mode -notin $script:LocalProfileModes) { return [PSCustomObject]@{ Profile = 'pg-test-opt'; Local = $false; Reason = 'mode keeps the shared profile' } }
    if ($Override) { return [PSCustomObject]@{ Profile = $Override; Local = ($Override -eq 'pg-test-local'); Reason = "PANGLOSS_TEST_PROFILE=$Override" } }
    if (-not $IsLinuxHost) { return [PSCustomObject]@{ Profile = 'pg-test-opt'; Local = $false; Reason = 'not Linux' } }
    if ($InCi) { return [PSCustomObject]@{ Profile = 'pg-test-opt'; Local = $false; Reason = 'CI' } }
    if ($DebugProfile) { return [PSCustomObject]@{ Profile = 'pg-test-opt'; Local = $false; Reason = '-DebugProfile' } }
    [PSCustomObject]@{ Profile = 'pg-test-local'; Local = $true; Reason = 'local Linux: non-incremental, opt-level 1' }
}

function Get-StableRoot {
    param([string]$CacheHome = $(if ($env:XDG_CACHE_HOME) { $env:XDG_CACHE_HOME } else { Join-Path $HOME '.cache' }))
    Join-Path $CacheHome 'pangloss/stable-worktree'
}

function Convert-ToStablePath {
    <# .DESCRIPTION Pure: rewrites a leading repo root (at a path boundary) to the stable root; anything else is unchanged. #>
    param([AllowEmptyString()][string]$Text, [string]$RepoRoot, [string]$StableRoot)
    $repo = $RepoRoot.TrimEnd('/')
    if ($Text -eq $repo) { return $StableRoot }
    if ($Text.StartsWith("$repo/")) { return $StableRoot + $Text.Substring($repo.Length) }
    $Text
}

function Convert-FromStablePath {
    <# .DESCRIPTION Pure: rewrites every stable root in relayed output back to the repo root. #>
    param([AllowEmptyString()][string]$Text, [string]$RepoRoot, [string]$StableRoot)
    $Text.Replace($StableRoot.TrimEnd('/'), $RepoRoot.TrimEnd('/'))
}

function New-StableNamespaceCommand {
    <#
      .DESCRIPTION
      Pure: the bwrap command that runs `Exe CmdArgs` with the worktree bind-mounted at the stable root, so rustc
      sees one path for every worktree and sccache keys match across them. Args and CARGO_TARGET_DIR under the repo
      root are rewritten; a target dir outside it is left alone. SCCACHE_CLIENT_SIDE=1 keeps the compile in the
      client (inside the mount) and SCCACHE_LOG is unset because it forces server-side mode.
    #>
    param([string]$Exe, [string[]]$CmdArgs = @(), [string]$WorkingDirectory, [string]$RepoRoot, [string]$StableRoot, [string]$CargoTargetDir = '')
    $repo = $RepoRoot.TrimEnd('/')
    $cwd = Convert-ToStablePath -Text $WorkingDirectory -RepoRoot $repo -StableRoot $StableRoot
    $bw = @('--dev-bind', '/', '/', '--bind', $repo, $StableRoot, '--chdir', $cwd)
    if ($CargoTargetDir) { $bw += @('--setenv', 'CARGO_TARGET_DIR', (Convert-ToStablePath -Text $CargoTargetDir -RepoRoot $repo -StableRoot $StableRoot)) }
    $bw += @('--setenv', 'SCCACHE_CLIENT_SIDE', '1', '--unsetenv', 'SCCACHE_LOG', '--', $Exe)
    $rewritten = @($CmdArgs | ForEach-Object { Convert-ToStablePath -Text $_ -RepoRoot $repo -StableRoot $StableRoot })
    [PSCustomObject]@{ Exe = 'bwrap'; CmdArgs = @($bw + $rewritten) }
}

function Initialize-StableNamespace {
    <#
      .DESCRIPTION
      Enables the stable-path namespace for this process: Linux, bwrap on PATH, PANGLOSS_STABLE_PATH not off and a
      one-time self-test passing. Returns a reason string either way; $global:PgStableNs holds the roots when active.
    #>
    param([Parameter(Mandatory)][string]$RepoRoot)
    $global:PgStableNs = $null
    if (-not $IsLinux) { return 'off: not Linux' }
    if ($env:PANGLOSS_STABLE_PATH -eq 'off') { return 'off: PANGLOSS_STABLE_PATH=off' }
    if (-not (Get-Command bwrap -ErrorAction SilentlyContinue)) { Write-Host '[pg] note: bwrap not found; building without the stable-path namespace (sccache will not share workspace crates across worktrees)' -ForegroundColor DarkGray; return 'off: bwrap missing' }
    $stable = Get-StableRoot
    try {
        if (-not [IO.Directory]::Exists($stable)) {
            [void][IO.Directory]::CreateDirectory($stable)
            [IO.File]::WriteAllText((Join-Path $stable 'README.txt'), "Mount point. Inside pg.ps1 builds this path IS the worktree being built; outside, it is empty. A path under it in build output means the same path under your worktree.`n")
        }
    } catch {
        Write-Host "[pg] note: cannot create the stable-path mount point ($($_.Exception.Message)); building without the namespace" -ForegroundColor DarkGray
        return 'off: mount point not creatable'
    }
    & bwrap --dev-bind / / --bind $RepoRoot.TrimEnd('/') $stable true *> $null
    if ($LASTEXITCODE -ne 0) { Write-Host '[pg] note: bwrap self-test failed; building without the stable-path namespace' -ForegroundColor DarkGray; return 'off: bwrap self-test failed' }
    $global:PgStableNs = [PSCustomObject]@{ RepoRoot = $RepoRoot.TrimEnd('/'); StableRoot = $stable }
    "on: $($global:PgStableNs.RepoRoot) mounted at $stable"
}

function Test-IncrementalDiskLow {
    <# .DESCRIPTION Pure: true when free space is known and below the floor. #>
    param($FreeGB, [double]$MinFreeGB = 30)
    $null -ne $FreeGB -and [double]$FreeGB -lt $MinFreeGB
}

function Invoke-IncrementalDiskGuard {
    <# .DESCRIPTION Deletes <target>/pg-test-local/incremental when the target filesystem is low on space; safe because cargo freshness never reads it. #>
    param([Parameter(Mandatory)][string]$TargetDir, $FreeGB, [double]$MinFreeGB = 30)
    if (-not (Test-IncrementalDiskLow -FreeGB $FreeGB -MinFreeGB $MinFreeGB)) { return $false }
    $dir = Join-Path $TargetDir 'pg-test-local/incremental'
    if (-not (Test-Path -LiteralPath $dir)) { return $false }
    Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host "[pg] low disk ($FreeGB GB free, floor $MinFreeGB GB): removed $dir (the next build recompiles it)" -ForegroundColor Yellow
    $true
}

function Get-ExampleFeaturePackages {
    <# .DESCRIPTION Workspace packages that declare an `examples` feature, read from their manifests. #>
    param([string]$CratesRoot = (Join-Path $PSScriptRoot '..\crates'), [switch]$DefaultOnly)
    $defaultPaths = $null
    if ($DefaultOnly) {
        $workspace = Get-Content -Raw -LiteralPath (Join-Path $CratesRoot '..\Cargo.toml')
        $defaultMembers = [regex]::Match($workspace, '(?s)default-members\s*=\s*\[(?<members>.*?)\]')
        if ($defaultMembers.Success) {
            $defaultPaths = @([regex]::Matches($defaultMembers.Groups['members'].Value, '"([^"]+)"') | ForEach-Object { $_.Groups[1].Value })
        }
    }
    foreach ($manifest in Get-ChildItem -Path $CratesRoot -Filter Cargo.toml -Recurse -Depth 1 -ErrorAction SilentlyContinue) {
        if ($null -ne $defaultPaths) {
            $memberPath = 'crates/' + $manifest.Directory.Name
            if ($defaultPaths -notcontains $memberPath) { continue }
        }
        $text = Get-Content -Raw -LiteralPath $manifest.FullName
        $features = [regex]::Match($text, '(?ms)^\[features\]\s*(?<body>.*?)(?=^\[|\z)').Groups['body'].Value
        if ($features -match '(?m)^examples\s*=') {
            [regex]::Match($text, '(?ms)^\[package\]\s*.*?^name\s*=\s*"([^"]+)"').Groups[1].Value
        }
    }
}
$script:ClippyGatedFeatures = @('pg-cli/foma-tools', 'pg-ffi/screen', 'pg-wasm/screen')
function Get-ClippyInvocation {
    <#
      .DESCRIPTION
      The clippy command every compile mode runs first, and `check` runs instead of `cargo check`.
      Mirrors .github/workflows/rust-gates.yml's clippy job (default members, all their examples,
      `-D warnings`) so a lint that fails CI fails here first. -Package narrows it to one crate.
    #>
    param(
        [string]$Package = '',
        [bool]$DebugProfile = $false,
        [string]$TestTarget = '',
        [string[]]$ExtraArgs = @(),
        [string[]]$ExamplePackages = @(),
        [string]$ProfileName = ''
    )
    $cargoArgs = @('clippy', '--all-targets')
    if (-not $DebugProfile) {
        if (-not $ProfileName) { $ProfileName = if ($script:TestOptProfile) { $script:TestOptProfile } else { 'pg-test-opt' } }
        $cargoArgs += @('--profile', $ProfileName)
    }
    if (-not $PSBoundParameters.ContainsKey('ExamplePackages')) { $ExamplePackages = @(Get-ExampleFeaturePackages -DefaultOnly:(-not $Package -and $ExtraArgs -notcontains '--workspace')) }
    $features = @($ExamplePackages | Where-Object { -not $Package -or $_ -eq $Package } | ForEach-Object { "$_/examples" })
    # Feature-gated code that no default build compiles would rot unlinted, so CI lints it too.
    $features += @($script:ClippyGatedFeatures | Where-Object { -not $Package -or $_.StartsWith("$Package/") })
    # The full lint turns `screen` on for pg-service through pg-ffi; without it here its build script compiles again (#1594).
    if ($Package -eq 'pg-service') { $features += 'pg-service/screen' }
    if ($features.Count -gt 0) { $cargoArgs += @('--features', ($features -join ',')) }
    if ($Package) { $cargoArgs += @('-p', $Package) }
    if ($TestTarget -eq 'lib') { $cargoArgs += '--lib' } elseif ($TestTarget) { $cargoArgs += @('--test', $TestTarget) }
    if ($ExtraArgs) { $cargoArgs += $ExtraArgs }
    $cargoArgs + @('--', '-D', 'warnings')
}

function Get-CiFeatureClippyInvocation {
    <#
      .DESCRIPTION
      The second clippy run of CI's lint job (the foma/cascade/screen crates, outside default-members, with the
      `foma-tools`, `screen` and `examples` features on), read from rust-gates.yml so the local gate and CI cannot
      drift: the workflow line is the only definition. Returns the cargo arguments with the local test profile in
      place of CI's dev profile (lint results do not depend on the profile). Throws when the workflow has no such
      line, because a gate that silently stops running is the failure this exists to prevent.
    #>
    param(
        [string]$WorkflowPath = (Join-Path $PSScriptRoot '..\..\.github\workflows\rust-gates.yml'),
        [bool]$DebugProfile = $false
    )
    $line = Get-Content -LiteralPath $WorkflowPath | Where-Object { $_ -match '^\s*run:\s*cargo clippy -p ' } | Select-Object -First 1
    if (-not $line) { throw "no 'run: cargo clippy -p ...' line in $WorkflowPath; the feature-set lint gate cannot be mirrored locally" }
    $tokens = @(($line -replace '^\s*run:\s*', '') -split '\s+' | Where-Object { $_ })
    $inv = @($tokens[2..($tokens.Count - 1)])
    if (-not $DebugProfile) {
        $at = [array]::IndexOf($inv, '--all-targets')
        if ($at -lt 0) { throw "the CI feature-set clippy line has no --all-targets: $line" }
        $profileName = if ($script:TestOptProfile) { $script:TestOptProfile } else { 'pg-test-opt' }
        $inv = @($inv[0..$at]) + @('--profile', $profileName) + @($inv[($at + 1)..($inv.Count - 1)])
    }
    @('clippy') + $inv
}

function Get-GatedExamplePackage {
    <#
      .DESCRIPTION
      The package whose `[[example]]` named -Example requires its `examples` feature, read from the
      crate manifests so a newly gated example needs no second list; $null when the example is ungated.
    #>
    param([Parameter(Mandatory)][string]$Example, [string]$CratesRoot = (Join-Path $PSScriptRoot '..\crates'))
    foreach ($manifest in Get-ChildItem -Path $CratesRoot -Filter Cargo.toml -Recurse -Depth 1 -ErrorAction SilentlyContinue) {
        $text = Get-Content -Raw -LiteralPath $manifest.FullName
        foreach ($table in [regex]::Matches($text, '(?ms)^\[\[example\]\]\s*(?<body>.*?)(?=^\[|\z)')) {
            $body = $table.Groups['body'].Value
            if ($body -match "(?m)^name\s*=\s*`"$([regex]::Escape($Example))`"\s*$" -and $body -match '(?m)^required-features\s*=\s*\[[^\]]*"examples"') {
                $name = [regex]::Match($text, '(?ms)^\[package\]\s*.*?^name\s*=\s*"([^"]+)"').Groups[1].Value
                if ($name) { return $name }
            }
        }
    }
    return $null
}
function Resolve-RunTarget {
    <#
      .DESCRIPTION
      Pure argument-construction logic for `pg.ps1 -Mode run`: the "exactly one selector",
      "'--' stripping", and "cargo run vs. a bare .exe" decisions are unit-testable without launching
      cargo, a probe binary, or touching the filesystem -- existence of -Exe is the CALLER's job via
      Test-Path, precisely so this function never needs a real file to be tested.

      Returns Ok=$false with a Detail message for a usage error (wrong number of selectors); callers
      print Detail and exit rather than this function throwing, matching every other preflight-style
      function in this file (Test-DiskReserve, Test-MemoryReserve, ...).
    #>
    param(
        [string]$Example = '',
        [string]$Bin = '',
        [string]$Exe = '',
        [string]$Package = '',
        [switch]$DebugProfile,
        [string[]]$ExtraArgs = @()
    )
    # The outer @(...) is load-bearing: a lone Where-Object match unwraps to a Hashtable, whose .Count is its key count.
    $selectors = @(@(
            @{ Name = 'Example'; Value = $Example }
            @{ Name = 'Bin'; Value = $Bin }
            @{ Name = 'Exe'; Value = $Exe }
        ) | Where-Object { $_.Value })
    if ($selectors.Count -ne 1) {
        $got = if ($selectors.Count -gt 0) { " ($(($selectors | ForEach-Object { $_.Name }) -join ', '))" } else { '' }
        return [PSCustomObject]@{
            Ok     = $false
            Detail = "-Mode run requires EXACTLY ONE of -Example <name> / -Bin <name> / -Exe <path>; got $($selectors.Count)$got."
        }
    }

    # Strip at most one leading '--' (cargo's own "rest is for the child" convention) so it never reaches argv[1].
    $passthrough = @($ExtraArgs)
    if ($passthrough.Count -gt 0 -and $passthrough[0] -eq '--') {
        $passthrough = @($passthrough | Select-Object -Skip 1)
    }

    if ($Exe) {
        return [PSCustomObject]@{
            Ok         = $true
            LaunchExe  = $Exe
            LaunchArgs = $passthrough
            Label      = "exe: $Exe"
        }
    }

    # Example/Bin go through `cargo run` (builds first, so a stale binary never runs) and exec as a child of cargo.
    $launchArgs = @('run')
    if (-not $DebugProfile) { $launchArgs += '--release' }
    if ($Package) { $launchArgs += @('-p', $Package) }
    if ($Example) {
        $launchArgs += @('--example', $Example)
        $gatedPackage = Get-GatedExamplePackage -Example $Example
        if ($gatedPackage) { $launchArgs += @('--features', "$gatedPackage/examples") }
    }
    if ($Bin) { $launchArgs += @('--bin', $Bin) }
    # cargo's OWN '--' separator: without it, args meant for the binary are parsed by cargo as unrecognized flags.
    if ($passthrough.Count -gt 0) { $launchArgs += @('--') + $passthrough }
    return [PSCustomObject]@{
        Ok         = $true
        LaunchExe  = 'cargo'
        LaunchArgs = $launchArgs
        Label      = if ($Example) { "example: $Example" } else { "bin: $Bin" }
    }
}

function Get-ExhaustionConsumersFromMessage {
    <#
      .DESCRIPTION
      Pure parsing, split out of Get-ResourceExhaustionEvents below so it is unit-testable against
      sample message text (rust/tools/tests/run-mode.tests.ps1) without ever calling Get-WinEvent.

      Message shape, verified against real Microsoft-Windows-Resource-Exhaustion-Detector (event ID
      2004) events: "... consumed the most virtual memory: predict_census.exe (30004) consumed
      118387073024 bytes, vmmemCmZygote (9984) consumed 853762048 bytes, and MsMpEng.exe (5320)
      consumed 529256448 bytes." -- always "<name> (<pid>) consumed <N> bytes", comma-joined, "and"
      before the last one.

      Parsing is best-effort ONLY, never throwing: Microsoft publishes no stable grammar for this
      text, so a message shape this regex does not recognize degrades to an EMPTY list, and the
      caller keeps RawMessage intact for a human regardless of whether this parses it.
    #>
    param([string]$Message)
    $consumers = @()
    if (-not $Message) { return $consumers }
    foreach ($m in [regex]::Matches($Message, '(\S+)\s+\((\d+)\)\s+consumed\s+(\d+)\s+bytes')) {
        $bytes = [int64]$m.Groups[3].Value
        $consumers += [PSCustomObject]@{
            ProcessName = $m.Groups[1].Value
            Pid         = [int]$m.Groups[2].Value
            Bytes       = $bytes
            GB          = [math]::Round($bytes / 1GB, 1)
        }
    }
    return $consumers
}

function Get-ResourceExhaustionEvents {
    <#
      .DESCRIPTION
      Windows already diagnoses an approaching commit-limit condition and logs it:
      Microsoft-Windows-Resource-Exhaustion-Detector fires event ID 2004 into the System log naming
      the top few processes by committed bytes. This is what lets `pg.ps1 -Mode doctor` surface that
      history instead of it sitting undiscovered in the System log -- see
      docs/research/build-resource-governance.md for the incidents that motivated reading it.

      Message parsing itself lives in Get-ExhaustionConsumersFromMessage above; this function is just
      the live Get-WinEvent query plus the "no data vs. genuinely none" distinction below.
    #>
    param(
        [datetime]$Since = (Get-Date).AddDays(-7),
        [int]$MaxEvents = 20
    )
    try {
        $events = Get-WinEvent -FilterHashtable @{
            LogName      = 'System'
            ProviderName = 'Microsoft-Windows-Resource-Exhaustion-Detector'
            Id           = 2004
            StartTime    = $Since
        } -MaxEvents $MaxEvents -ErrorAction Stop
    } catch {
        # Get-WinEvent throws for both "genuinely nothing" and "could not query at all"; only its message text tells them apart.
        if ($_.Exception.Message -like 'No events were found*') {
            return [PSCustomObject]@{
                Ok        = $true
                Queryable = $true
                Detail    = "0 exhaustion event(s) since $($Since.ToString('u')) -- queried successfully, none found"
                Events    = @()
            }
        }
        return [PSCustomObject]@{
            Ok        = $true
            Queryable = $false
            Detail    = "could not query Resource-Exhaustion-Detector events: $($_.Exception.Message)"
            Events    = @()
        }
    }
    $parsed = @()
    foreach ($e in $events) {
        $parsed += [PSCustomObject]@{
            TimeCreated = $e.TimeCreated
            Consumers   = @(Get-ExhaustionConsumersFromMessage -Message $e.Message)
            RawMessage  = $e.Message
        }
    }
    return [PSCustomObject]@{
        Ok        = $true
        Queryable = $true
        Detail    = "$($parsed.Count) exhaustion event(s) since $($Since.ToString('u'))"
        Events    = $parsed
    }
}

function Get-RepoRoot {
    <#
      .DESCRIPTION
      `git rev-parse --show-toplevel` always answers for whichever worktree the caller is standing
      in, so this resolves correctly from the main checkout or any .claude/worktrees/* checkout with
      no hardcoded paths. Split out from Get-RustRoot because worktree metadata/ownership/base-check
      plumbing needs the repo root itself, not the rust/ subdirectory under it.
    #>
    $top = git rev-parse --show-toplevel 2>$null
    if (-not $top) { throw "Not inside a git repo (run from within a PanGloss checkout)." }
    return $top
}

function Get-RustRoot {
    $top = Get-RepoRoot
    $rustDir = Join-Path $top 'rust'
    if (-not (Test-Path $rustDir)) { throw "No rust/ dir under $top" }
    return $rustDir
}

function Get-RepoIdentity {
    <#
      .DESCRIPTION
      A stable identity for "which repository is this" that survives everything a path can't: cloning
      to a new location, renaming the leaf directory, or a linked worktree with a completely different
      directory name from the primary checkout. The root commit is the one thing every clone/worktree
      of the same repo shares and nothing else does, which target-ownership markers rely on to detect
      "this target dir belongs to a DIFFERENT repo" across machines/clones.
    #>
    param([string]$RepoRoot = (Get-RepoRoot))
    $roots = git -C $RepoRoot rev-list --max-parents=0 HEAD 2>$null
    if (-not $roots) { throw "Could not determine repository root commit (git rev-list --max-parents=0 HEAD) under $RepoRoot" }
    # Sorted so multiple root commits (histories stitched together) still yield one deterministic identity.
    return (($roots | Sort-Object) -join ',')
}

function Get-WorktreeSlug {
    param([string]$RustRoot)
    # Leaf directory name of the checkout root; stable, unique, matches `git worktree list`.
    $repoRoot = Split-Path $RustRoot -Parent
    return (Split-Path $repoRoot -Leaf)
}

function Get-FreeSpaceGB {
    param([string]$Path)
    if ($global:PanGlossPlatformAdapter.Platform -eq 'Linux') { return Get-LinuxFreeSpaceGB -Path $Path }
    $driveRoot = [System.IO.Path]::GetPathRoot($Path)
    if (-not $driveRoot) { return $null }
    $driveLetter = $driveRoot.TrimEnd('\').TrimEnd(':')
    $d = Get-PSDrive -Name $driveLetter -PSProvider FileSystem -ErrorAction SilentlyContinue
    if (-not $d) { return $null }
    return [math]::Round($d.Free / 1GB, 1)
}

function Resolve-TargetDir {
    param([string]$RustRoot, [scriptblock]$DirectoryCreator)
    if ($global:PanGlossPlatformAdapter.Platform -eq 'Linux') {
        $args = @{ RustRoot = $RustRoot }
        if ($PSBoundParameters.ContainsKey('DirectoryCreator')) { $args.DirectoryCreator = $DirectoryCreator }
        return Resolve-LinuxTargetDir @args
    }
    # Never fight a choice already made on purpose: an explicit CARGO_TARGET_DIR or worktree-local config wins outright.
    if ($env:CARGO_TARGET_DIR) { return $env:CARGO_TARGET_DIR }
    $cfg = Join-Path $RustRoot '.cargo\config.toml'
    if (Test-Path $cfg) {
        $text = Get-Content $cfg -Raw
        if ($text -match 'target-dir\s*=') { return $null }  # let cargo read its own config
    }
    $slug = Get-WorktreeSlug -RustRoot $RustRoot

    # SSD preferred while it has headroom; HDD fallback so many worktrees building at once can't refill the crisis.
    # docs/research/build-resource-governance.md
    $ssdFree = Get-FreeSpaceGB $script:SsdCacheRoot
    if ($null -ne $ssdFree -and $ssdFree -ge $script:MinFreeGBOnSsd) {
        $target = Join-Path $script:SsdCacheRoot $slug
        New-Item -ItemType Directory -Force -Path $target | Out-Null
        return $target
    }
    if ($null -ne $ssdFree) {
        Write-Host "[build-env] $($script:SsdCacheRoot)'s drive has ${ssdFree}GB free (< $($script:MinFreeGBOnSsd)GB reserve) -- using HDD cache root instead" -ForegroundColor Yellow
    }

    # Defensive: a machine without the HDD cache drive at all must degrade to a local target/, not crash on New-Item.
    $driveRoot = [System.IO.Path]::GetPathRoot($script:HddCacheRoot)
    if ($driveRoot -and -not (Test-Path $driveRoot)) {
        Write-Host "[build-env] cache drive '$driveRoot' not found on this machine -- falling back to local target/ (not redirecting CARGO_TARGET_DIR)" -ForegroundColor Yellow
        return $null
    }
    $target = Join-Path $script:HddCacheRoot $slug
    New-Item -ItemType Directory -Force -Path $target | Out-Null
    return $target
}

function Resolve-SccacheExecutable {
    <#
      .DESCRIPTION
      The ONE sccache binary every gate probe and every cargo child uses, as an absolute path, or $null when sccache is not installed.
      A bare `sccache` as RUSTC_WRAPPER resolved to a different binary (or not at all) inside the nested hygiene-bootstrap
      Start-Process on Windows and never reached the configured server, so the wrapper is always this absolute path and
      the probes run the same file. A caller-set RUSTC_WRAPPER is kept only when it is already an absolute path to sccache;
      any other value throws with a hint (never a silent fallback). The result is cached in $script:SccacheExe.
      -CommandResolver replaces Get-Command (tests); it returns a path string or a command object.
    #>
    param([scriptblock]$CommandResolver)
    $wrapper = $env:RUSTC_WRAPPER
    if (-not [string]::IsNullOrWhiteSpace($wrapper)) {
        $leaf = [IO.Path]::GetFileName($wrapper.Replace('\', '/'))
        $rooted = [IO.Path]::IsPathRooted($wrapper) -or $wrapper -match '^[A-Za-z]:[\\/]'
        if (-not $rooted -or $leaf -notmatch '^sccache(\.exe)?$') {
            throw "RUSTC_WRAPPER='$wrapper' is not an absolute path to sccache, and a bare or foreign wrapper can resolve to another binary inside nested builds. Fix: unset RUSTC_WRAPPER (pg.ps1 sets it to the absolute sccache path), or set it to the absolute path of sccache; or pass -NoSccache or set PANGLOSS_SCCACHE=off to build uncached on purpose."
        }
        $script:SccacheExe = $wrapper
        return $wrapper
    }
    $found = if ($CommandResolver) { & $CommandResolver } else { Get-Command sccache -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1 }
    if (-not $found) { return $null }
    $path = if ($found -is [string]) { $found } else { [string]$found.Source }
    if (-not ([IO.Path]::IsPathRooted($path) -or $path -match '^[A-Za-z]:[\\/]')) {
        throw "sccache resolved to '$path', which is not an absolute path. Fix: put the sccache binary on PATH by its full location (an application, not an alias), or set RUSTC_WRAPPER to its absolute path; or pass -NoSccache or set PANGLOSS_SCCACHE=off to build uncached on purpose."
    }
    $script:SccacheExe = $path
    return $path
}

function Get-SccacheExe {
    <# .DESCRIPTION The absolute sccache path resolved once by Resolve-SccacheExecutable; throws when none was (a probe must not fall back to a bare name). #>
    if ($script:SccacheExe) { return $script:SccacheExe }
    $p = Resolve-SccacheExecutable
    if (-not $p) { throw 'sccache was not resolved to an absolute path. Fix: install sccache and put it on PATH, or pass -NoSccache or set PANGLOSS_SCCACHE=off to build uncached on purpose.' }
    return $p
}

function Import-StileSccacheEnv {
    <#
      .DESCRIPTION
      When `stile` is on PATH, SCCACHE_DIR, SCCACHE_CACHE_SIZE and SCCACHE_SERVER_PORT come from `stile build-env --shell`
      (lines `export NAME='value'`), so every pg.ps1 run starts the shared server with the machine file's cap. Without stile
      the variables stay as the caller set them and sccache's own defaults apply. A variable the caller already set is kept; stile fills only the unset ones. -StileRunner is a test seam: it returns the
      build-env text, or $null for "stile is absent".
    #>
    param([scriptblock]$StileRunner = {
        $stile = Get-Command stile -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $stile) { return $null }
        $out = (& $stile.Source build-env --shell 2>&1 | Out-String)
        if ($LASTEXITCODE -ne 0) { throw "stile build-env --shell failed (exit $LASTEXITCODE): $out" }
        return $out
    })
    $envText = & $StileRunner
    if ($null -eq $envText) { return }
    foreach ($name in 'SCCACHE_DIR', 'SCCACHE_CACHE_SIZE', 'SCCACHE_SERVER_PORT') {
        if ($envText -notmatch "(?m)^export $name='([^']*)'\s*$") { throw "stile build-env --shell printed no $name line" }
        # A caller-set value wins; stile fills only what is unset.
        if ([string]::IsNullOrEmpty([Environment]::GetEnvironmentVariable($name))) { [Environment]::SetEnvironmentVariable($name, $Matches[1]) }
    }
}

function Use-Sccache {
    param([scriptblock]$CommandResolver, [scriptblock]$DirectoryCreator, [scriptblock]$StileRunner)
    if ($PSBoundParameters.ContainsKey('StileRunner')) { Import-StileSccacheEnv -StileRunner $StileRunner } else { Import-StileSccacheEnv }
    [void](Get-SccacheServerPort)  # a malformed SCCACHE_SERVER_PORT fails here, loudly, before any server is started
    if ($global:PanGlossPlatformAdapter.Platform -eq 'Linux') {
        $args = @{}
        if ($PSBoundParameters.ContainsKey('CommandResolver')) { $args.CommandResolver = $CommandResolver }
        if ($PSBoundParameters.ContainsKey('DirectoryCreator')) { $args.DirectoryCreator = $DirectoryCreator }
        return Use-LinuxSccache @args
    }
    $resolveArgs = @{}
    if ($PSBoundParameters.ContainsKey('CommandResolver')) { $resolveArgs.CommandResolver = $CommandResolver }
    $sccacheExe = Resolve-SccacheExecutable @resolveArgs
    if (-not $sccacheExe) { return $false }
    $env:RUSTC_WRAPPER = $sccacheExe
    # Keep the shared server alive during slot waits so clients do not start duplicate daemons.
    if (-not $env:SCCACHE_IDLE_TIMEOUT) { $env:SCCACHE_IDLE_TIMEOUT = '0' }
    # Deliberately on the HDD root: a cache hit is one blob read, so capacity matters more than seek time here.
    if (-not $env:SCCACHE_DIR) { $env:SCCACHE_DIR = Join-Path $script:HddCacheRoot 'sccache' }
    New-Item -ItemType Directory -Force -Path $env:SCCACHE_DIR | Out-Null
    return $true
}

function Set-SccacheServerPriority {
    <#
      .DESCRIPTION
      Load-bearing, not cosmetic: dropping cargo to BelowNormal alone leaves most rustc work at
      Normal, because RUSTC_WRAPPER=sccache means cargo never execs rustc itself -- it invokes a
      short-lived sccache client, which hands the compile to the long-lived sccache SERVER daemon,
      which spawns rustc. Those rustc processes inherit the DAEMON's priority class, not cargo's, and
      the daemon outlives any one build and normally starts at Normal. See
      docs/research/build-resource-governance.md.

      Call AFTER Test-SccacheHealth (its `--show-stats` is what starts the server) and BEFORE cargo
      starts: priority is inherited at spawn time, so an already-running rustc keeps the class it was
      born with.
    #>
    param([ValidateSet('Idle', 'BelowNormal', 'Normal')][string]$Priority = 'BelowNormal')
    $changed = 0
    $denied = 0
    foreach ($p in @(Get-Process -Name sccache -ErrorAction SilentlyContinue)) {
        try {
            if ($p.PriorityClass -ne $Priority) { $p.PriorityClass = $Priority; $changed++ }
        } catch {
            # Non-fatal by design: a build at the wrong priority is a performance problem, not one worth refusing to start over.
            $denied++
        }
    }
    if ($denied) { Write-Host "[pg] note: could not set $Priority priority on $denied sccache process(es) (permission denied)" -ForegroundColor DarkGray }
    return $changed
}

. "$PSScriptRoot\_slots.ps1"

function ConvertTo-NativeArgument {
    param([AllowEmptyString()][string]$Argument)
    if ($Argument.Length -gt 0 -and $Argument -notmatch '[\s"]') { return $Argument }
    $escaped = [regex]::Replace($Argument, '(\\*)"', [System.Text.RegularExpressions.MatchEvaluator] {
        param($match)
        return ('\' * (2 * $match.Groups[1].Length + 1)) + '"'
    })
    $escaped = [regex]::Replace($escaped, '(\\+)$', [System.Text.RegularExpressions.MatchEvaluator] {
        param($match)
        return '\' * (2 * $match.Length)
    })
    return '"' + $escaped + '"'
}

function Invoke-ManagedProcess {
    param(
        [Parameter(Mandatory)][string]$Exe,
        [string[]]$CmdArgs = @(),
        [string]$WorkingDirectory,
        [string]$CaptureStdoutPath = '',
        [ValidateSet('Idle', 'BelowNormal', 'Normal')][string]$Priority = 'BelowNormal'
    )

    $psiArgs = @{
        FilePath         = $Exe
        ArgumentList     = @($CmdArgs | ForEach-Object { ConvertTo-NativeArgument $_ })
        WorkingDirectory = $WorkingDirectory
        NoNewWindow      = $true
        PassThru         = $true
    }
    if ($CaptureStdoutPath) { $psiArgs['RedirectStandardOutput'] = $CaptureStdoutPath }

    $psi = $null
    try {
        $psi = Start-Process @psiArgs
        try {
            if (-not $psi.HasExited) { [void]($psi.PriorityClass = $Priority) }
        } catch {
            Write-Host "[pg] note: could not set $Priority priority on $Exe (pid $($psi.Id)): $($_.Exception.Message)" -ForegroundColor DarkGray
        }
        [void]$psi.WaitForExit()
        return $psi.ExitCode
    } finally {
        if ($psi -and -not $psi.HasExited) {
            & taskkill /T /F /PID $psi.Id 2>$null | Out-Null
        }
    }
}

function Get-LiveWorktreeSlugs {
    <#
      .DESCRIPTION
      Slugs (leaf dir names) of every worktree `git worktree list` currently knows about; anything
      under a cache root not in this set belongs to a worktree that's been deleted. -RepoRoot exists
      so a caller holding a repo path can ask about THAT repository rather than whichever one the
      process happens to be standing in.
    #>
    param([string]$RepoRoot = (Get-RepoRoot))
    (git -C $RepoRoot worktree list --porcelain | Select-String '^worktree (.+)$').Matches |
        ForEach-Object { Split-Path $_.Groups[1].Value -Leaf }
}


function Get-ProcessSnapshot {
    <#
      .DESCRIPTION
      ONE CIM query, reused for every liveness decision below. A snapshot for correctness, not speed:
      querying processes one at a time lets the picture change underneath a loop, so a build starting
      mid-sweep could be judged against a parent list that predates it.
    #>
    Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name, CommandLine, CreationDate
}

function Test-ParentAlive {
    <#
      .DESCRIPTION
      Is $Proc's parent genuinely still running? Two ways to get this wrong, and killing another
      worktree's live build is the unacceptable one, so both are guarded -- see
      docs/research/build-resource-governance.md:
      1. PID reuse: a candidate parent is only accepted when created BEFORE the child.
      2. `Get-Process -Id` reports failure both for "gone" and for "access denied", and "I could not
         look" must never read as "it is dead". The CIM snapshot answers existence uniformly.
    #>
    param($Proc, $Snapshot)
    $parent = $Snapshot | Where-Object { $_.ProcessId -eq $Proc.ParentProcessId } | Select-Object -First 1
    if (-not $parent) { return $false }
    if ($parent.CreationDate -and $Proc.CreationDate -and $parent.CreationDate -gt $Proc.CreationDate) {
        return $false   # recycled PID: this is not our parent
    }
    return $true
}

function Remove-OrphanedCargoProcesses {
    param([switch]$WhatIfOnly = $true, $Snapshot = $null)
    # Machine-wide sweep: liveness is decided by Test-ParentAlive, never by name/age/CPU, so another worktree's
    # healthy build stays untouchable. docs/research/build-resource-governance.md
    if (-not $Snapshot) { $Snapshot = Get-ProcessSnapshot }
    $procs = $Snapshot | Where-Object { $_.Name -in $script:OrphanedCargoProcessNames }
    foreach ($p in $procs) {
        if (-not (Test-ParentAlive -Proc $p -Snapshot $Snapshot)) {
            if ($WhatIfOnly) {
                Write-Host "[gc] would kill orphan PID $($p.ProcessId) ($($p.Name), parent $($p.ParentProcessId) is dead)" -ForegroundColor Yellow
            } else {
                Write-Host "[gc] killing orphan PID $($p.ProcessId) ($($p.Name))" -ForegroundColor Yellow
                & taskkill /T /F /PID $p.ProcessId 2>$null | Out-Null
            }
        }
    }
}

# The ONLY process names this sweep may ever consider -- a named constant so the safety argument stays checkable in one place.
$script:ReapableScanNames = @('find.exe', 'rg.exe', 'grep.exe', 'findstr.exe')

function Test-ReapableScanProcess {
    <#
      .DESCRIPTION
      Pure decision, split out from the killing so the safety properties are testable without
      spawning or terminating anything real. Returns $true only when ALL of:
        - the name is in $script:ReapableScanNames, so a cargo/rustc/link can never be selected;
        - the parent is genuinely gone (PID-reuse-safe, see Test-ParentAlive);
        - it has burned real CPU and existed long enough that a just-launched scan is never caught.
    #>
    param(
        $Proc, $Snapshot, [int]$CpuSeconds,
        [int]$MinCpuSeconds = 60, [int]$MinAgeMinutes = 2,
        [datetime]$Now = (Get-Date)
    )
    if ($Proc.Name -notin $script:ReapableScanNames) { return $false }
    if (Test-ParentAlive -Proc $Proc -Snapshot $Snapshot) { return $false }
    if ($CpuSeconds -lt $MinCpuSeconds) { return $false }
    $ageMin = if ($Proc.CreationDate) { ($Now - $Proc.CreationDate).TotalMinutes } else { 0 }
    if ($ageMin -lt $MinAgeMinutes) { return $false }
    return $true
}

function Remove-OrphanedScanProcesses {
    param(
        [switch]$WhatIfOnly = $true,
        $Snapshot = $null,
        # Both thresholds must be crossed, to make a false positive practically impossible.
        [int]$MinCpuSeconds = 60,
        [int]$MinAgeMinutes = 2
    )
    # An orphaned scanner has produced nothing but a closed pipe, so there is no salvageable output to weigh against killing it.
    # docs/research/build-resource-governance.md
    if (-not $Snapshot) { $Snapshot = Get-ProcessSnapshot }
    $now = Get-Date
    foreach ($p in ($Snapshot | Where-Object { $_.Name -in $script:ReapableScanNames })) {
        $proc = Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue
        if (-not $proc) { continue }
        $cpu = [int]$proc.CPU
        if (-not (Test-ReapableScanProcess -Proc $p -Snapshot $Snapshot -CpuSeconds $cpu `
                    -MinCpuSeconds $MinCpuSeconds -MinAgeMinutes $MinAgeMinutes -Now $now)) { continue }
        $ageMin = if ($p.CreationDate) { ($now - $p.CreationDate).TotalMinutes } else { 0 }
        $cmd = if ($p.CommandLine) { $p.CommandLine.Substring(0, [Math]::Min(100, $p.CommandLine.Length)) } else { $p.Name }
        if ($WhatIfOnly) {
            Write-Host "[gc] would kill orphaned scan PID $($p.ProcessId) ($($p.Name), $([int]$ageMin)min, ${cpu}s CPU, parent dead): $cmd" -ForegroundColor Yellow
        } else {
            Write-Host "[gc] killing orphaned scan PID $($p.ProcessId) ($($p.Name), ${cpu}s CPU wasted): $cmd" -ForegroundColor Yellow
            & taskkill /T /F /PID $p.ProcessId 2>$null | Out-Null
        }
    }
}

function Get-LiveBuildProcesses {
    <#
      .DESCRIPTION
      gc's process check before it deletes anything: the names in $script:GcBusyBuildProcessNames,
      whether orphaned or not. Remove-OrphanedCargoProcesses uses the same compiler/linker names
      plus cc1.exe, but only selects dead-parent processes; a live build in another worktree is
      exactly what gc must not race against. Pinned by rust/tools/tests/orphan-reaping.tests.ps1.

      sccache is deliberately NOT in this list, and used to be. It is a long-lived shared DAEMON,
      not a build: this script starts it, keeps it alive, and reports it healthy in every preflight
      record. Counting it as a busy process made `gc -Apply` refuse unconditionally on any machine
      where sccache works -- measured with 32GB of disposable target directories present, zero
      compilers running, and the single reported "live build process" being the sccache server.
      A reclaimer that can never reclaim is the same defect as a gate that never gates. sccache also
      writes only its own cache directory, never a managed target dir, so it cannot be raced with.
    #>
    param([object[]]$Snapshot = $null)
    if ($global:PanGlossPlatformAdapter.Platform -eq 'Linux') {
        return @(Get-LinuxLiveBuildProcesses -Snapshot $Snapshot)
    }
    $filter = @($script:GcBusyBuildProcessNames | ForEach-Object { "Name='$_'" }) -join ' or '
    Get-CimInstance Win32_Process -Filter $filter
}

function Get-BusyTargetPaths {
    <#
      .DESCRIPTION
      Every filesystem path a live build process names on its own command line. `gc` uses this to
      abstain from ONE directory rather than from the whole sweep: a build in another worktree is a
      reason not to touch that worktree's target dir, never a reason to leave every other
      worktree's garbage on disk.
    #>
    param([object[]]$BusyProcesses)
    $pathComparer = if ($global:PanGlossPlatformAdapter.Platform -eq 'Linux') { [StringComparer]::Ordinal } else { [StringComparer]::OrdinalIgnoreCase }
    $out = New-Object System.Collections.Generic.HashSet[string] ($pathComparer)
    foreach ($p in @($BusyProcesses)) {
        if ($p.TargetDir) { [void]$out.Add(([string]$p.TargetDir).TrimEnd('\', '/')) }
        if ($p.Cwd) { [void]$out.Add(([string]$p.Cwd).TrimEnd('\', '/')) }
        $cl = $p.CommandLine
        if (-not $cl) { continue }
        foreach ($m in [regex]::Matches($cl, '[A-Za-z]:\\[^"'']+')) {
            [void]$out.Add($m.Value.TrimEnd('\', '"', "'"))
        }
        if ($global:PanGlossPlatformAdapter.Platform -eq 'Linux') {
            $tokens = if ($p.Arguments) { @($p.Arguments) } else { @($cl -split '\s+') }
            foreach ($token in $tokens) {
                $pathToken = [string]$token
                if ($pathToken -match '^[^=]+=(/.*)$') { $pathToken = $Matches[1] }
                if ([System.IO.Path]::IsPathRooted($pathToken)) { [void]$out.Add($pathToken.TrimEnd('/')) }
            }
        }
    }
    foreach ($pool in @('build', 'run')) {
        foreach ($holder in @(Get-SlotHolders -Pool $pool | Where-Object { $_.Alive -and $_.TargetDir })) {
            [void]$out.Add(([string]$holder.TargetDir).TrimEnd('\', '/'))
        }
    }
    $out
}

function Test-TargetDirInUse {
    <#
      .DESCRIPTION
      Why `gc` must not delete this target dir right now, or `$null` when nothing claims it. Two
      signals, both conservative: a live build naming the path, and recent write activity
      underneath it. The mtime check exists because `pg.ps1` passes the target dir through
      CARGO_TARGET_DIR, which never appears on a command line -- so the path check alone would miss
      exactly the build it most needs to see. Recency is evidence of an effect, not of a message,
      which is the standard this repo holds other mechanisms to.
    #>
    param(
        [Parameter(Mandatory)][string]$Path,
        [object]$BusyPaths,
        [int]$RecentWriteMinutes = 15
    )
    $separator = [System.IO.Path]::DirectorySeparatorChar
    $pathComparison = if ($global:PanGlossPlatformAdapter.Platform -eq 'Linux') { [StringComparison]::Ordinal } else { [StringComparison]::OrdinalIgnoreCase }
    $normalizedPath = $Path.TrimEnd([char[]]@([char]92, [char]47))
    foreach ($busy in $BusyPaths) {
        $normalizedBusy = ([string]$busy).TrimEnd([char[]]@([char]92, [char]47))
        if ($normalizedBusy.Equals($normalizedPath, $pathComparison) -or
            $normalizedBusy.StartsWith($normalizedPath + $separator, $pathComparison) -or
            $normalizedPath.StartsWith($normalizedBusy + $separator, $pathComparison)) {
            return 'a live build process uses or names this path'
        }
    }
    $cutoff = (Get-Date).AddMinutes(-$RecentWriteMinutes)
    $recent = Get-ChildItem -LiteralPath $Path -Recurse -File -ErrorAction SilentlyContinue |
        Where-Object { $_.LastWriteTime -gt $cutoff } |
        Select-Object -First 1
    if ($recent) {
        return "written to in the last $RecentWriteMinutes minute(s) ($($recent.Name)) -- a build may hold it via CARGO_TARGET_DIR"
    }
    $null
}

# Preflight and build-hardening surface, consumed by pg.ps1; exit code taxonomy is in this file's own header.
$script:ExitCodeWrongBase = 10
$script:ExitCodeMissingCorpus = 11
$script:ExitCodeLowDisk = 12
$script:ExitCodeCacheUnavailable = 13
# Linux requires sccache by default: not installed and a 9p target each get their own code, unhealthy keeps 13.
$script:ExitCodeSccacheMissing = 31
$script:ExitCodeSccacheNineP = 32
$script:ExitCodeBadTargetOwnership = 14
$script:ExitCodeBuildSlotTimeout = 15
$script:ExitCodeZeroCorpusCases = 16
$script:ExitCodeLowMemory = 17
$script:ExitCodeConformanceSuiteMissing = 18
# The invoked script and the CWD it is run from resolve to different worktrees -- nothing is wrong with either tree alone.
$script:ExitCodeWorktreeMismatch = 19
# conformance-test invoked without -Scope; recovery is a caller decision, not an environment repair.
$script:ExitCodeConformanceScopeUnclaimed = 20
# Exit 21: invalid cgroup evidence; ordinary managed builds do not require a finite host cap.
$script:ExitCodeLinuxHostContainment = 21
$script:ExitCodeUnsupportedPlatform = 23
$script:ExitCodeGcUnsafe = 24
# oracle-conformance.ps1: dotnet or hc-conformance.exe not found -- "I could not look" must exit loud.
$script:ExitCodeOracleUnavailable = 25
# oracle-conformance.ps1: a signature/load-failure mismatch outside the known-divergence baseline.
$script:ExitCodeOracleDivergence = 26
# -Mode release compiled but produced nothing exportable: the deliverable exists only in a reclaimable cache, so the build is not a pass.
$script:ExitCodeReleaseArtifactNotExported = 28
# Clippy (or the type-check under it) failed before tests or a build started; CI's clippy job would fail the same tree.
$script:ExitCodeLint = 40
. "$PSScriptRoot\_test-tmp.ps1"

function Remove-StalePgRunTempRoots {
    # Roots left by a run that was killed: the pid in the name no longer exists.
    param([Parameter(Mandatory)][string]$Parent)
    # pg-scc-* are sccache-tmpdir.tests' folders, which must not look like run roots.
    foreach ($dir in @(Get-ChildItem -LiteralPath $Parent -Directory -Filter 'pg-*' -ErrorAction SilentlyContinue)) {
        if ($dir.Name -notmatch '^pg-(?:run|scc)-(\d+)-') { continue }
        if (Test-Path -LiteralPath "/proc/$($Matches[1])") { continue }
        Remove-Item -LiteralPath $dir.FullName -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function New-PgRunTempRoot {
    # Linux only: tests that make scratch directories under temp_dir() land in one root that Remove-PgRunTempRoot deletes. Returns $null when off.
    param([switch]$LeaveProcessEnv)
    if (-not $IsLinux -or $env:PANGLOSS_RUN_TMP -eq 'off' -or $env:PG_KEEP_TEST_TEMP -eq '1') { return $null }
    $parent = [System.IO.Path]::GetTempPath().TrimEnd('/')
    Remove-StalePgRunTempRoots -Parent $parent
    $root = Join-Path $parent "pg-run-$PID-$([guid]::NewGuid().ToString('N').Substring(0, 8))"
    New-Item -ItemType Directory -Force -Path $root | Out-Null
    if (-not $LeaveProcessEnv) { $env:TMPDIR = $root }
    return $root
}

function Resolve-SccacheServerTempDir {
    <#
      .DESCRIPTION
      Pure: maps a temp-dir variable to a path that outlives a single pg.ps1 run.
      New-PgRunTempRoot points TMPDIR at `<parent>/pg-run-<pid>-<hex>` and deletes it on exit; a shared sccache
      daemon spawned under it would keep that deleted path and fail every later compile (#1390).
      A path inside any `pg-run-<pid>-<hex>` segment returns its parent outside that segment (or -Fallback when
      that parent is empty, a filesystem root or the RAM-backed -TmpfsDir). Any other path (including empty/whitespace) is returned unchanged.
    #>
    param(
        [AllowNull()][AllowEmptyString()][string]$Path,
        [string]$Fallback = $(if ($env:OS -eq 'Windows_NT') { [IO.Path]::GetTempPath() } else { '/tmp' }),
        [string]$TmpfsDir = $(if ($env:PANGLOSS_TEST_TMPFS) { $env:PANGLOSS_TEST_TMPFS } else { '/dev/shm' })
    )
    if ([string]::IsNullOrWhiteSpace($Path)) { return $Path }
    $m = [regex]::Match($Path, '^(.*?)(?:[/\\]|^)pg-run-\d+-[0-9a-fA-F]+(?:[/\\]|$)')
    if (-not $m.Success) { return $Path }
    $parent = $m.Groups[1].Value.TrimEnd('/', '\')
    if (-not $parent -or $parent -match '^[A-Za-z]:$' -or $parent -eq $TmpfsDir.TrimEnd('/', '\')) { return $Fallback }
    return $parent
}

function Invoke-WithPersistentSccacheTemp {
    <#
      .DESCRIPTION
      Runs -Action with TMPDIR, TEMP and TMP resolved outside any pg.ps1 per-run temp root (`pg-run-<pid>-<hex>`),
      then restores the exact previous values (keeping unset variables unset). Wrap every call that can auto-start
      the shared sccache daemon so the daemon never inherits a deleted run folder (#1390).
    #>
    param([Parameter(Mandatory)][scriptblock]$Action)
    $vars = @('TMPDIR', 'TEMP', 'TMP')
    $saved = [ordered]@{}
    foreach ($v in $vars) {
        $old = [Environment]::GetEnvironmentVariable($v)
        $saved[$v] = $old
        if ($null -ne $old) {
            $resolved = Resolve-SccacheServerTempDir -Path $old
            if ($resolved -ne $old) { [Environment]::SetEnvironmentVariable($v, $resolved) }
        }
    }
    try {
        return (& $Action)
    } finally {
        foreach ($v in $vars) {
            if ($null -eq $saved[$v]) { Remove-Item -LiteralPath "Env:$v" -ErrorAction SilentlyContinue }
            else { [Environment]::SetEnvironmentVariable($v, $saved[$v]) }
        }
    }
}

function Start-SccacheServer {
    <#
      .DESCRIPTION
      Starts the sccache server daemon with temp-dir variables resolved outside any pg-run-* folder, so the shared
      daemon outlives the run (#1390). Returns { Exit; Text }. -Starter replaces the live call (tests).
    #>
    param([scriptblock]$Starter = { $o = & (Get-SccacheExe) --start-server 2>&1; [PSCustomObject]@{ Exit = $LASTEXITCODE; Text = ($o | Out-String) } })
    return (Invoke-WithPersistentSccacheTemp $Starter)
}

function Remove-PgRunTempRoot {
    param([string]$Root, [string]$PreviousTmpDir)
    if (-not $Root) { return }
    $env:TMPDIR = $PreviousTmpDir
    if (-not $PreviousTmpDir) { Remove-Item Env:TMPDIR -ErrorAction SilentlyContinue }
    Remove-Item -LiteralPath $Root -Recurse -Force -ErrorAction SilentlyContinue
    # A run killed before it got here leaves its root in RAM; the next run to finish or start removes it.
    $tmpfs = Get-PgTmpfsDir
    if ($tmpfs) { Remove-StalePgRunTempRoots -Parent $tmpfs }
}

function Enter-PgRunTempRoot {
    <#
      .DESCRIPTION
      Prepares the per-run TMPDIR for test execution on Linux. When sccache is enabled, ensures the server is already
      listening (or starts it with a persistent TMPDIR when SCCACHE_SERVER_PORT is unset) BEFORE switching TMPDIR to
      `pg-run-<pid>-<hex>`, so a child cargo cannot auto-start a shared daemon pointing at a folder that will be deleted
      when this run exits (#1390). The root is in RAM where this host has a tmpfs (see _test-tmp.ps1), where too
      little RAM is free it waits and then refuses instead of using disk. Returns { Root; PreviousTmpDir; Blocker; InRam }.
      -LeaveProcessEnv makes the root without setting this process's TMPDIR, which parallel runspaces and every child
      they start would share; the caller then gives TMPDIR to its own child only.
    #>
    param(
        [switch]$UseSccache,
        [switch]$LeaveProcessEnv,
        [long]$Cap = (Get-PgTmpCapBytes),
        [scriptblock]$Listening = { param($p) Test-SccachePortListening -Port $p },
        [scriptblock]$Starter,
        [AllowNull()][AllowEmptyString()][string]$TmpfsDir = (Get-PgTmpfsDir)
    )
    $prev = [Environment]::GetEnvironmentVariable('TMPDIR')
    if (-not $IsLinux -or $env:PANGLOSS_RUN_TMP -eq 'off' -or $env:PG_KEEP_TEST_TEMP -eq '1') {
        return [PSCustomObject]@{ Root = $null; PreviousTmpDir = $prev; Blocker = $null; InRam = $false }
    }
    if ($UseSccache) {
        $port = Get-SccacheServerPort
        if (-not (& $Listening $port)) {
            $portBlocker = Get-SccachePortBlocker -Listening { param($p) $false }
            if ($portBlocker) {
                return [PSCustomObject]@{ Root = $null; PreviousTmpDir = $prev; Blocker = $portBlocker; InRam = $false }
            }
            $started = if ($PSBoundParameters.ContainsKey('Starter')) { Start-SccacheServer -Starter $Starter } else { Start-SccacheServer }
            if ($started.Exit -ne 0) {
                $detail = (($started.Text -split '\r?\n') | Where-Object { $_ } | Select-Object -First 3) -join ' | '
                $blocker = [PSCustomObject]@{
                    Code    = $script:ExitCodeCacheUnavailable
                    Message = "failed to start sccache server with a persistent temp folder before running tests (exit $($started.Exit)): $detail. Fix: start sccache when no build runs, or pass -NoSccache or set PANGLOSS_SCCACHE=off to build uncached on purpose."
                }
                return [PSCustomObject]@{ Root = $null; PreviousTmpDir = $prev; Blocker = $blocker; InRam = $false }
            }
        }
    }
    if ($TmpfsDir) {
        $made = New-PgTmpfsRoot -Parent $TmpfsDir -Cap $Cap
        if (-not $made.Root) {
            $blocker = [PSCustomObject]@{
                Code    = $script:ExitCodeTestTmpRam
                Message = "not enough RAM for the test temp root, so no test ran: $($made.Detail). Rerun when other test runs have finished; PANGLOSS_RUN_TMP=off puts temp files on disk for one run."
            }
            return [PSCustomObject]@{ Root = $null; PreviousTmpDir = $prev; Blocker = $blocker; InRam = $false }
        }
        if (-not $LeaveProcessEnv) { $env:TMPDIR = $made.Root }
        Write-Host "[pg] test temp root in RAM: $($made.Root) (cap $(Format-PgBytes $Cap); $($made.Detail))" -ForegroundColor DarkGray
        return [PSCustomObject]@{ Root = $made.Root; PreviousTmpDir = $prev; Blocker = $null; InRam = $true }
    }
    $root = New-PgRunTempRoot -LeaveProcessEnv:$LeaveProcessEnv
    Write-Host "[pg] no tmpfs for tests here (not Linux, CI, or none mounted): test temp files go to disk in $root" -ForegroundColor DarkGray
    return [PSCustomObject]@{ Root = $root; PreviousTmpDir = $prev; Blocker = $null; InRam = $false }
}

# Comment hygiene found violations or could not run; CI's release gate would refuse the same tree.
$script:ExitCodeCommentHygiene = 41
# A Rust file is over its line limit without an allowlist entry, or an entry did not shrink with it (#975); CI's lint job fails the same tree.
$script:ExitCodeOversizedFile = 45

function Get-ConformanceReportEvidence {
    param([string[]]$Lines, [int]$ExitCode)

    $report = [ordered]@{
        Ok = $false
        Detail = ''
        SummaryKind = ''
        DiscoveredFixtures = 0L
        FixtureCount = 0L
        Passed = 0L
        Failed = 0L
        Skipped = 0L
        Attempted = 0L
        ExcludedRuns = 0L
        ExclusionKind = ''
        Rows = @()
    }
    $textLines = @($Lines | ForEach-Object { ([string]$_).TrimEnd("`r") })

    $discoveries = @()
    $malformedDiscoveries = 0
    foreach ($line in $textLines) {
        if ($line -match '^discovered\b') {
            if ($line -match '^discovered (?<count>\d+) fixture\(s\) under .+$') {
                $discoveries += [long]$Matches['count']
            } else {
                $malformedDiscoveries++
            }
        }
    }
    if ($malformedDiscoveries -gt 0 -or $discoveries.Count -ne 1) {
        $report.Detail = 'conformance report must contain exactly one valid discovery line'
        return [PSCustomObject]$report
    }
    $report.DiscoveredFixtures = $discoveries[0]

    $summaryLines = @($textLines | Where-Object { $_ -match '^totals:' })
    if ($summaryLines.Count -ne 1) {
        $report.Detail = 'conformance report must contain exactly one totals line'
        return [PSCustomObject]$report
    }
    $summary = $summaryLines[0]
    if (
        $summary -match '^totals: (?<passed>\d+) runs? passed, (?<failed>\d+) failed, (?<skipped>\d+) skipped \(of (?<attempted>\d+) runs? attempted across (?<fixtures>\d+) fixtures\)\s*$'
    ) {
        $report.SummaryKind = 'runs'
        $report.Passed = [long]$Matches['passed']
        $report.Failed = [long]$Matches['failed']
        $report.Skipped = [long]$Matches['skipped']
        $report.Attempted = [long]$Matches['attempted']
        $report.FixtureCount = [long]$Matches['fixtures']
    } elseif (
        $summary -match '^totals: (?<passed>\d+) passed, (?<failed>\d+) failed, (?<skipped>\d+) skipped \(of (?<attempted>\d+) attempted\)\s*$'
    ) {
        $report.SummaryKind = 'legacy'
        $report.Passed = [long]$Matches['passed']
        $report.Failed = [long]$Matches['failed']
        $report.Skipped = [long]$Matches['skipped']
        $report.Attempted = [long]$Matches['attempted']
        $report.FixtureCount = $report.DiscoveredFixtures
    } else {
        $report.Detail = 'conformance totals line has an unsupported or malformed format'
        return [PSCustomObject]$report
    }

    $exclusionLines = @()
    foreach ($line in $textLines) {
        if ($line -match 'pathological.*excluded by default') {
            if ($line -match '^(?<count>\d+) pathological \(budget_ms\) fixture\(s\) excluded by default(?: \(.+\))?$') {
                $exclusionLines += [PSCustomObject]@{ Count = [long]$Matches['count']; Kind = 'legacy' }
            } elseif ($line -match '^(?<count>\d+) pathological run\(s\) \(budget_ms\) excluded by default(?: \(.+\))?$') {
                $exclusionLines += [PSCustomObject]@{ Count = [long]$Matches['count']; Kind = 'runs' }
            } else {
                $report.Detail = 'conformance report has a malformed pathological exclusion line'
                return [PSCustomObject]$report
            }
        }
    }
    if ($exclusionLines.Count -gt 1) {
        $report.Detail = 'conformance report contains multiple pathological exclusion lines'
        return [PSCustomObject]$report
    }
    if ($exclusionLines.Count -eq 1) {
        $report.ExcludedRuns = $exclusionLines[0].Count
        $report.ExclusionKind = $exclusionLines[0].Kind
    }
    if ($exclusionLines.Count -eq 1 -and $report.ExclusionKind -ne $report.SummaryKind) {
        $report.Detail = 'conformance exclusion count does not use the same fixture/run format as totals'
        return [PSCustomObject]$report
    }

    $rows = [System.Collections.Generic.List[object]]::new()
    foreach ($line in $textLines) {
        if ($line -notmatch '^\[(PASS|FAIL|SKIP)\]') { continue }
        if (
            $line -notmatch '^\[(?<status>PASS|FAIL|SKIP)\]\s+(?<run>.+?)\s+\((?<elapsed>\d+)ms\)\s*(?<reason>.*)$'
        ) {
            $report.Detail = 'conformance report contains a malformed result row'
            return [PSCustomObject]$report
        }

        $status = $Matches['status']
        $runId = $Matches['run']
        $elapsed = [long]$Matches['elapsed']
        $reason = $Matches['reason'].Trim()
        if ($runId -notmatch '^(?<fixture>\S+?)(?: \[variant (?<variant>[a-z0-9-]+)\])?$') {
            $report.Detail = "conformance report contains an invalid run ID '$runId'"
            return [PSCustomObject]$report
        }
        $baseFixture = $Matches['fixture']
        $variantName = $Matches['variant']
        if ($variantName -ceq 'default') {
            $report.Detail = "conformance report uses reserved variant name 'default' in '$runId'"
            return [PSCustomObject]$report
        }
        $rows.Add(
            [PSCustomObject]@{
                Fixture = $runId
                RunId = $runId
                BaseFixture = $baseFixture
                VariantName = $variantName
                Status = $status
                ElapsedMs = $elapsed
                Reason = $reason
            }
        )
    }

    $runIds = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $baseIds = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($row in $rows) {
        if (-not $runIds.Add($row.RunId)) {
            $report.Detail = "conformance report contains duplicate run ID '$($row.RunId)'"
            return [PSCustomObject]$report
        }
        $null = $baseIds.Add($row.BaseFixture)
    }
    foreach ($row in $rows | Where-Object { $_.VariantName }) {
        if (-not $runIds.Contains($row.BaseFixture)) {
            $report.Detail = "named run ID '$($row.RunId)' has no corresponding default run row"
            return [PSCustomObject]$report
        }
    }

    if ($report.Attempted -le 0) {
        $report.Detail = 'conformance report attempted zero runs'
        return [PSCustomObject]$report
    }
    if ($report.Passed + $report.Failed -le 0) {
        $report.Detail = 'conformance report contains no completed passing or failing run'
        return [PSCustomObject]$report
    }
    if ($report.Passed + $report.Failed + $report.Skipped -ne $report.Attempted) {
        $report.Detail = 'conformance totals do not sum to the attempted run count'
        return [PSCustomObject]$report
    }
    if ($rows.Count -ne $report.Attempted) {
        $report.Detail = "conformance report has $($rows.Count) result rows for $($report.Attempted) attempted runs"
        return [PSCustomObject]$report
    }
    foreach ($status in 'PASS', 'FAIL', 'SKIP') {
        $reportedCount = switch ($status) {
            'PASS' { $report.Passed }
            'FAIL' { $report.Failed }
            'SKIP' { $report.Skipped }
        }
        $rowCount = @($rows | Where-Object { $_.Status -eq $status }).Count
        if ($rowCount -ne $reportedCount) {
            $report.Detail = "conformance totals report $reportedCount $status runs but include $rowCount rows"
            return [PSCustomObject]$report
        }
    }

    if ($report.SummaryKind -eq 'legacy' -and @($rows | Where-Object { $_.RunId -match ' \[variant ' }).Count -gt 0) {
        $report.Detail = 'legacy fixture totals cannot account for named run IDs'
        return [PSCustomObject]$report
    }
    if ($report.FixtureCount -ne $report.DiscoveredFixtures) {
        $report.Detail = "conformance totals report $($report.FixtureCount) fixtures but discovery found $($report.DiscoveredFixtures)"
        return [PSCustomObject]$report
    }
    if ($baseIds.Count + $report.ExcludedRuns -ne $report.DiscoveredFixtures) {
        $report.Detail = "observed $($baseIds.Count) base fixture IDs and $($report.ExcludedRuns) excluded runs for $($report.DiscoveredFixtures) discovered fixtures"
        return [PSCustomObject]$report
    }

    $expectedExitCode = if ($report.Failed -gt 0) { 1 } else { 0 }
    if ($ExitCode -ne $expectedExitCode) {
        $report.Detail = "driver exit $ExitCode is inconsistent with $($report.Failed) reported failing runs"
        return [PSCustomObject]$report
    }

    $report.Rows = $rows.ToArray()
    $report.Ok = $true
    $report.Detail = "$($report.Attempted) runs across $($report.FixtureCount) fixtures"
    return [PSCustomObject]$report
}

function Get-FilterZeroMatchHint {
    <#
      .DESCRIPTION
      Pure function: given the -Filter a caller used and the test-target names available, return the
      lines to print when the runner reported "no tests to run". Extracted from pg.ps1's tail rather
      than left inline SO THAT IT IS TESTABLE WITHOUT A BUILD -- the condition it explains only arises
      after cargo runs, and on this repo a cold cargo run is ~996s. A guard whose only exercise costs
      sixteen minutes is a guard that never gets exercised.

      Returns an array of [pscustomobject]@{ Text; Color }. Empty array means "no hint applies".
    #>
    param(
        [string]$Filter,
        [string[]]$TestTargets = @()
    )

    if (-not $Filter) { return @() }
    $out = @([pscustomobject]@{ Text = "[pg] no test NAME matched -Filter '$Filter' (runner reported no tests to run)."; Color = 'Yellow' })

    if ($TestTargets -contains $Filter) {
        # A test TARGET (a file stem under tests/) handed to a TEST-NAME filter -- the recurring mistake this guards against.
        $out += [pscustomobject]@{ Text = "[pg] '$Filter' is a test TARGET (a file in tests/), not a test name. -Filter matches TEST NAMES as a substring."; Color = 'Yellow' }
        $out += [pscustomobject]@{ Text = "[pg] Use:  -TestTarget $Filter    (compiles and links ONLY that binary -- much faster than the whole package)"; Color = 'Green' }
        return $out
    }

    $out += [pscustomobject]@{ Text = '[pg] -Filter matches TEST NAMES as a substring -- never file names, never test-target names.'; Color = 'Yellow' }
    $out += [pscustomobject]@{ Text = '[pg] To run one test FILE use -TestTarget <file-stem>; to run tests by name keep -Filter and check the spelling.'; Color = 'Yellow' }
    $near = @($TestTargets | Where-Object { $_ -like "*$Filter*" -or $Filter -like "*$_*" } | Select-Object -First 5)
    if ($near.Count -gt 0) {
        $out += [pscustomobject]@{ Text = "[pg] Did you mean -TestTarget one of: $($near -join ', ')"; Color = 'Green' }
    }
    return $out
}

function Resolve-HarnessTestTarget {
    <#
      .DESCRIPTION
      Map a test-file stem that a consolidated harness absorbs (tests/harnesses/<h>.rs declaring
      `#[path = "../<stem>.rs"] mod <stem>;`) to that harness's target and module, so existing
      `-TestTarget <stem>` commands keep working. A harness that src/lib.rs mounts resolves to the
      target `lib`. $null when no harness absorbs the stem.
    #>
    param([Parameter(Mandatory)][string]$TestsDir, [Parameter(Mandatory)][string]$TestTarget)
    $harnessDir = Join-Path $TestsDir 'harnesses'
    if (-not (Test-Path -LiteralPath $harnessDir)) { return $null }
    $pattern = '#\[path\s*=\s*"\.\./' + [regex]::Escape($TestTarget) + '\.rs"\]\s*mod\s+(?<module>\w+)\s*;'
    foreach ($harness in Get-ChildItem -LiteralPath $harnessDir -Filter '*.rs' -File) {
        $m = [regex]::Match((Get-Content -Raw -LiteralPath $harness.FullName), $pattern)
        if (-not $m.Success) { continue }
        $module = $m.Groups['module'].Value
        $libPath = Join-Path (Split-Path -Parent $TestsDir) 'src\lib.rs'
        $mount = '#\[path\s*=\s*"\.\./tests/harnesses/' + [regex]::Escape($harness.Name) + '"\]\s*mod\s+(?<module>\w+)\s*;'
        $lib = if (Test-Path -LiteralPath $libPath) { [regex]::Match((Get-Content -Raw -LiteralPath $libPath), $mount) }
        if ($lib -and $lib.Success) { return [PSCustomObject]@{ Target = 'lib'; Module = "$($lib.Groups['module'].Value)::$module" } }
        return [PSCustomObject]@{ Target = $harness.BaseName; Module = $module }
    }
    return $null
}

function Assert-ScriptAndCwdAgreeOnWorktree {
    <#
      .DESCRIPTION
      Refuse when the invoked script's worktree and the CWD-resolved worktree differ. Returns
      silently when they agree, when either cannot be resolved (never convert "I could not look" into
      a refusal -- that is the same error class in the other direction), or when
      PANGLOSS_ALLOW_WORKTREE_MISMATCH=1 is set deliberately.
    #>
    param([Parameter(Mandatory)][string]$ScriptRoot)

    $scriptRepo = try { (Resolve-Path (Join-Path $ScriptRoot '..\..')).Path } catch { $null }
    $cwdRepo = try { (Resolve-Path (Get-RepoRoot)).Path } catch { $null }
    if (-not $scriptRepo -or -not $cwdRepo) { return }
    if ($scriptRepo.TrimEnd('\', '/') -ieq $cwdRepo.TrimEnd('\', '/')) { return }
    if ($env:PANGLOSS_ALLOW_WORKTREE_MISMATCH -eq '1') {
        Write-Host "[build-env] WARNING: script worktree '$scriptRepo' != cwd worktree '$cwdRepo' -- allowed by PANGLOSS_ALLOW_WORKTREE_MISMATCH=1"
        return
    }

    Write-Host "[pg] REFUSING: the script and the current directory belong to different worktrees."
    Write-Host "[pg]   script:  $scriptRepo"
    Write-Host "[pg]   cwd:     $cwdRepo"
    Write-Host "[pg] The build would have used the CWD tree ('$(Split-Path $cwdRepo -Leaf)'), not the one you named."
    Write-Host "[pg] Fix: Set-Location '$scriptRepo' first, or invoke that worktree's own rust\tools\pg.ps1."
    Write-Host "[pg] exit $script:ExitCodeWorktreeMismatch means exactly this -- nothing is wrong with the machine or either tree."
    exit $script:ExitCodeWorktreeMismatch
}

# --- Worktree metadata: the exact-base contract. See this file's own header. ---

function Get-WorktreeMetaPath {
    # Gitignored: per-worktree, machine-local record of what commit this worktree was built from.
    param([string]$RepoRoot = (Get-RepoRoot))
    return Join-Path $RepoRoot '.pangloss-worktree.json'
}

function Write-WorktreeMeta {
    <#
      .DESCRIPTION
      Called by the worktree bootstrap command at creation time, once, with the revision it was asked
      to create from -- both as typed ($RequestedRevision, e.g. a branch name) and as resolved to a
      full object ID. Recording BOTH is what lets a later mismatch report be useful ("you asked for
      main, main has since moved, you're still on <object id>"); recording only one loses half of that.
    #>
    param(
        [Parameter(Mandatory)][string]$RepoRoot,
        [Parameter(Mandatory)][string]$RequestedRevision,
        [Parameter(Mandatory)][string]$ResolvedObjectId,
        [string]$Branch = '',
        [string]$CorpusPolicy = 'local-samples-data',
        [string]$ManagedTarget = ''
    )
    $meta = [ordered]@{
        schema_version     = 1
        repository_id      = Get-RepoIdentity -RepoRoot $RepoRoot
        requested_revision = $RequestedRevision
        resolved_object_id = $ResolvedObjectId
        created_utc        = (Get-Date).ToUniversalTime().ToString('o')
        worktree_path      = $RepoRoot
        branch             = $Branch
        corpus_policy      = $CorpusPolicy
        managed_target     = $ManagedTarget
    }
    $path = Get-WorktreeMetaPath -RepoRoot $RepoRoot
    ($meta | ConvertTo-Json -Depth 4) | Set-Content -Path $path -Encoding utf8
    return [PSCustomObject]$meta
}

function Read-WorktreeMeta {
    <#
      .DESCRIPTION
      Absence is the COMMON case and must not be an error -- callers (Test-WorktreeBase) treat $null
      as "unverified", never as a failure. A corrupt/partially-written file folds into the same $null
      return, for the same reason: a preflight check must never crash the build over its own diagnostic.
    #>
    param([string]$RepoRoot = (Get-RepoRoot))
    $path = Get-WorktreeMetaPath -RepoRoot $RepoRoot
    if (-not (Test-Path $path)) { return $null }
    try {
        return Get-Content $path -Raw | ConvertFrom-Json
    } catch {
        return $null
    }
}

function Test-WorktreeBase {
    <#
      .DESCRIPTION
      strict/development/off semantics are documented in this file's own header. Never checks out or
      rebases anything itself: either action can silently discard context or invalidate a build cache
      the caller was relying on.
    #>
    param(
        [ValidateSet('strict', 'development', 'off')][string]$Mode = 'development',
        [string]$RepoRoot = (Get-RepoRoot)
    )
    $head = git -C $RepoRoot rev-parse HEAD 2>$null
    $result = [ordered]@{
        Checked  = $true
        Ok       = $true
        Detail   = ''
        Expected = $null
        Actual   = $head
    }
    if ($Mode -eq 'off') {
        $result.Checked = $false
        $result.Detail = 'base check disabled (-BaseMode off)'
        return [PSCustomObject]$result
    }
    $meta = Read-WorktreeMeta -RepoRoot $RepoRoot
    if (-not $meta -or -not $meta.resolved_object_id) {
        $result.Checked = $false
        $result.Detail = 'no recorded base (worktree predates metadata, or metadata unreadable) -- unverified'
        return [PSCustomObject]$result
    }
    $result.Expected = $meta.resolved_object_id
    if ($Mode -eq 'strict') {
        $result.Ok = ($head -eq $meta.resolved_object_id)
        $result.Detail = if ($result.Ok) {
            "HEAD matches recorded base exactly ($head)"
        } else {
            "HEAD ($head) != recorded base ($($meta.resolved_object_id))"
        }
        return [PSCustomObject]$result
    }
    & git -C $RepoRoot merge-base --is-ancestor $meta.resolved_object_id $head 2>$null
    $isAncestor = ($LASTEXITCODE -eq 0)
    $result.Ok = $isAncestor
    $result.Detail = if ($isAncestor) {
        "recorded base ($($meta.resolved_object_id)) is an ancestor of HEAD ($head)"
    } else {
        "recorded base ($($meta.resolved_object_id)) is NOT an ancestor of HEAD ($head) -- history diverged from the recorded base"
    }
    return [PSCustomObject]$result
}

# --- Target ownership. See this file's own header for the marker schema and gc classification. ---

function Get-TargetOwnershipPath {
    param([Parameter(Mandatory)][string]$TargetDir)
    return Join-Path $TargetDir '.pangloss-owner.json'
}

function Write-TargetOwnership {
    # Refuses to silently adopt a target dir whose marker names a different repository_id -- see this file's own header.
    param(
        [Parameter(Mandatory)][string]$TargetDir,
        [Parameter(Mandatory)][string]$RepositoryId,
        [Parameter(Mandatory)][string]$WorktreePath
    )
    $path = Get-TargetOwnershipPath -TargetDir $TargetDir
    $createdUtc = (Get-Date).ToUniversalTime().ToString('o')
    if (Test-Path $path) {
        try {
            $existing = Get-Content $path -Raw | ConvertFrom-Json
        } catch {
            $existing = $null
        }
        if ($existing -and $existing.repository_id -and $existing.repository_id -ne $RepositoryId) {
            return [PSCustomObject]@{
                Ok     = $false
                Detail = "target dir owner mismatch: marker names repository_id '$($existing.repository_id)', this build is repository_id '$RepositoryId' -- refusing to reuse $TargetDir"
                Path   = $path
            }
        }
        # created_utc survives every rewrite: it is the target dir's age, not this invocation's start time.
        if ($existing -and $existing.created_utc) { $createdUtc = $existing.created_utc }
    }
    # schema 2 drops `preserved`; a marker written by schema 1 still classifies, its stale flag simply ignored.
    $marker = [ordered]@{
        schema_version = 2
        repository_id  = $RepositoryId
        worktree_path  = $WorktreePath
        created_utc    = $createdUtc
        last_used_utc  = (Get-Date).ToUniversalTime().ToString('o')
    }
    ($marker | ConvertTo-Json -Depth 4) | Set-Content -Path $path -Encoding utf8
    return [PSCustomObject]@{ Ok = $true; Detail = 'ownership marker written'; Path = $path }
}

# --- sccache health ---

function Get-SccacheBlocker {
    <#
      .DESCRIPTION
      On Linux sccache is REQUIRED (not installed and 9p targets are Linux-only blockers); on every platform a daemon that
      fails its probe, caches in the wrong place or does not serve compiles on SCCACHE_SERVER_PORT blocks the build. Returns a blocker {Code; Message} when it cannot serve this build, or $null.
      The build must fail on it, never fall back to an uncached build silently. Three causes, each with its
      own exit code and a fix: not installed (31), target on a 9p Windows mount where it cannot restore hits
      (32), installed but failing its health probe (13). Opt-outs are explicit and visible: -NoSccache, or
      PANGLOSS_SCCACHE=off for callers that cannot pass a switch; both are handled by the caller.
    #>
    param([string]$TargetDir, $Health = $null, [bool]$Installed = $true, [string]$Platform = $global:PanGlossPlatformAdapter.Platform)
    $onLinux = $Platform -eq 'Linux'
    $optOut = "pass -NoSccache or set PANGLOSS_SCCACHE=off to build uncached on purpose"
    if ($onLinux -and -not $Installed) {
        return [PSCustomObject]@{ Code = $script:ExitCodeSccacheMissing; Message = "sccache is required on Linux but is not installed. Fix: install it with the stile machine profile (my-skills#8), or put a release binary from github.com/mozilla/sccache/releases on PATH; or $optOut." }
    }
    if ($onLinux -and $TargetDir -match '^/mnt/[A-Za-z](/|$)') {
        return [PSCustomObject]@{ Code = $script:ExitCodeSccacheNineP; Message = "sccache cannot restore hits for target dir '$TargetDir' (a 9p Windows mount). Fix: point CARGO_TARGET_DIR at a path on the Linux filesystem, for example under ~/.cache; or $optOut." }
    }
    if ($Health -and -not $Health.Ok -and $Health.State -eq 'misconfigured') {
        return [PSCustomObject]@{ Code = $script:ExitCodeCacheUnavailable; Message = "sccache daemon is misconfigured: $($Health.Detail) Or $optOut." }
    }
    if ($Health -and -not $Health.Ok) {
        return [PSCustomObject]@{ Code = $script:ExitCodeCacheUnavailable; Message = "sccache is installed but unhealthy: $($Health.Detail). Fix: check SCCACHE_DIR permissions and free disk space, or reinstall sccache; or $optOut." }
    }
    return $null
}

function Get-SccacheErrorCounts {
    <# .DESCRIPTION Cumulative read and write error counts from `sccache --show-stats`, or $null when it cannot be read. #>
    param([string]$StatsText)
    if (-not $PSBoundParameters.ContainsKey('StatsText')) {
        $o = Invoke-WithPersistentSccacheTemp { & (Get-SccacheExe) --show-stats 2>&1 }
        if ($LASTEXITCODE -ne 0) { return $null }
        $StatsText = ($o | Out-String)
    }
    [PSCustomObject]@{
        Write = [int64]([regex]::Match($StatsText, '(?m)^Cache write errors\s+(\d+)')).Groups[1].Value
        Read  = [int64]([regex]::Match($StatsText, '(?m)^Cache read errors\s+(\d+)')).Groups[1].Value
    }
}

function Get-SccacheServerPort {
    <#
      .DESCRIPTION
      The port sccache clients and the server use: the caller's SCCACHE_SERVER_PORT, else sccache's own default 4226
      (shown only so messages name a port; pg.ps1 never sets or overrides the variable). Throws on a value that is not a
      port, because sccache would otherwise ignore or misread it and talk to a different server.
    #>
    $raw = $env:SCCACHE_SERVER_PORT
    if ([string]::IsNullOrWhiteSpace($raw)) { return 4226 }
    $port = 0
    if (-not [int]::TryParse($raw.Trim(), [ref]$port) -or $port -lt 1 -or $port -gt 65535) {
        throw "SCCACHE_SERVER_PORT='$raw' is not a port number (1-65535). Fix: set it to a free port, for example 4326 on Windows when WSL's sccache owns 4226."
    }
    return $port
}

function Test-SccachePortListening {
    <# .DESCRIPTION True when something accepts a TCP connection on 127.0.0.1:Port. Never starts a server (unlike `sccache --show-stats`, which auto-starts one). #>
    param([int]$Port, [int]$TimeoutMs = 1000)
    $c = [System.Net.Sockets.TcpClient]::new()
    try {
        $t = $c.ConnectAsync('127.0.0.1', $Port)
        return ($t.Wait($TimeoutMs) -and $c.Connected)
    } catch { return $false } finally { $c.Dispose() }
}

function Get-SccachePortBlocker {
    <#
      .DESCRIPTION
      When the caller names a port with SCCACHE_SERVER_PORT, a server must already be listening there before any sccache
      client runs: a client auto-starts its own server on an unused port, so a typo or a stale value would pass every later
      check and then fail inside cargo. Returns a blocker {Code; Message} (exit 13, with the command that starts the server)
      or $null. With the variable unset pg.ps1 keeps starting the default daemon itself. -Listening replaces the live probe (tests).
    #>
    param([scriptblock]$Listening = { param($p) Test-SccachePortListening -Port $p })
    if ([string]::IsNullOrWhiteSpace($env:SCCACHE_SERVER_PORT)) { return $null }
    $port = Get-SccacheServerPort
    if (& $Listening $port) { return $null }
    $dir = if ($env:SCCACHE_DIR) { $env:SCCACHE_DIR } else { '<local cache dir>' }
    return [PSCustomObject]@{ Code = $script:ExitCodeCacheUnavailable; Message = "no sccache server is listening on 127.0.0.1:$port (SCCACHE_SERVER_PORT is set, and pg.ps1 does not let a client auto-start a server on a port you named). Fix: start one with SCCACHE_SERVER_PORT=$port SCCACHE_DIR=$dir SCCACHE_IDLE_TIMEOUT=0 sccache --start-server, or correct the port; or pass -NoSccache or set PANGLOSS_SCCACHE=off to build uncached on purpose." }
}

function Get-SccacheCompileRequests {
    <# .DESCRIPTION "Compile requests" from `sccache --show-stats` text, or $null when absent. #>
    param([string]$StatsText)
    $m = [regex]::Match($StatsText, '(?m)^Compile requests\s+(\d+)\s*$')
    if (-not $m.Success) { return $null }
    return [int64]$m.Groups[1].Value
}

function Invoke-SccacheCargoProbe {
    <#
      .DESCRIPTION
      Runs the sccache client THE WAY BUILDS DO: a real `cargo check` on a throwaway package, spawned by
      Invoke-ManagedProcess (the same spawn, environment inheritance, priority and cgroup path as every cargo child of
      pg.ps1), with RUSTC_WRAPPER=<absolute sccache path>, a fresh target dir, CARGO_INCREMENTAL=0 (so sccache does not
      skip the compile as non-cacheable), SCCACHE_RECACHE=1 (to force a cache miss), and SCCACHE_CLIENT_SIDE unset (so
      the compile runs on the server and exercises its temp folder). A wrapper that sees another port, another
      environment, or a server whose temp folder is gone fails here (exit 13 with the port and a fix hint) instead of
      inside the first build step (#1390).
      Returns {Exit; Text} like the direct probe. cargo's own stderr goes to the console, not into Text.
    #>
    param([Parameter(Mandatory)][string]$RustRoot, [string]$Priority = 'BelowNormal', $HostCgroupProof = $null)
    $dir = Join-Path ([IO.Path]::GetTempPath()) "pg-sccache-probe-$([guid]::NewGuid().ToString('N'))"
    $saved = @{
        T = [Environment]::GetEnvironmentVariable('CARGO_TARGET_DIR')
        W = [Environment]::GetEnvironmentVariable('RUSTC_WRAPPER')
        I = [Environment]::GetEnvironmentVariable('CARGO_INCREMENTAL')
        R = [Environment]::GetEnvironmentVariable('SCCACHE_RECACHE')
        C = [Environment]::GetEnvironmentVariable('SCCACHE_CLIENT_SIDE')
    }
    try {
        New-Item -ItemType Directory -Force -Path (Join-Path $dir 'src') | Out-Null
        Set-Content -LiteralPath (Join-Path $dir 'Cargo.toml') -Value "[package]`nname = `"pg-sccache-probe`"`nversion = `"0.0.0`"`nedition = `"2021`"`n[workspace]`n"
        Set-Content -LiteralPath (Join-Path $dir 'src/lib.rs') -Value ''
        $env:CARGO_TARGET_DIR = Join-Path $dir 'target'
        $env:RUSTC_WRAPPER = Get-SccacheExe
        $env:CARGO_INCREMENTAL = '0'
        $env:SCCACHE_RECACHE = '1'
        Remove-Item -LiteralPath Env:SCCACHE_CLIENT_SIDE -ErrorAction SilentlyContinue
        $invoke = @{
            Exe = 'cargo'; CmdArgs = @('check', '--manifest-path', (Join-Path $dir 'Cargo.toml'), '--offline', '--quiet')
            WorkingDirectory = $RustRoot; CaptureStdoutPath = (Join-Path $dir 'check.out'); Priority = $Priority
        }
        if ($null -ne $HostCgroupProof) { $invoke['HostCgroupProof'] = $HostCgroupProof }
        $code = Invoke-WithPersistentSccacheTemp { Invoke-ManagedProcess @invoke }
        return [PSCustomObject]@{ Exit = $code; Text = "cargo check (its stderr is above) exited $code" }
    } finally {
        foreach ($pair in @(
            @('CARGO_TARGET_DIR', $saved.T), @('RUSTC_WRAPPER', $saved.W),
            @('CARGO_INCREMENTAL', $saved.I), @('SCCACHE_RECACHE', $saved.R),
            @('SCCACHE_CLIENT_SIDE', $saved.C)
        )) {
            if ($null -eq $pair[1]) { Remove-Item -LiteralPath "Env:$($pair[0])" -ErrorAction SilentlyContinue }
            else { [Environment]::SetEnvironmentVariable($pair[0], $pair[1]) }
        }
        Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Test-SccacheCompileRoundTrip {
    <#
      .DESCRIPTION
      Best-effort check that sccache can run the compiler through the server on SCCACHE_SERVER_PORT: runs a probe
      (pg.ps1 passes Invoke-SccacheCargoProbe, a cargo child built the way every build is; the default is a direct
      `sccache <rustc path> -vV`), from the rust root so the toolchain pin applies, and requires that
      server's "Compile requests" counter to move. It catches a client that fails to execute or a rustc that cannot be run
      through the wrapper, so the build stops with the port and a fix instead of failing inside cargo. With the cargo probe the
      wrapper runs inside cargo's own child, so a child that loses the port or environment, or dials another server, leaves
      the counter alone and is caught here. With the direct probe --show-stats and the probe share this process's port, so it
      could not tell; a Windows client with the port unset reaching WSL's server on 4226 is caught by the "Cache location"
      check in Test-SccacheHealth, which runs on every platform. Another build's compile between the two reads can make a
      dead client pass.
      -Stats and -Probe replace the live calls (tests).
    #>
    param(
        [scriptblock]$Stats = { $o = Invoke-WithPersistentSccacheTemp { & (Get-SccacheExe) --show-stats 2>&1 }; [PSCustomObject]@{ Exit = $LASTEXITCODE; Text = ($o | Out-String) } },
        [scriptblock]$Probe = { $rc = (Get-Command rustc -ErrorAction SilentlyContinue).Source; $o = Invoke-WithPersistentSccacheTemp { & (Get-SccacheExe) $(if ($rc) { $rc } else { 'rustc' }) -vV 2>&1 }; [PSCustomObject]@{ Exit = $LASTEXITCODE; Text = ($o | Out-String) } }
    )
    $port = Get-SccacheServerPort
    $dir = if ($env:SCCACHE_DIR) { $env:SCCACHE_DIR } else { '<local cache dir>' }
    $restart = if (-not [string]::IsNullOrWhiteSpace($env:SCCACHE_SERVER_PORT)) {
        "'SCCACHE_SERVER_PORT=$port sccache --stop-server', then restart with 'SCCACHE_SERVER_PORT=$port SCCACHE_DIR=$dir SCCACHE_IDLE_TIMEOUT=0 sccache --start-server'"
    } else {
        "'sccache --stop-server', then rerun or restart with 'SCCACHE_DIR=$dir SCCACHE_IDLE_TIMEOUT=0 sccache --start-server'"
    }
    $fix = "Fix: if the server's temp folder is gone or it cannot compile, restart it when no build runs ($restart); also make sure SCCACHE_SERVER_PORT=$port names a server this shell owns (another placement, such as WSL, may hold the port: pick a free one and set it together with SCCACHE_DIR in the build shell), check 'sccache --show-stats' there, then rerun; or pass -NoSccache or set PANGLOSS_SCCACHE=off to build uncached on purpose."
    $before = & $Stats
    $run = & $Probe
    if ($run.Exit -ne 0) {
        return [PSCustomObject]@{ Ok = $false; Port = $port; Detail = "the sccache compile client failed against port $($port): exit $($run.Exit): $((($run.Text -split '\r?\n') | Where-Object { $_ } | Select-Object -First 3) -join ' | '). $fix" }
    }
    $after = & $Stats
    $b = Get-SccacheCompileRequests -StatsText $before.Text
    $a = Get-SccacheCompileRequests -StatsText $after.Text
    if ($null -eq $b -or $null -eq $a -or $a -le $b) {
        return [PSCustomObject]@{ Ok = $false; Port = $port; Detail = "the sccache compile client ran but the server on port $port did not count it (Compile requests $b -> $a), so the counter we read is not this client's. $fix" }
    }
    return [PSCustomObject]@{ Ok = $true; Port = $port; Detail = "compile client reaches the server on port $port (Compile requests $b -> $a)" }
}

function ConvertTo-SccacheComparablePath {
    <#
      .DESCRIPTION
      One comparable form for the daemon's reported cache dir and SCCACHE_DIR. On Windows the daemon prints the path
      debug-escaped (H:\\x\\y), so doubled backslashes collapse (a UNC leading \\ is kept), then slashes become
      backslashes, the path is made absolute with GetFullPath, an existing path is resolved through Resolve-Path (which
      reads the real drive casing and expands 8.3 names), trailing separators go, and the compare is case-insensitive.
      A subst or junction alias of a drive is resolved only where the OS reports it through Resolve-Path. On other
      platforms the path is compared as written, minus trailing separators. -Windows forces the Windows rules (tests).
    #>
    param([string]$Path, [switch]$Windows = ($env:OS -eq 'Windows_NT'))
    if (-not $Path) { return '' }
    if (-not $Windows) { return $Path.TrimEnd('/') }
    $unc = $Path.StartsWith('\\\\') -or $Path.StartsWith('//')
    $p = $Path.Replace('/', '\')
    $p = [regex]::Replace($p, '(?<=.)\\{2,}', '\')
    if ($unc) { $p = '\\' + $p.TrimStart('\') }
    try { if ($env:OS -eq 'Windows_NT') { $p = [IO.Path]::GetFullPath($p); if (Test-Path -LiteralPath $p) { $p = (Resolve-Path -LiteralPath $p).ProviderPath } } } catch { }
    return $p.TrimEnd('\').ToLowerInvariant()
}

function Test-SccacheHealth {
    <#
      .DESCRIPTION
      Four states, not two: "not installed" is normal local-dev (falls back to an uncached build);
      "installed but --show-stats fails" means something IS on PATH named sccache but can't actually
      talk to its cache (bad SCCACHE_DIR permissions, a stale/corrupt cache, a wrapped compiler
      mismatch) -- that state must FAIL the build, since silently proceeding uncached is exactly how
      "sccache active" claims in a build log stop being trustworthy.

      Answering --show-stats proves only that SOME daemon is up. sccache has one server per port, so a
      daemon left from an earlier experiment keeps its own SCCACHE_DIR and ignores ours: one ran for
      hours on a deleted 9p path with 1271 write errors and a 16% hit rate while this check said
      "healthy". So a daemon whose "Cache location" is not a local disk at -ExpectedDir (default
      $env:SCCACHE_DIR) is 'misconfigured' and the Detail carries the command that fixes it. Errors the
      daemon counted before this run are a Warning (Ok stays true); pg.ps1 fails the run if they grow. -StatsText replaces the live probe (tests).
    #>
    param([string]$ExpectedDir = $env:SCCACHE_DIR, [string]$StatsText, [switch]$WindowsPaths = ($env:OS -eq 'Windows_NT'))
    if (-not $PSBoundParameters.ContainsKey('StatsText')) {
        if (-not (Resolve-SccacheExecutable)) {
            return [PSCustomObject]@{ State = 'not-installed'; Ok = $false; Detail = 'sccache not found on PATH' }
        }
        $stats = Invoke-WithPersistentSccacheTemp { & (Get-SccacheExe) --show-stats 2>&1 }
        if ($LASTEXITCODE -ne 0) {
            return [PSCustomObject]@{
                State  = 'unhealthy'
                Ok     = $false
                Detail = "sccache --show-stats exited $($LASTEXITCODE): $($stats -join ' | ')"
            }
        }
        $text = ($stats | Out-String)
    } else {
        $text = $StatsText
    }
    # Summarize, don't dump: every field below is OPTIONAL, since a freshly started server reports none of them.
    $hitRate = ([regex]::Match($text, 'Cache hits rate\s+([\d.]+\s*%)')).Groups[1].Value
    $size = ([regex]::Match($text, 'Cache size\s+(.+)')).Groups[1].Value.Trim()
    $maxSize = ([regex]::Match($text, 'Max cache size\s+(.+)')).Groups[1].Value.Trim()
    $summary = "responding on port $(Get-SccacheServerPort)"
    if ($hitRate) { $summary += ", hit rate $hitRate" }
    if ($size -and $maxSize) { $summary += ", cache $size / $maxSize" }

    $location = ([regex]::Match($text, '(?m)^Cache location\s+(.+?)\s*$')).Groups[1].Value
    $writeErrors = [int64]([regex]::Match($text, '(?m)^Cache write errors\s+(\d+)')).Groups[1].Value
    $readErrors = [int64]([regex]::Match($text, '(?m)^Cache read errors\s+(\d+)')).Groups[1].Value
    $fixDir = if ($ExpectedDir) { $ExpectedDir } else { '<local cache dir>' }
    $port = Get-SccacheServerPort
    $fix = "Fix: sccache --stop-server (it stops only the server on port $port; it interrupts in-flight compiles of other worktrees, so do it when no build runs), then rerun pg.ps1, which starts the daemon with SCCACHE_DIR=$fixDir and SCCACHE_CACHE_SIZE set. Or start it yourself: SCCACHE_SERVER_PORT=$port SCCACHE_DIR=$fixDir SCCACHE_IDLE_TIMEOUT=0 sccache --start-server"
    $problems = New-Object System.Collections.Generic.List[string]
    if ($ExpectedDir) {
        $local = [regex]::Match($location, '^Local disk:\s*"(.*)"$')
        if (-not $local.Success) {
            $problems.Add("the running daemon's cache is not a local disk cache (Cache location: '$location')")
        } elseif ((ConvertTo-SccacheComparablePath $local.Groups[1].Value -Windows:$WindowsPaths) -ne (ConvertTo-SccacheComparablePath $ExpectedDir -Windows:$WindowsPaths)) {
            $problems.Add("the running daemon caches in '$($local.Groups[1].Value)', not in the expected '$ExpectedDir' (a daemon started earlier with another SCCACHE_DIR keeps it)")
        }
    }
    if ($problems.Count -gt 0) {
        return [PSCustomObject]@{ State = 'misconfigured'; Ok = $false; Detail = (($problems -join '; ') + ". $fix"); RawStats = $text }
    }
    if ($location) { $summary += ", $location" }
    # Counters are cumulative since the daemon started, so earlier errors are a warning; pg.ps1 fails a run only when they grow during it.
    $warning = ''
    if ($writeErrors -gt 0 -or $readErrors -gt 0) {
        $warning = "the daemon reports $writeErrors cache write errors and $readErrors read errors from before this run, so some misses were not stored. $fix"
        $summary += "; WARNING: $warning"
    }
    return [PSCustomObject]@{ State = 'healthy'; Ok = $true; Detail = $summary; RawStats = $text; Warning = $warning; WriteErrors = $writeErrors; ReadErrors = $readErrors }
}

# --- Corpus manifest: mirrors pg_conformance_fixtures::corpus's Rust-side reader, same "present"/"required" semantics. ---

function Get-CorpusManifest {
    param([string]$RepoRoot = (Get-RepoRoot))
    $path = Join-Path $RepoRoot 'rust\tools\corpus-manifest.json'
    if (-not (Test-Path $path)) { throw "corpus manifest not found: $path" }
    return Get-Content $path -Raw | ConvertFrom-Json
}

function Get-DefaultCorpusRoot {
    <#
      .DESCRIPTION
      The shared corpus location outside every checkout: $XDG_CACHE_HOME/pangloss/corpus, else
      ~/.cache/pangloss/corpus (%LOCALAPPDATA%\pangloss\corpus on Windows). Mirrors
      pg_conformance_fixtures::corpus::default_corpus_root(). docs/design/shared-corpus.md
    #>
    if ($env:OS -eq 'Windows_NT') {
        $base = if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { Join-Path $env:USERPROFILE 'AppData\Local' }
    } elseif ($env:XDG_CACHE_HOME) {
        $base = $env:XDG_CACHE_HOME
    } else {
        $base = Join-Path $env:HOME '.cache'
    }
    return Join-Path (Join-Path $base 'pangloss') 'corpus'
}

function Get-CorpusRoot {
    <#
      .DESCRIPTION
      PANGLOSS_CORPUS_ROOT when set, else the shared default (Get-DefaultCorpusRoot), exactly like
      pg_conformance_fixtures::corpus::corpus_root() on the Rust side. Never a path inside the
      worktree: every worktree reads one shared corpus instead of copying gigabytes of private data.
    #>
    param([string]$RepoRoot = (Get-RepoRoot), $Manifest)
    if ($env:PANGLOSS_CORPUS_ROOT) { return $env:PANGLOSS_CORPUS_ROOT }
    return Get-DefaultCorpusRoot
}

function Get-CorpusPopulateHint {
    param([string]$CorpusRoot)
    return "populate $CorpusRoot once for every worktree with: pwsh -File rust/tools/corpus-populate.ps1 -Name <entry> -Grammar <file> -Words <file> (see docs/design/shared-corpus.md), or point PANGLOSS_CORPUS_ROOT at a populated corpus root."
}

function Get-SweepManifest {
    param([string]$RepoRoot = (Get-RepoRoot))
    $path = Join-Path (Join-Path (Join-Path $RepoRoot 'rust') 'tools') 'sweep-manifest.json'
    if (-not (Test-Path $path)) { throw "sweep manifest not found: $path" }
    return Get-Content $path -Raw | ConvertFrom-Json
}

function Open-CorpusLock {
    <#
      .DESCRIPTION
      Advisory lock on <root>/.populate.lock (the OS file lock .NET takes for FileShare, a flock on
      Linux). corpus-populate holds it exclusively while it swaps an entry in; sweep holds it shared for
      its whole run, so a sweep never reads an entry mid-swap and a populate never swaps under a sweep.
      Returns the open stream (dispose to release), or $null after -TimeoutSeconds.
      With -Shared and no root yet there is nothing to lock: returns a placeholder object.
    #>
    param([Parameter(Mandatory)][string]$CorpusRoot, [switch]$Shared, [int]$TimeoutSeconds = 60)
    if ($Shared -and -not (Test-Path $CorpusRoot -PathType Container)) { return [PSCustomObject]@{ NoRoot = $true } }
    New-Item -ItemType Directory -Force -Path $CorpusRoot | Out-Null
    $path = Join-Path $CorpusRoot '.populate.lock'
    if (-not (Test-Path $path)) { New-Item -ItemType File -Force -Path $path | Out-Null }
    $access = if ($Shared) { [IO.FileAccess]::Read } else { [IO.FileAccess]::ReadWrite }
    $share = if ($Shared) { [IO.FileShare]::Read } else { [IO.FileShare]::None }
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ($true) {
        try { return [IO.File]::Open($path, [IO.FileMode]::Open, $access, $share) }
        catch [IO.IOException] {
            if ((Get-Date) -gt $deadline) { return $null }
            Start-Sleep -Milliseconds 500
        }
    }
}

function Get-SweepWordCount {
    param([Parameter(Mandatory)][string]$Path)
    return @(Get-Content -LiteralPath $Path | Where-Object { $_.Trim() }).Count
}

function Test-SweepEntryPresent {
    <#
      .DESCRIPTION
      Resolves one sweep-manifest entry under the corpus root (<root>/sweep/<name>/<grammar>,
      <root>/sweep/<name>/<words>) and VERIFIES it against the manifest: grammar_sha256,
      words_sha256 and word_count. A stale, truncated or foreign file is a Problem, never a pass.
      Returns the absolute paths, Ok, and the Problem text when not Ok.
    #>
    param([Parameter(Mandatory)]$Entry, [Parameter(Mandatory)][string]$CorpusRoot)
    $dir = Join-Path (Join-Path $CorpusRoot 'sweep') $Entry.name
    $grammar = Join-Path $dir $Entry.grammar
    $words = Join-Path $dir $Entry.words
    $problem = $null
    if (-not (Test-Path $grammar -PathType Leaf) -or -not (Test-Path $words -PathType Leaf)) {
        $problem = "missing: expected $grammar and $words"
    } else {
        foreach ($pair in @(@('grammar', $grammar, $Entry.grammar_sha256), @('words', $words, $Entry.words_sha256))) {
            if (-not $pair[2]) { $problem = "manifest entry '$($Entry.name)' has no $($pair[0])_sha256"; break }
            $actual = (Get-FileHash -LiteralPath $pair[1] -Algorithm SHA256).Hash.ToLower()
            if ($actual -ne $pair[2].ToLower()) { $problem = "$($pair[0]) sha256 mismatch for $($pair[1]): manifest $($pair[2]), file $actual (stale, truncated or from another source)"; break }
        }
        if (-not $problem) {
            $count = Get-SweepWordCount -Path $words
            if ($count -ne [int]$Entry.word_count) { $problem = "word count mismatch for ${words}: manifest $($Entry.word_count), file $count" }
        }
    }
    return [PSCustomObject]@{
        Name    = $Entry.name
        Grammar = $grammar
        Words   = $words
        Ok      = (-not $problem)
        Problem = $problem
    }
}

function Test-CorpusPresent {
    <#
      .DESCRIPTION
      Validates every REQUIRED manifest file before cargo starts. Digests are truncated to the first
      12 hex chars of SHA-256 -- enough to catch "this isn't the file you think it is" across
      machines/runs without printing a full 64-char hash into every build log.
    #>
    param(
        [string]$RepoRoot = (Get-RepoRoot),
        $Manifest,
        [string]$CorpusRoot
    )
    if (-not $Manifest) { $Manifest = Get-CorpusManifest -RepoRoot $RepoRoot }
    if (-not $CorpusRoot) { $CorpusRoot = Get-CorpusRoot -RepoRoot $RepoRoot -Manifest $Manifest }
    $missing = @()
    $present = @()
    foreach ($corpus in $Manifest.corpora) {
        foreach ($file in $corpus.files) {
            $full = Join-Path $CorpusRoot $file.path
            if (Test-Path $full -PathType Leaf) {
                $bytes = (Get-Item $full).Length
                $hash = (Get-FileHash -Path $full -Algorithm SHA256).Hash.Substring(0, 12).ToLower()
                $present += [PSCustomObject]@{
                    Logical     = $corpus.logical_name
                    Path        = $file.path
                    Bytes       = $bytes
                    Sha256Short = $hash
                }
            } elseif ($file.required) {
                $missing += "$($corpus.logical_name):$($file.path)"
            }
        }
    }
    return [PSCustomObject]@{
        Ok         = ($missing.Count -eq 0)
        Missing    = $missing
        Present    = $present
        CorpusRoot = $CorpusRoot
    }
}

# Conformance suite (conformance/, a clone of sillsdev/fieldworks-parser-conformance at conformance.commit).
# docs/design/conformance-suite.md

$script:ConformanceSuiteUrl = 'https://github.com/sillsdev/fieldworks-parser-conformance.git'

function Get-ConformancePin {
    <#
      .DESCRIPTION
      The full commit SHA in the root file `conformance.commit` (one line). Returns $null (never throws)
      when the file is missing or does not hold exactly one 40-hex SHA; the caller folds that into its message.
    #>
    param([string]$RepoRoot = (Get-RepoRoot))
    $path = Join-Path $RepoRoot 'conformance.commit'
    if (-not (Test-Path -LiteralPath $path)) { return $null }
    $lines = @(Get-Content -LiteralPath $path | Where-Object { $_.Trim() })
    if ($lines.Count -ne 1 -or $lines[0].Trim() -notmatch '^[0-9a-f]{40}$') { return $null }
    return $lines[0].Trim()
}

function Get-ConformanceSuiteOverride {
    # HC_CONFORMANCE_SUITE=<path> points every consumer at a local copy and skips the pin check; $null when unset.
    if ($env:HC_CONFORMANCE_SUITE) { return $env:HC_CONFORMANCE_SUITE }
    return $null
}

function Get-ConformanceSuiteDir {
    # Where the suite is read from: the override when set, otherwise `<repo>/conformance`.
    param([string]$RepoRoot = (Get-RepoRoot))
    $override = Get-ConformanceSuiteOverride
    if ($override) { return $override }
    return (Join-Path $RepoRoot 'conformance')
}

function Get-SubmodulePinnedCommit {
    <#
      .DESCRIPTION
      The gitlink SHA the SUPERPROJECT's own tree records for the submodule at $Path (the `machine`
      oracle) -- read from `git ls-tree`, never `.gitmodules`' branch name, since a branch can move but
      the tree entry cannot. Returns $null (never throws) on any failure.
    #>
    param([string]$RepoRoot = (Get-RepoRoot), [Parameter(Mandatory)][string]$Path)
    $out = & git -C $RepoRoot ls-tree HEAD -- $Path 2>$null
    if (-not $out) { return $null }
    # Format: "160000 commit <40-hex-sha>\t<path>" (160000 = gitlink mode).
    if ($out -match '^\d+\s+commit\s+([0-9a-f]{40})\b') { return $Matches[1] }
    return $null
}

function Get-ConformanceDriverFileNames {
    # Non-Windows .NET builds the extensionless apphost; `.exe` stays accepted there so a hand-made symlink keeps working.
    if ($IsLinux -or $IsMacOS) { return @('hc-conformance', 'hc-conformance.exe') }
    return @('hc-conformance.exe')
}

function Get-DefaultMachineCheckouts {
    # Windows keeps the owner's known checkouts; elsewhere a `machine` sibling of the MAIN clone (found via the git common dir, so a worktree resolves it too).
    param([string]$RepoRoot = (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)))
    if ($IsWindows) { return @('C:\Users\johnm\Documents\repos\machine', 'H:\repos\machine') }
    $mainClone = $RepoRoot
    $commonLines = @(& git -C $RepoRoot rev-parse --path-format=absolute --git-common-dir 2>$null)
    $commonExit = $LASTEXITCODE  # read before narrowing the lines
    if ($commonExit -eq 0 -and $commonLines.Count -gt 0) { $mainClone = Split-Path -Parent $commonLines[0].Trim() }
    return @(Join-Path (Split-Path -Parent $mainClone) 'machine')
}

. "$PSScriptRoot/_conformance-driver.ps1"

function Find-PinMatchedConformanceDriver {
    <#
      .DESCRIPTION
      Finds a validated cached driver, then clean pin-matched worktree binaries (including the
      local submodule), then publishes a temporary export of the pin. Machine checkout defaults
      can be overridden with PANGLOSS_MACHINE_CHECKOUTS (;-separated). Returns Ok, ExePath, Detail;
      a failed build names the cache path and prerequisite that could not be satisfied.
    #>
    param([Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{40}$')][string]$PinCommit,
        [string]$RepoRoot = (Get-RepoRoot))

    # The outer @() keeps a single checkout an array; otherwise `$checkouts[0]` below is that path's first character.
    $checkouts = @(if ($env:PANGLOSS_MACHINE_CHECKOUTS) {
        $env:PANGLOSS_MACHINE_CHECKOUTS -split ';' | Where-Object { $_ }
    } else {
        Get-DefaultMachineCheckouts
    })
    $sources = @((Join-Path $RepoRoot 'machine')) + $checkouts
    $cached = Get-CachedConformanceDriver -PinCommit $PinCommit -Sources $sources
    if ($cached) { return $cached }
    $driverNames = Get-ConformanceDriverFileNames
    $relative = [IO.Path]::Combine('src', 'SIL.Machine.Morphology.HermitCrab.Conformance', 'bin', '{0}', 'net10.0', '{1}')
    $worktrees = [System.Collections.Generic.List[string]]::new()
    $worktrees.Add((Join-Path $RepoRoot 'machine'))
    foreach ($checkout in $checkouts) {
        $worktrees.Add((Join-Path (Join-Path $checkout '.worktrees') "pin-$PinCommit"))
        if (-not (Test-Path -LiteralPath $checkout)) { continue }
        $current = $null
        foreach ($line in @(& git -C $checkout worktree list --porcelain 2>$null)) {
            if ($line -like 'worktree *') { $current = $line.Substring(9) }
            elseif ($line -eq "HEAD $PinCommit" -and $current) { $worktrees.Add($current) }
        }
    }
    # A worktree with local source edits, or an exe older than its HEAD commit, may not be the pin's driver.
    $probed = @()
    foreach ($config in 'Release', 'Debug') {
        $candidates = foreach ($wt in $worktrees) {
            foreach ($name in $driverNames) { [PSCustomObject]@{ Worktree = $wt; Exe = Join-Path $wt ($relative -f $config, $name) } }
        }
        foreach ($candidate in $candidates) {
            $wt = $candidate.Worktree
            $exe = $candidate.Exe
            $probed += $exe
            if (-not (Test-Path -LiteralPath $exe)) { continue }
            # Read each exit code before narrowing to the first line: a pipeline that stops git early leaves a stale $LASTEXITCODE.
            $worktreeRootLines = @(& git -C $wt rev-parse --show-toplevel 2>$null)
            $worktreeRootExit = $LASTEXITCODE
            $worktreeRoot = $worktreeRootLines | Select-Object -First 1
            $headCommitLines = @(& git -C $wt rev-parse --verify HEAD 2>$null)
            $headCommitExit = $LASTEXITCODE
            $headCommit = $headCommitLines | Select-Object -First 1
            $candidateRoot = [IO.Path]::GetFullPath($wt).TrimEnd('\', '/')
            $reportedRoot = if ($worktreeRoot) { [IO.Path]::GetFullPath($worktreeRoot.Trim()).TrimEnd('\', '/') } else { '' }
            $pathComparison = if ($IsWindows) { [StringComparison]::OrdinalIgnoreCase } else { [StringComparison]::Ordinal }
            if ($worktreeRootExit -ne 0 -or $headCommitExit -ne 0 -or
                -not $reportedRoot.Equals($candidateRoot, $pathComparison) -or $headCommit.Trim() -ne $PinCommit) {
                $actualHead = if ($headCommitExit -eq 0 -and $headCommit) { $headCommit.Trim() } else { 'unavailable' }
                $probed[-1] += " (not a worktree at requested pin $PinCommit; HEAD: $actualHead)"
                continue
            }
            $sourceChanges = @(& git -C $wt status --porcelain --untracked-files=no 2>$null)
            if ($LASTEXITCODE -ne 0 -or $sourceChanges.Count -gt 0) { $probed[-1] += ' (worktree has source edits or status unavailable)'; continue }
            $committed = & git -C $wt log -1 --format=%ct HEAD 2>$null
            if ($committed -and (Get-Item -LiteralPath $exe).LastWriteTimeUtc -lt [DateTimeOffset]::FromUnixTimeSeconds([long]$committed).UtcDateTime) {
                $probed[-1] += ' (older than its HEAD commit)'; continue
            }
            return [PSCustomObject]@{ Ok = $true; ExePath = (Resolve-Path -LiteralPath $exe).Path; Detail = "pin-matched driver at $exe" }
        }
    }
    $built = New-CachedConformanceDriver -PinCommit $PinCommit -Sources ($sources + @($worktrees))
    if ($built.Ok) { return $built }
    $detail = "no conformance driver ($($driverNames -join ' or ')) built from Machine commit $PinCommit. Probed: $($probed -join '; '). " +
        $built.Detail
    return [PSCustomObject]@{ Ok = $false; ExePath = $null; Detail = $detail }
}

function Get-ConformanceMirrorPath {
    <#
      .DESCRIPTION
      The per-user bare mirror of the suite, one per remote URL so a test remote never shares one with the real suite.
      $null when PANGLOSS_CONFORMANCE_MIRROR=off, on Windows, and in CI (a CI job clones once and has no second worktree).
    #>
    param([string]$CacheHome = $(if ($env:XDG_CACHE_HOME) { $env:XDG_CACHE_HOME } else { Join-Path $HOME '.cache' }))
    if ($env:PANGLOSS_CONFORMANCE_MIRROR -eq 'off' -or $IsWindows -or $env:GITHUB_ACTIONS) { return $null }
    $sha = [Security.Cryptography.SHA256]::Create()
    $key = -join ($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($script:ConformanceSuiteUrl))[0..5] | ForEach-Object { $_.ToString('x2') })
    Join-Path $CacheHome "pangloss/conformance-mirror-$key.git"
}

function Test-ConformanceMirrorValid {
    param([Parameter(Mandatory)][string]$Path)
    $bare = "$(& git -C $Path rev-parse --is-bare-repository 2>$null)".Trim()
    return ($LASTEXITCODE -eq 0 -and $bare -eq 'true' -and (Test-Path -LiteralPath (Join-Path $Path 'objects')))
}

function Copy-ConformanceFromMirror {
    <#
      .DESCRIPTION
      Fills -Destination with a checkout of the suite at exactly -Pin from the per-user bare mirror, creating or
      topping up the mirror under a lock first (one network fetch for every worktree on the machine). The clone is
      hardlinked, not --shared, so deleting the mirror never breaks a checkout. Returns $true only when
      -Destination's HEAD was read back as -Pin; on any failure it leaves nothing at -Destination and returns
      $false, and the caller falls back to a plain clone. A mirror that cannot supply the pin, or whose checkout is not the pin, is removed under the lock so the next run rebuilds it;
      a healthy mirror is kept when the destination is what failed. Stale mirror.new-* directories over an hour old are cleaned.
    #>
    param([Parameter(Mandatory)][string]$Pin, [Parameter(Mandatory)][string]$Destination)
    $mirror = Get-ConformanceMirrorPath
    if (-not $mirror) { return $false }
    $lock = $null
    try {
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $mirror) | Out-Null
        $deadline = [DateTime]::UtcNow.AddSeconds(120)
        while ($null -eq $lock) {
            try { $lock = [IO.File]::Open("$mirror.lock", 'OpenOrCreate', 'ReadWrite', 'None') }
            catch [IO.IOException] {
                if ([DateTime]::UtcNow -gt $deadline) { Write-Host '[conformance] the suite mirror lock is held for over 120 s; cloning without the mirror.' -ForegroundColor Yellow; return $false }
                Start-Sleep -Milliseconds 200
            }
        }
        $have = $false
        foreach ($stale in @(Get-ChildItem -Path "$mirror.new-*" -Directory -ErrorAction SilentlyContinue | Where-Object { $_.LastWriteTimeUtc -lt [DateTime]::UtcNow.AddHours(-1) })) {
            Remove-Item -LiteralPath $stale.FullName -Recurse -Force -ErrorAction SilentlyContinue
        }
        if ((Test-Path -LiteralPath $mirror) -and -not (Test-ConformanceMirrorValid -Path $mirror)) {
            Remove-Item -LiteralPath $mirror -Recurse -Force -ErrorAction SilentlyContinue
        }
        if (Test-Path -LiteralPath $mirror) {
            & git -C $mirror cat-file -e "$Pin^{commit}" 2>$null
            $have = ($LASTEXITCODE -eq 0)
        } else {
            $half = "$mirror.new-$PID"
            if (Test-Path -LiteralPath $half) { Remove-Item -LiteralPath $half -Recurse -Force }
            Write-Host '[conformance] creating the per-user suite mirror ...' -ForegroundColor Cyan
            $null = & git clone --quiet --bare $script:ConformanceSuiteUrl $half 2>&1
            if ($LASTEXITCODE -ne 0) { Remove-Item -LiteralPath $half -Recurse -Force -ErrorAction SilentlyContinue; return $false }
            Move-Item -LiteralPath $half -Destination $mirror
            & git -C $mirror cat-file -e "$Pin^{commit}" 2>$null
            $have = ($LASTEXITCODE -eq 0)
        }
        if (-not $have) {
            $null = & git -C $mirror fetch --quiet --no-tags origin $Pin 2>&1
            if ($LASTEXITCODE -ne 0) { return $false }
        }
        $null = & git clone --quiet --local --no-checkout $mirror $Destination 2>&1
        $cloned = ($LASTEXITCODE -eq 0)
        if ($cloned) {
            $null = & git -C $Destination remote set-url origin $script:ConformanceSuiteUrl 2>&1
            $null = & git -C $Destination checkout --quiet --detach $Pin 2>&1
            $cloned = ($LASTEXITCODE -eq 0)
            # A mirror missing a blob can still exit 0 from checkout and leave the file deleted: a dirty status is a failed checkout.
            if ($cloned) { $cloned = (@(& git -C $Destination status --porcelain 2>$null).Count -eq 0 -and $LASTEXITCODE -eq 0) }
        }
        $head = if ($cloned) { "$(& git -C $Destination rev-parse HEAD 2>$null)".Trim() } else { '' }
        if ($cloned -and $head -eq $Pin) { return $true }
        # Leave nothing behind. A mirror that verifies is kept: the destination was at fault, not the mirror.
        if (Test-Path -LiteralPath $Destination) { Remove-Item -LiteralPath $Destination -Recurse -Force -ErrorAction SilentlyContinue }
        $null = & git -C $mirror rev-list --objects --quiet $Pin 2>&1
        $mirrorHealthy = ($LASTEXITCODE -eq 0)
        if ($cloned -or -not $mirrorHealthy) {
            Write-Host '[conformance] the suite mirror did not yield the pin; removing it so the next run rebuilds it.' -ForegroundColor Yellow
            Remove-Item -LiteralPath $mirror -Recurse -Force -ErrorAction SilentlyContinue
        }
        return $false
    } catch {
        return $false
    } finally {
        if ($lock) { $lock.Dispose() }
    }
}


function Sync-ConformanceSuite {
    <#
      .DESCRIPTION
      Makes `conformance/` a `git clone --filter=blob:none` of the suite at exactly the commit named in
      `conformance.commit`, with no manual git step. Callers: pg.ps1 preflight (fail-CLOSED with
      $script:ExitCodeConformanceSuiteMissing before Cargo starts when Ok=$false), `pg.ps1 -Mode
      new-worktree` (best-effort, so a fresh worktree is born ready), `-Mode doctor`, and
      rust/tools/conformance.ps1 (a standalone front end onto this same function).

      - HC_CONFORMANCE_SUITE=<path> set: that directory is used as is and the pin is not checked.
      - Already at the pin: two local git reads, no network, no git writes.
      - At another commit: moved to the pin (fetching it if missing) unless the checkout has
        uncommitted changes, in which case it is left alone and Ok=$false names what to do.
      - Absent: cloned into a temp directory beside it and renamed, so a half clone never sits at `conformance/`.

      The `machine` submodule (the oracle's source) is not touched here.

      Returns a PSCustomObject with:
        Ok               bool -- $true means the suite is usable at the pin (or at the override).
        Mode             'override' | 'already-present' | 'cloned' | 'moved' | 'dirty' | 'failed'
        Detail           human-readable summary, always safe to print as-is.
        RecoveryCommand  the exact command to run by hand; '' when Ok.
    #>
    param([string]$RepoRoot = (Get-RepoRoot))

    $recover = "pwsh `"$(Join-Path $RepoRoot 'rust/tools/conformance.ps1')`""
    $fail = { param($mode, $detail, $cmd) [PSCustomObject]@{ Ok = $false; Mode = $mode; Detail = $detail; RecoveryCommand = $cmd } }

    $override = Get-ConformanceSuiteOverride
    if ($override) {
        if (-not (Test-Path -LiteralPath (Join-Path $override 'constructs.txt'))) {
            return & $fail 'failed' "HC_CONFORMANCE_SUITE=$override is not a conformance suite checkout (no constructs.txt there)" 'unset HC_CONFORMANCE_SUITE, or point it at a checkout of the suite'
        }
        return [PSCustomObject]@{ Ok = $true; Mode = 'override'; Detail = "using HC_CONFORMANCE_SUITE=$override (pin not checked)"; RecoveryCommand = '' }
    }

    $pin = Get-ConformancePin -RepoRoot $RepoRoot
    if (-not $pin) {
        return & $fail 'failed' "conformance.commit is missing or does not hold exactly one full 40-hex commit SHA (looked in $RepoRoot)" "restore conformance.commit from git: git -C `"$RepoRoot`" checkout -- conformance.commit"
    }
    $suiteDir = Join-Path $RepoRoot 'conformance'
    $short = $pin.Substring(0, 12)

    if (Test-Path -LiteralPath $suiteDir) {
        if (-not (Test-Path -LiteralPath (Join-Path $suiteDir '.git'))) {
            return & $fail 'failed' "$suiteDir exists but is not a git clone; move it aside and re-run" "mv `"$suiteDir`" `"$suiteDir.old`"; $recover"
        }
        $head = (& git -C $suiteDir rev-parse HEAD 2>$null)
        $headExit = $LASTEXITCODE
        $head = if ($headExit -eq 0 -and $head) { "$head".Trim() } else { '' }
        if ($head -eq $pin) {
            return [PSCustomObject]@{ Ok = $true; Mode = 'already-present'; Detail = "conformance is at the pinned commit $short (local git reads only, no network)"; RecoveryCommand = '' }
        }
        # A different commit: a stale suite must never run silently, but local edits must never be thrown away.
        $dirty = @(& git -C $suiteDir status --porcelain 2>$null)
        if ($dirty.Count -gt 0) {
            return & $fail 'dirty' "conformance/ is at $(if ($head) { $head.Substring(0, 12) } else { 'an unreadable commit' }) but conformance.commit pins $short, and conformance/ has uncommitted changes ($($dirty.Count) path(s)); left alone. Commit or discard them in $suiteDir, or set HC_CONFORMANCE_SUITE to use that copy as is." $recover
        }
        $moveCmd = "git -C `"$suiteDir`" fetch origin $pin; git -C `"$suiteDir`" checkout --detach $pin"
        & git -C $suiteDir cat-file -e "$pin^{commit}" 2>$null
        if ($LASTEXITCODE -ne 0) {
            Write-Host "[conformance] fetching $short ..." -ForegroundColor Cyan
            $out = & git -C $suiteDir fetch --no-tags origin $pin 2>&1
            if ($LASTEXITCODE -ne 0) {
                return & $fail 'failed' "conformance/ is at another commit and fetching the pinned $short failed (offline?): $($out -join ' | ')" $moveCmd
            }
        }
        Write-Host "[conformance] moving conformance/ to the pinned commit $short ..." -ForegroundColor Cyan
        $out = & git -C $suiteDir checkout --detach $pin 2>&1
        if ($LASTEXITCODE -ne 0) {
            return & $fail 'failed' "checkout of the pinned $short failed: $($out -join ' | ')" $moveCmd
        }
        return [PSCustomObject]@{ Ok = $true; Mode = 'moved'; Detail = "conformance moved to the pinned commit $short"; RecoveryCommand = '' }
    }

    # Absent: clone beside it, then rename, so an interrupted clone never leaves a half checkout at conformance/.
    $tmp = Join-Path $RepoRoot ".conformance-clone-$PID"
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force }
    if (Copy-ConformanceFromMirror -Pin $pin -Destination $tmp) {
        Move-Item -LiteralPath $tmp -Destination $suiteDir
        return [PSCustomObject]@{ Ok = $true; Mode = 'cloned'; Detail = "conformance cloned at $short (from the per-user mirror)"; RecoveryCommand = '' }
    }
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
    Write-Host "[conformance] conformance/ not found -- cloning the suite at $short ..." -ForegroundColor Cyan
    $out = & git clone --quiet --filter=blob:none --no-checkout $script:ConformanceSuiteUrl $tmp 2>&1
    if ($LASTEXITCODE -eq 0) {
        $out = & git -C $tmp checkout --quiet --detach $pin 2>&1
    }
    if ($LASTEXITCODE -ne 0) {
        if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
        return & $fail 'failed' "cloning the suite at $short failed (offline, or the commit is not in $script:ConformanceSuiteUrl): $($out -join ' | ')" $recover
    }
    Move-Item -LiteralPath $tmp -Destination $suiteDir
    return [PSCustomObject]@{ Ok = $true; Mode = 'cloned'; Detail = "conformance cloned at $short"; RecoveryCommand = '' }
}

# --- Disk reserve: pure decision logic, unit-testable without touching a real disk. ---

function Test-DiskReserve {
    <#
      .DESCRIPTION
      A separate, lower bar than Resolve-TargetDir's SSD/HDD placement preference: that one picks
      where to build, this one is the last-resort "the chosen drive is nearly full" safety gate that
      must reject the build outright. [Nullable[double]], not [double]: a plain [double] parameter
      would coerce a passed $null to 0.0, making "unknown" indistinguishable from "0GB free".
    #>
    param(
        [Nullable[double]]$FreeGB,
        [double]$MinFreeGB = 5
    )
    if ($null -eq $FreeGB) {
        return [PSCustomObject]@{ Ok = $true; Detail = 'free space unknown (drive not queryable) -- not blocking on it'; FreeGB = $null }
    }
    $ok = $FreeGB -ge $MinFreeGB
    return [PSCustomObject]@{
        Ok     = $ok
        Detail = if ($ok) {
            "${FreeGB}GB free (>= ${MinFreeGB}GB reserve)"
        } else {
            "${FreeGB}GB free (< ${MinFreeGB}GB reserve) -- refusing to start a build that could fill the drive"
        }
        FreeGB = $FreeGB
    }
}

function Get-WorktreeProcessClaims {
    <#
      .DESCRIPTION
      PIDs whose working directory or an open file is under -Path, read from /proc (-ProcRoot is replaced by
      tests). A process this user cannot inspect is skipped. Off Linux there is no census, so it throws and
      the caller refuses rather than treating "could not look" as "nobody is there".
    #>
    param([Parameter(Mandatory)][string]$Path, [string]$ProcRoot = '/proc')
    if (-not (Test-Path -LiteralPath $ProcRoot -PathType Container)) { throw "process census unavailable: $ProcRoot does not exist" }
    $prefix = $Path.Replace('\', '/').TrimEnd('/') + '/'
    $claims = @()
    foreach ($dir in Get-ChildItem -LiteralPath $ProcRoot -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^\d+$' }) {
        $targets = @()
        try { $targets += (Get-Item -LiteralPath (Join-Path $dir.FullName 'cwd') -Force -ErrorAction Stop).LinkTarget } catch { }
        try { $targets += @(Get-ChildItem -LiteralPath (Join-Path $dir.FullName 'fd') -Force -ErrorAction Stop | ForEach-Object { $_.LinkTarget }) } catch { }
        $hit = @($targets | Where-Object { $_ -and (($_.Replace('\', '/').TrimEnd('/') + '/').StartsWith($prefix, [StringComparison]::Ordinal)) }) | Select-Object -First 1
        if ($hit) { $claims += [PSCustomObject]@{ ProcessId = [int]$dir.Name; Target = $hit } }
    }
    return @($claims)
}

function Get-WorktreeRemovalRefusal {
    <#
      .DESCRIPTION
      The first reason deleting this worktree could lose work or pull it out from under someone, or $null:
      detached HEAD (its commits live only in the reflog this deletion clears), a branch with no upstream or
      commits not pushed to it, a `git worktree lock`, or a process with its cwd or an open file inside.
    #>
    param([Parameter(Mandatory)][string]$Path, [string]$ProcRoot = '/proc')
    & git -C $Path symbolic-ref -q HEAD 2>$null | Out-Null
    if ($LASTEXITCODE -ne 0) { return [PSCustomObject]@{ Refusal = 'detached-head'; Detail = "$Path has a detached HEAD; commits not on a branch would be lost" } }
    $ahead = & git -C $Path rev-list --count '@{u}..HEAD' 2>$null
    if ($LASTEXITCODE -ne 0) { return [PSCustomObject]@{ Refusal = 'no-upstream'; Detail = "$Path's branch has no upstream, so nothing shows its commits are pushed" } }
    if ([int]$ahead -gt 0) { return [PSCustomObject]@{ Refusal = 'unpushed'; Detail = "$Path has $ahead commit(s) not pushed to its upstream" } }
    $listing = @(& git -C $Path worktree list --porcelain 2>$null)
    $block = $false
    foreach ($line in $listing) {
        if ($line -match '^worktree (.+)$') { $block = ((Resolve-ComparablePath -Path $Matches[1]) -eq (Resolve-ComparablePath -Path $Path)) }
        elseif ($block -and $line -match '^locked') { return [PSCustomObject]@{ Refusal = 'locked'; Detail = "$Path is locked (git worktree lock)" } }
    }
    try { $claims = @(Get-WorktreeProcessClaims -Path (Resolve-ComparablePath -Path $Path) -ProcRoot $ProcRoot) }
    catch { return [PSCustomObject]@{ Refusal = 'census-unavailable'; Detail = $_.Exception.Message } }
    if ($claims.Count -gt 0) { return [PSCustomObject]@{ Refusal = 'in-use'; Detail = "pid $($claims[0].ProcessId) has $($claims[0].Target) open or as its cwd" } }
    return $null
}

function Get-WorktreeLastActivity {
    <#
      .DESCRIPTION
      The newest of the HEAD commit date, the worktree's HEAD and reflog files in its git admin dir, and its
      root directory: a fresh checkout on an old base, or one just switched to another branch, is not idle.
    #>
    param([Parameter(Mandatory)][string]$Path)
    $times = @()
    $stamp = & git -C $Path log -1 --format=%cI 2>$null
    if ($LASTEXITCODE -eq 0 -and $stamp) { try { $times += [datetime]::Parse($stamp) } catch { } }
    $admin = & git -C $Path rev-parse --absolute-git-dir 2>$null
    if ($LASTEXITCODE -eq 0 -and $admin) {
        foreach ($f in 'HEAD', 'logs/HEAD') { $i = Get-Item -LiteralPath (Join-Path $admin $f) -Force -ErrorAction SilentlyContinue; if ($i) { $times += $i.LastWriteTime } }
    }
    $root = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if ($root) { $times += $root.LastWriteTime }
    if ($times.Count -eq 0) { return $null }
    return ($times | Measure-Object -Maximum).Maximum
}

function Remove-WorktreeBuildOutput {
    <#
      .DESCRIPTION
      Deletes only `rust/target` under one worktree: build output that a rebuild recreates, never source, a
      branch or an ignored data file. Refuses while any process has its cwd or an open file under the worktree.
      Dry run unless -Apply. Returns Ok, Freed bytes, Refusal.
    #>
    param([Parameter(Mandatory)][string]$Path, [switch]$Apply, [string]$ProcRoot = '/proc')
    $target = Join-Path (Join-Path $Path 'rust') 'target'
    if (-not (Test-Path -LiteralPath $target -PathType Container)) { return [PSCustomObject]@{ Ok = $true; Freed = [long]0; Refusal = ''; Detail = 'no rust/target' } }
    try { $claims = @(Get-WorktreeProcessClaims -Path (Resolve-ComparablePath -Path $Path) -ProcRoot $ProcRoot) }
    catch { return [PSCustomObject]@{ Ok = $false; Freed = [long]0; Refusal = 'census-unavailable'; Detail = $_.Exception.Message } }
    if ($claims.Count -gt 0) { return [PSCustomObject]@{ Ok = $false; Freed = [long]0; Refusal = 'in-use'; Detail = "pid $($claims[0].ProcessId) has $($claims[0].Target) open or as its cwd" } }
    $size = Get-TargetFileByteCount -Path $target
    if (-not $size.Ok) { return [PSCustomObject]@{ Ok = $false; Freed = [long]0; Refusal = 'unmeasurable'; Detail = $size.Detail } }
    if ($Apply) {
        try { Remove-Item -Recurse -Force -LiteralPath $target -ErrorAction Stop }
        catch { return [PSCustomObject]@{ Ok = $false; Freed = [long]0; Refusal = 'delete-failed'; Detail = $_.Exception.Message } }
    }
    return [PSCustomObject]@{ Ok = $true; Freed = $size.Bytes; Refusal = ''; Detail = $(if ($Apply) { 'removed' } else { 'would remove' }) }
}

function Get-StaleWorktreeCandidates {
    <#
      .DESCRIPTION
      Worktrees whose disk is reclaimable: every change committed, and no commit for -IdleDays.

      Removing a worktree does not delete its branch, so committed work survives and is recoverable
      with a plain checkout. The only thing a removal can destroy is uncommitted or untracked
      content -- which is exactly why a worktree with ANY dirty or untracked path is never listed
      here, however old it is. A judgement call on one of those belongs to a human.

      Deliberately does not measure directory sizes: this runs on a refusal path, and walking every
      file of dozens of checkouts would add minutes to a message whose whole purpose is to be read
      quickly. Size varies mostly with leftover build output, so the oldest are usually the largest.
    #>
    param(
        [Parameter(Mandatory)][string]$RepoRoot,
        [int]$IdleDays = 3
    )
    $found = @()
    $listing = & git -C $RepoRoot worktree list --porcelain 2>$null
    if ($LASTEXITCODE -ne 0) { return $found }
    $cutoff = (Get-Date).AddDays(-$IdleDays)
    foreach ($line in $listing) {
        if ($line -notmatch '^worktree (.+)$') { continue }
        $path = $Matches[1]
        if ((Resolve-Path -LiteralPath $path -ErrorAction SilentlyContinue).ProviderPath -eq (Resolve-Path -LiteralPath $RepoRoot).ProviderPath) { continue }
        $dirty = & git -C $path status --porcelain --untracked-files=all 2>$null
        if ($LASTEXITCODE -ne 0 -or $dirty) { continue }
        $when = Get-WorktreeLastActivity -Path $path
        if ($null -eq $when -or $when -ge $cutoff) { continue }
        $found += [PSCustomObject]@{
            Path     = $path
            Name     = Split-Path $path -Leaf
            Branch   = (& git -C $path rev-parse --abbrev-ref HEAD 2>$null)
            IdleDays = [int]((Get-Date) - $when).TotalDays
        }
    }
    return @($found | Sort-Object IdleDays -Descending)
}

function Get-RegisteredWorktreePaths {
    <#
      .DESCRIPTION
      Every path `git worktree list` knows about for this repository, main checkout FIRST (git's own
      documented ordering), so a caller can both test registration and identify the main checkout
      without a second git invocation.
    #>
    param([Parameter(Mandatory)][string]$RepoRoot)
    $paths = @()
    $listing = & git -C $RepoRoot worktree list --porcelain 2>$null
    if ($LASTEXITCODE -ne 0) { return $paths }
    foreach ($line in $listing) {
        if ($line -match '^worktree (.+)$') { $paths += $Matches[1] }
    }
    return $paths
}

function Resolve-ComparablePath {
    # git prints worktree paths with forward slashes on Windows, so every path comparison here has to normalize first.
    param([string]$Path)
    $resolved = (Resolve-Path -LiteralPath $Path -ErrorAction SilentlyContinue)
    if (-not $resolved) { return $null }
    return $resolved.ProviderPath.TrimEnd([System.IO.Path]::DirectorySeparatorChar)
}

function Remove-ManagedWorktree {
    <#
      .DESCRIPTION
      Removes ONE worktree and reclaims the target directories that removal unlocks. The two halves
      belong together: Get-TargetClassification calls a target dir `live` for exactly as long as its
      worktree is registered, so the checkout -- usually a couple of GB -- is what stands between
      several times that much build output and reclamation.

      Refuses on ANY uncommitted or untracked path, with no override parameter. Removing a worktree
      does not delete its branch, so committed work stays recoverable by checkout; uncommitted work
      is not recoverable at all, and that judgement belongs to a human rather than to a disk-pressure
      sweep. The dirty check is character-for-character the one Get-StaleWorktreeCandidates uses, so
      a worktree that sweep offers can never be one this refuses.

      Also refuses (Get-WorktreeRemovalRefusal) a detached HEAD, a branch with no upstream or unpushed
      commits, a locked worktree, and any process with its cwd or an open file inside. The removal itself is
      `stile worktree remove <path>` without --force (-Remover replaces it in tests); stile absent is a refusal.
      The ignored `conformance/` clone goes with the directory.

      Dry run is the default: without -Apply nothing is deleted and nothing is pruned, and the
      reported target dirs are what removal WOULD free -- classified against the live-slug list this
      worktree has already been subtracted from, since otherwise a preview of its own targets could
      only ever say `live`.
    #>
    param(
        [Parameter(Mandatory)][string]$RepoRoot,
        [Parameter(Mandatory)][string]$Path,
        [switch]$Apply,
        [string]$RepositoryId,
        [string[]]$Roots = @($script:SsdCacheRoot, $script:HddCacheRoot),
        # Bound explicitly by tests; otherwise sampled here, matching what gc passes Invoke-TargetGc.
        [object[]]$BusyProcesses,
        [string]$ProcRoot = '/proc',
        [scriptblock]$Remover = {
            param($WorktreePath)
            if (-not (Get-Command stile -ErrorAction SilentlyContinue)) { return [PSCustomObject]@{ Code = 127; Out = 'stile is not on PATH' } }
            $o = & stile worktree remove $WorktreePath 2>&1
            [PSCustomObject]@{ Code = $LASTEXITCODE; Out = (($o | Out-String).Trim()) }
        }
    )
    $result = [ordered]@{
        Ok               = $false
        Refusal          = ''
        Detail           = ''
        Path             = $Path
        Slug             = ''
        Branch           = ''
        Applied          = [bool]$Apply
        DirectoryRemoved = $false
        DirtyPaths       = @()
        Targets          = @()
        TargetsRemoved   = @()
        TargetsFreedGB   = 0.0
        TargetSkipReason = ''
    }

    $full = Resolve-ComparablePath -Path $Path
    if (-not $full) {
        $result.Refusal = 'missing-path'
        $result.Detail = "no such path: $Path"
        return [PSCustomObject]$result
    }
    $result.Path = $full
    $result.Slug = Split-Path $full -Leaf

    $registered = @(Get-RegisteredWorktreePaths -RepoRoot $RepoRoot | ForEach-Object { Resolve-ComparablePath -Path $_ } | Where-Object { $_ })
    if ($registered.Count -eq 0) {
        $result.Refusal = 'unregistered'
        $result.Detail = "could not read `git worktree list` for $RepoRoot -- refusing to delete a directory this repository cannot confirm it owns"
        return [PSCustomObject]$result
    }
    if ($full -eq $registered[0]) {
        $result.Refusal = 'main-checkout'
        $result.Detail = "$full is this repository's main checkout, not a worktree"
        return [PSCustomObject]$result
    }
    # Removing the tree the caller is standing in would delete the running script out from under itself.
    $runningRoot = Resolve-ComparablePath -Path $RepoRoot
    if ($runningRoot -and $full -eq $runningRoot) {
        $result.Refusal = 'running-checkout'
        $result.Detail = "$full is the worktree this command is running from"
        return [PSCustomObject]$result
    }
    if ($registered -notcontains $full) {
        $result.Refusal = 'unregistered'
        $result.Detail = "$full is not registered in `git worktree list` for this repository"
        return [PSCustomObject]$result
    }

    $dirty = @(& git -C $full status --porcelain --untracked-files=all 2>$null)
    if ($LASTEXITCODE -ne 0) {
        $result.Refusal = 'status-unreadable'
        $result.Detail = "`git status` failed in $full -- 'I could not look' is not 'there is nothing to lose'"
        return [PSCustomObject]$result
    }
    if ($dirty.Count -gt 0) {
        $result.Refusal = 'dirty'
        $result.DirtyPaths = $dirty
        $result.Detail = "$($dirty.Count) uncommitted or untracked path(s) in $full"
        return [PSCustomObject]$result
    }
    $result.Branch = (& git -C $full rev-parse --abbrev-ref HEAD 2>$null)
    $unsafe = Get-WorktreeRemovalRefusal -Path $full -ProcRoot $ProcRoot
    if ($unsafe) {
        $result.Refusal = $unsafe.Refusal
        $result.Detail = $unsafe.Detail
        return [PSCustomObject]$result
    }

    if (-not $RepositoryId) { $RepositoryId = Get-RepoIdentity -RepoRoot $RepoRoot }
    $liveAfter = @(Get-LiveWorktreeSlugs -RepoRoot $RepoRoot | Where-Object { $_ -ne $result.Slug })
    # Scoped to this slug alone: a targeted removal must never become a machine-wide sweep of every disposable dir.
    $scoped = @(Get-TargetClassification -RepositoryId $RepositoryId -Roots $Roots -LiveSlugs $liveAfter |
        Where-Object { $_.Class -eq 'disposable' -and (Split-Path $_.Path -Leaf) -eq $result.Slug })
    $result.Targets = $scoped
    $sum = ($scoped | Measure-Object SizeGB -Sum).Sum
    $result.TargetsFreedGB = if ($sum) { [math]::Round($sum, 2) } else { 0.0 }

    if (-not $Apply) {
        $result.Ok = $true
        $result.Detail = "dry run -- would remove $full and $($scoped.Count) target dir(s) totalling $($result.TargetsFreedGB)GB"
        return [PSCustomObject]$result
    }

    $removed = & $Remover $full
    if ($removed.Code -ne 0) {
        $result.Refusal = 'remove-failed'
        $result.Detail = "stile worktree remove $full exited $($removed.Code): $($removed.Out)"
        return [PSCustomObject]$result
    }
    $result.DirectoryRemoved = -not (Test-Path -LiteralPath $full)

    # Invoke-TargetGc's Mandatory array param rejects an empty $scoped outright, so skip the call.
    if ($scoped.Count -gt 0) {
        $busy = if ($PSBoundParameters.ContainsKey('BusyProcesses')) { @($BusyProcesses) } else { @(Get-LiveBuildProcesses) }
        $gc = Invoke-TargetGc -Classification $scoped -Apply -BusyProcesses $busy -Roots $Roots
        $result.TargetsRemoved = @($gc.Deleted)
        $result.TargetSkipReason = $gc.SkipReason
    }
    $result.Ok = $true
    $result.Detail = "removed $full; reclaimed $($result.TargetsRemoved.Count) of $($scoped.Count) target dir(s)"
    return [PSCustomObject]$result
}

# --- Preflight record ---

function Write-Preflight {
    <#
      .DESCRIPTION
      One record, printed before cargo starts, naming everything an agent or a human would otherwise
      have to reconstruct after the fact from a build log: worktree, commit, target dir, cache state,
      corpus state, disk state, and build slot.
    #>
    param(
        [string]$Mode,
        [string]$Profile,
        [string]$RepoRoot,
        [string]$TargetDir,
        [Parameter(Mandatory)]$BaseCheck,
        [Parameter(Mandatory)]$SccacheHealth,
        [Nullable[double]]$FreeGB,
        $DiskCheck,
        $MemoryCheck = $null,
        $CorpusState = $null,
        $ConformanceCheck = $null,
        [int]$MaxConcurrent,
        [int]$RunSlots = 0,
        [int]$Jobs = 0,
        [switch]$JobsExplicit,
        $JobsBudget = $null,
        [double]$MemoryPerJobGB = 0,
        [int]$TestThreads = 0,
        $TestThreadsBudget = $null,
        [string]$Priority = '',
        $HostCgroupProof = $null
    )
    $hostMemoryBounded = $false
    if ($HostCgroupProof -and $HostCgroupProof.PSObject.Properties['MemoryBounded']) {
        $hostMemoryBounded = [bool]$HostCgroupProof.MemoryBounded
    }
    $slug = Get-WorktreeSlug -RustRoot (Join-Path $RepoRoot 'rust')
    $head = git -C $RepoRoot rev-parse HEAD 2>$null
    $dirty = @(git -C $RepoRoot status --porcelain 2>$null).Count
    Write-Host '----- pg preflight -----' -ForegroundColor Cyan
    Write-Host "mode: $Mode  profile: $Profile"
    Write-Host "worktree: $RepoRoot  (slug: $slug)"
    Write-Host "HEAD: $head  dirty files: $dirty"
    $baseColor = if (-not $BaseCheck.Checked) { 'Yellow' } elseif ($BaseCheck.Ok) { 'Green' } else { 'Red' }
    Write-Host "base check ($($BaseCheck.Checked ? 'checked' : 'unverified')): $($BaseCheck.Detail)" -ForegroundColor $baseColor
    if ($BaseCheck.Checked -and -not $BaseCheck.Ok) {
        Write-Host "  expected: $($BaseCheck.Expected)" -ForegroundColor Red
        Write-Host "  actual:   $($BaseCheck.Actual)" -ForegroundColor Red
    }
    Write-Host "target dir: $(if ($TargetDir) { $TargetDir } else { '<cargo default>' })"
    if ($DiskCheck) {
        Write-Host "free space: $($DiskCheck.Detail)" -ForegroundColor $(if ($DiskCheck.Ok) { 'Gray' } else { 'Red' })
    }
    if ($MemoryCheck) {
        $total = if ($hostMemoryBounded) { $null } else { Get-TotalMemoryGB }
        $ofTotal = if ($null -ne $total) { " of ${total}GB total" } else { '' }
        Write-Host "free memory: $($MemoryCheck.Detail)$ofTotal" -ForegroundColor $(if ($MemoryCheck.Ok) { 'Gray' } else { 'Red' })
        # Commit charge alongside it, never instead of it -- see Get-CommitChargeGB for why the two diverge.
        $commit = if ($hostMemoryBounded) { $null } else { Get-CommitChargeGB }
        if ($commit) {
            $commitColor = if ($commit.PercentUsed -ge 90) { 'Red' } elseif ($commit.PercentUsed -ge 75) { 'Yellow' } else { 'Gray' }
            $commitDetail = if ($hostMemoryBounded) {
                'host service owns the cgroup cap; pg does not apply per-process enforcement'
            } else {
                'informational only; Rust build admission uses available physical memory'
            }
            Write-Host "commit charge: $($commit.CommittedGB)GB of $($commit.LimitGB)GB limit ($($commit.PercentUsed)% used, $($commit.FreeGB)GB uncommitted) -- $commitDetail" -ForegroundColor $commitColor
        }
    }
    if ($HostCgroupProof) {
        if ($HostCgroupProof.Ok) {
            if ($hostMemoryBounded) {
                Write-Host "host cgroup: bounded ($($HostCgroupProof.EffectiveMemoryCapBytes) bytes effective cap) -- $($HostCgroupProof.Detail)" -ForegroundColor Gray
            } else {
                Write-Host "host cgroup: unbounded -- $($HostCgroupProof.Detail)" -ForegroundColor Gray
            }
        } else {
            Write-Host "host cgroup: UNAVAILABLE -- $($HostCgroupProof.Detail)" -ForegroundColor Red
        }
    }
    # Diagnostic only (the mutexes are the real exclusion); printed because an anonymous wait looks like a deadlock.
    $slotSnapshot = $null
    foreach ($pool in @('build', 'run')) {
        $slotHolders = @(Get-SlotHolders -Pool $pool)
        if ($slotHolders.Count -eq 0) { continue }
        # Snapshot lazily, since it is costly; Get-ProcessSnapshot is Windows CIM, so Linux lists holders without a staleness verdict.
        if ($null -eq $slotSnapshot -and -not $IsLinux) { $slotSnapshot = Get-ProcessSnapshot }
        Write-Host "$pool slots in use:"
        foreach ($h in $slotHolders) {
            # Reported for both pools, but only the build pool is ever reaped -- Remove-StaleBuildSlotHolders walks it alone.
            $stale = $h.Alive -and ($null -ne $slotSnapshot) -and (Test-BuildSlotHolderStale -Holder $h -Snapshot $slotSnapshot)
            $state = if (-not $h.Alive) { 'NOT ALIVE -- stale ledger entry; the kernel hands this slot to the next waiter' }
                elseif ($stale -and $pool -eq 'build') { "alive since $($h.AcquiredAt) -- STALE: no compiler activity for 20+ min; 'pg.ps1 -Mode gc -Apply' will reap it" }
                elseif ($stale) { "alive since $($h.AcquiredAt) -- no build-shaped activity for 20+ min (not reaped: run slots are not swept)" }
                else { "alive since $($h.AcquiredAt)" }
            Write-Host "  $pool slot $($h.Slot): pid $($h.Pid) ($($h.Mode) in $($h.Worktree)) -- $state" -ForegroundColor $(if (-not $h.Alive -or $stale) { 'Yellow' } else { 'Gray' })
        }
    }
    Write-Host "sccache: $($SccacheHealth.State) -- $($SccacheHealth.Detail)" -ForegroundColor $(if ($SccacheHealth.Ok -or $SccacheHealth.State -eq 'disabled') { 'Gray' } else { 'Red' })
    if ($ConformanceCheck) {
        Write-Host "conformance suite ($($ConformanceCheck.Mode)): $($ConformanceCheck.Detail)" -ForegroundColor $(if ($ConformanceCheck.Ok) { 'Gray' } else { 'Red' })
    }
    if ($CorpusState) {
        if ($CorpusState.Ok) {
            Write-Host "corpus: present ($($CorpusState.Present.Count) file(s), root $($CorpusState.CorpusRoot))"
            foreach ($p in $CorpusState.Present) {
                Write-Host "  $($p.Logical):$($p.Path)  $($p.Bytes) bytes  sha256:$($p.Sha256Short)"
            }
        } else {
            Write-Host 'corpus: MISSING required file(s):' -ForegroundColor Red
            foreach ($m in $CorpusState.Missing) { Write-Host "  $m" -ForegroundColor Red }
        }
    }
    $runSlotsShown = if ($RunSlots -gt 0) { $RunSlots } else { $script:DefaultRunSlots }
    Write-Host "slot limits: $MaxConcurrent build, $runSlotsShown run (machine-wide convention -- see Enter-ResourceSlot)"
    if ($Jobs -gt 0) {
        # Printed with its provenance: a derivation is only shown when the number actually came FROM it.
        $why = if ($JobsExplicit) {
            'explicit -Jobs override'
        } elseif ($JobsBudget -and $JobsBudget.Bound -eq 'memory') {
            # Memory can bind the number instead of CPU; the CPU derivation is still true arithmetic but no longer the reason.
            $perJob = if ($MemoryPerJobGB -gt 0) { $MemoryPerJobGB } else { $script:MemoryPerCompileJobGB }
            $ltoNote = if ($perJob -eq $script:MemoryPerLtoLinkJobGB) { ' (fat-LTO link peak)' } else { '' }
            "$($JobsBudget.Detail); ${perJob}GB/job assumed${ltoNote} over a $(Get-InteractiveReserveGB)GB reserve"
        } else {
            "$([Environment]::ProcessorCount) logical - $script:InteractiveReserveThreads reserved; BelowNormal priority shares the rest when builds overlap"
        }
        Write-Host "cargo jobs: $Jobs per build ($why)"
    }
    if ($TestThreads -gt 0) {
        # Reported separately from jobs: they bound different phases, and a compile-capped run can still spawn 20-wide.
        $testWhy = if ($TestThreadsBudget -and $TestThreadsBudget.Bound -eq 'memory') {
            " -- $($TestThreadsBudget.Detail), ${script:MemoryPerTestProcessGB}GB/process assumed"
        } else {
            ''
        }
        Write-Host "test threads: $TestThreads concurrent test processes (default would be $([Environment]::ProcessorCount))$testWhy"
    }
    if ($Priority) {
        if ($hostMemoryBounded) {
            Write-Host "build priority: $Priority (host-service-owned; unapplied by pg)"
        } else {
            Write-Host "build priority: $Priority (inherited by rustc/link.exe -- keeps interactive daemons ahead of compiler work)"
        }
    }
    Write-Host '-------------------------' -ForegroundColor Cyan
}

# --- gc: marker-aware classification + the actual (side-effecting) deletion step, kept separate. ---

function Export-ReleaseArtifact {
    <#
      .DESCRIPTION
      Copies a successful release build's binaries OUT of the target dir into
      `dist/v<version>/`, each beside a `.sha256` file, and returns one row per binary. This is what
      replaced the gc `preserved` flag: a cache that must survive is a contradiction, and the flag
      both over-protected (16 research caches, ~110 GB) and under-protected (v0.3.0's own binary was
      deleted by gc, because its worktree's marker predated the flag).

      REFUSES rather than reporting success when the release profile produced no binary at all: an
      export that copied nothing must not read as an export. A binary the build did not refresh is
      still copied -- cargo skips relinking an up-to-date target, so requiring a new mtime here would
      refuse exactly the reproducible rebuild this is most useful for.
    #>
    param(
        [Parameter(Mandatory)][string]$TargetDir,
        [Parameter(Mandatory)][string]$RepoRoot,
        [Parameter(Mandatory)][string]$Version,
        [string[]]$BinaryNames = @('pangloss.exe', 'pangloss')
    )
    $releaseDir = Join-Path $TargetDir 'release'
    $found = @()
    foreach ($name in $BinaryNames) {
        $candidate = Join-Path $releaseDir $name
        if (Test-Path $candidate) { $found += (Get-Item $candidate) }
    }
    if ($found.Count -eq 0) {
        return [PSCustomObject]@{ Ok = $false; Detail = "no release binary under $releaseDir (looked for: $($BinaryNames -join ', '))"; Exported = @() }
    }
    $destDir = Join-Path (Join-Path $RepoRoot 'dist') "v$Version"
    New-Item -ItemType Directory -Force -Path $destDir | Out-Null
    $exported = @()
    foreach ($bin in $found) {
        $dest = Join-Path $destDir $bin.Name
        Copy-Item -LiteralPath $bin.FullName -Destination $dest -Force
        $hash = (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash
        Set-Content -Path "$dest.sha256" -Value "$hash  $($bin.Name)" -Encoding ascii
        $exported += [PSCustomObject]@{ Path = $dest; SizeMB = [math]::Round((Get-Item $dest).Length / 1MB, 1); Sha256 = $hash }
    }
    return [PSCustomObject]@{ Ok = $true; Detail = "exported $($exported.Count) binary(ies) to $destDir"; Exported = $exported }
}

function Get-WorkspaceVersion {
    # The [workspace.package] version release.ps1 stamps; every crate inherits it.
    param([Parameter(Mandatory)][string]$RustRoot)
    $toml = Join-Path $RustRoot 'Cargo.toml'
    if (-not (Test-Path $toml)) { return $null }
    $m = [regex]::Match((Get-Content $toml -Raw), '(?m)^version\s*=\s*"([^"]+)"')
    if (-not $m.Success) { return $null }
    return $m.Groups[1].Value
}

function Get-ManagedTargetDirs {
    # -Roots is a parameter so tests can point this at a temp dir instead of the real cache roots.
    param([Parameter(Mandatory)][string[]]$Roots)
    foreach ($root in $Roots) {
        if (-not (Test-Path $root)) { continue }
        Get-ChildItem $root -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -ne 'sccache' }
    }
}

function Get-TargetClassification {
    <#
      .DESCRIPTION
      Four classes -- unknown, other-repo, live, disposable -- documented in this file's
      own header; only `disposable` is ever a candidate for deletion. -LiveSlugs is a parameter
      (default calls the real Get-LiveWorktreeSlugs) so tests can inject a fixed slug list instead of
      depending on this checkout's actual `git worktree list` output.
    #>
    param(
        [Parameter(Mandatory)][string]$RepositoryId,
        [string[]]$Roots = @($script:SsdCacheRoot, $script:HddCacheRoot),
        [string[]]$LiveSlugs
    )
    if ($null -eq $LiveSlugs) { $LiveSlugs = @(Get-LiveWorktreeSlugs) }
    $out = @()
    foreach ($d in (Get-ManagedTargetDirs -Roots $Roots)) {
        $sizeGB = [math]::Round(((Get-ChildItem $d.FullName -Recurse -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum) / 1GB, 2)
        $markerPath = Get-TargetOwnershipPath -TargetDir $d.FullName
        if (-not (Test-Path $markerPath)) {
            $out += [PSCustomObject]@{ Path = $d.FullName; Class = 'unknown'; SizeGB = $sizeGB; Detail = 'no ownership marker -- gc never touches unmarked directories' }
            continue
        }
        try {
            $marker = Get-Content $markerPath -Raw | ConvertFrom-Json
        } catch {
            $out += [PSCustomObject]@{ Path = $d.FullName; Class = 'unknown'; SizeGB = $sizeGB; Detail = 'unreadable ownership marker -- treated as unmarked' }
            continue
        }
        if ($marker.repository_id -ne $RepositoryId) {
            $out += [PSCustomObject]@{ Path = $d.FullName; Class = 'other-repo'; SizeGB = $sizeGB; Detail = "owned by a different repository ($($marker.repository_id))" }
            continue
        }
        if ($LiveSlugs -contains $d.Name) {
            $out += [PSCustomObject]@{ Path = $d.FullName; Class = 'live'; SizeGB = $sizeGB; Detail = 'worktree still exists in `git worktree list`' }
            continue
        }
        $out += [PSCustomObject]@{ Path = $d.FullName; Class = 'disposable'; SizeGB = $sizeGB; Detail = 'owned by this repository, worktree no longer exists (a release binary from it lives in dist/, not here)' }
    }
    return $out
}

function Get-TargetFileByteCount {
    param([Parameter(Mandatory)][string]$Path)
    try {
        $bytes = (Get-ChildItem -LiteralPath $Path -Recurse -Force -File -ErrorAction Stop |
            Measure-Object -Property Length -Sum).Sum
        return [PSCustomObject]@{ Ok = $true; Bytes = [long]$(if ($null -eq $bytes) { 0 } else { $bytes }); Detail = '' }
    } catch {
        return [PSCustomObject]@{ Ok = $false; Bytes = [long]0; Detail = $_.Exception.Message }
    }
}

function Invoke-TargetGc {
    <#
      .DESCRIPTION
      The only function in this file allowed to delete a managed target directory. Dry-run (-Apply
      not passed) is the default and NEVER deletes anything -- $Apply defaults to $false here on
      purpose, not just at the pg.ps1 call site, so a caller that forgets to pass it explicitly fails
      safe.
    #>
    param(
        [Parameter(Mandatory)][object[]]$Classification,
        [switch]$Apply,
        [object[]]$BusyProcesses = @(),
        # Defaults to the same two roots the classifier enumerates, so the containment re-check below matches.
        [string[]]$Roots = @($script:SsdCacheRoot, $script:HddCacheRoot)
    )
    $disposable = @($Classification | Where-Object { $_.Class -eq 'disposable' })
    $result = [ordered]@{
        Disposable = $disposable
        Deleted    = @()
        SkippedDirs = @()
        BytesFreed = [long]0
        BytesWouldFree = [long]0
        Skipped    = $false
        SkipReason = ''
    }
    $busyPaths = Get-BusyTargetPaths -BusyProcesses $BusyProcesses
    $pathComparison = if ($global:PanGlossPlatformAdapter.Platform -eq 'Linux') { [StringComparison]::Ordinal } else { [StringComparison]::OrdinalIgnoreCase }
    $eligible = @()
    foreach ($d in $disposable) {
        if (-not (Test-Path -LiteralPath $d.Path -PathType Container)) { continue }
        $claim = Test-TargetDirInUse -Path $d.Path -BusyPaths $busyPaths
        if ($claim) {
            $result.SkippedDirs += [PSCustomObject]@{ Path = $d.Path; Reason = $claim }
            continue
        }
        # Re-validate containment at deletion time, guarding a future caller that hand-builds a classification list.
        $resolved = (Resolve-Path -LiteralPath $d.Path -ErrorAction SilentlyContinue)
        if (-not $resolved) {
            $result.SkippedDirs += [PSCustomObject]@{ Path = $d.Path; Reason = 'no longer resolvable' }
            continue
        }
        $full = $resolved.ProviderPath
        $contained = $false
        foreach ($root in $Roots) {
            $rootResolved = (Resolve-Path -LiteralPath $root -ErrorAction SilentlyContinue)
            if (-not $rootResolved) { continue }
            $rootFull = $rootResolved.ProviderPath.TrimEnd('\')
            # Compare against a separator suffix so a sibling root sharing a name prefix is never treated as a child.
            if ($full.StartsWith($rootFull + [System.IO.Path]::DirectorySeparatorChar, $pathComparison)) {
                $contained = $true
                break
            }
        }
        if (-not $contained) {
            throw "refusing to delete '$full': not contained in any configured cache root ($($Roots -join ', ')). This guards against a caller handing Invoke-TargetGc a path it did not enumerate."
        }
        $measurement = Get-TargetFileByteCount -Path $full
        if (-not $measurement.Ok) {
            $result.SkippedDirs += [PSCustomObject]@{ Path = $d.Path; Reason = "file sizes could not be measured: $($measurement.Detail)" }
            continue
        }
        $eligible += [PSCustomObject]@{ RequestedPath = $d.Path; ResolvedPath = $full; Bytes = $measurement.Bytes }
        $result.BytesWouldFree += $measurement.Bytes
    }
    if (-not $Apply) {
        $result.Skipped = $true
        $result.SkipReason = 'dry run (-Apply not passed) -- nothing deleted'
        return [PSCustomObject]$result
    }
    # Per-directory, never machine-wide: abstaining while ANY build lives reclaimed nothing here.
    foreach ($item in $eligible) {
        $resolved = (Resolve-Path -LiteralPath $item.RequestedPath -ErrorAction SilentlyContinue)
        if (-not $resolved) {
            $result.SkippedDirs += [PSCustomObject]@{ Path = $item.RequestedPath; Reason = 'no longer resolvable' }
            continue
        }
        $full = $resolved.ProviderPath
        $contained = $false
        foreach ($root in $Roots) {
            $rootResolved = (Resolve-Path -LiteralPath $root -ErrorAction SilentlyContinue)
            if (-not $rootResolved) { continue }
            $rootFull = $rootResolved.ProviderPath.TrimEnd([char[]]@([char]92, [char]47))
            if ($full.StartsWith($rootFull + [System.IO.Path]::DirectorySeparatorChar, $pathComparison)) {
                $contained = $true
                break
            }
        }
        if (-not $contained) {
            $result.SkippedDirs += [PSCustomObject]@{ Path = $item.RequestedPath; Reason = 'no longer contained in a configured cache root' }
            continue
        }
        $before = Get-TargetFileByteCount -Path $full
        if (-not $before.Ok) {
            $result.SkippedDirs += [PSCustomObject]@{ Path = $item.RequestedPath; Reason = "file sizes could not be rechecked before removal: $($before.Detail)" }
            continue
        }
        $removeError = ''
        try {
            Remove-Item -Recurse -Force -LiteralPath $full -ErrorAction Stop
        } catch { $removeError = $_.Exception.Message }
        if (-not (Test-Path -LiteralPath $item.RequestedPath)) {
            $result.Deleted += $item.RequestedPath
            $result.BytesFreed += $before.Bytes
            continue
        }
        $after = Get-TargetFileByteCount -Path $item.RequestedPath
        if ($after.Ok -and $before.Bytes -gt $after.Bytes) {
            $result.BytesFreed += ($before.Bytes - $after.Bytes)
        }
        $detail = if ($removeError) { $removeError } else { 'the directory remained after removal' }
        if (-not $after.Ok) { $detail += "; remaining file sizes could not be measured: $($after.Detail)" }
        $result.SkippedDirs += [PSCustomObject]@{ Path = $item.RequestedPath; Reason = "removal incomplete: $detail" }
    }
    return [PSCustomObject]$result
}

# Load the native implementation only on the host that executes it: Windows never loads the Linux adapter implicitly, and Linux uses the same importer fixture callers do so the production and contract seams cannot drift.
if ($IsLinux) {
    $script:PanGlossPlatformAdapter = Import-PanGlossPlatformAdapter -Platform Linux -ToolRoot $PSScriptRoot
    . (Join-Path $PSScriptRoot '_linux_gc.ps1')
} elseif ($IsWindows) {
    $script:PanGlossPlatformAdapter = Import-PanGlossPlatformAdapter -Platform Windows -ToolRoot $PSScriptRoot
} else {
    $script:PanGlossPlatformAdapter = [PSCustomObject]@{ Platform = 'Unknown'; Overrides = @() }
}

function ConvertTo-PgArgumentList {
    <#
      .DESCRIPTION
      Pure: the command line that re-creates a pg.ps1 invocation from its bound parameters (switches by name, values after
      their name, arrays one element each) with the remaining arguments last.
    #>
    param([Parameter(Mandatory)][hashtable]$Bound)
    $list = [System.Collections.Generic.List[string]]::new()
    foreach ($key in ($Bound.Keys | Sort-Object)) {
        if ($key -eq 'ExtraArgs') { continue }
        $v = $Bound[$key]
        if ($v -is [switch]) { if ($v.IsPresent) { $list.Add("-$key") }; continue }
        $list.Add("-$key")
        foreach ($item in @($v)) { $list.Add("$item") }
    }
    foreach ($x in @($Bound['ExtraArgs'])) { if ($null -ne $x) { $list.Add("$x") } }
    return @($list)
}

function Get-PgHandWrapHint {
    <#
      .DESCRIPTION
      Pure: the line to print when pg.ps1 was started inside a `stile run` that did not name it pg-<Mode>, else $null.
      stile records that run under the wrapper's own name, and a nested `stile run` cannot rename it. -RunScope is
      STILE_RUN_SCOPE (<class>:<run id>:...); -Cgroup is /proc/self/cgroup, whose scope name carries the run's name.
    #>
    param([string]$RunScope, [string]$Cgroup, [string]$Mode)
    if ($RunScope -notmatch '^([a-z]+):([0-9a-f]+):') { return $null }
    $class = $Matches[1]
    if ($Cgroup -notmatch "-([^-/\s]+)-$($Matches[2])\.scope") { return $null }
    $name = $Matches[1]
    if ($name -like 'pg_*') { return $null }
    return "[pg] stile records this run as ``$name``, not pg-$Mode. Do not wrap pg.ps1 in stile run; call it directly: pg.ps1 -Mode $Mode -Class $class"
}

function Invoke-PgUnderStileRun {
    <#
      .DESCRIPTION
      Runs this pg.ps1 invocation again as `stile run --class <class> -- pwsh -NoProfile -File pg.ps1 <same arguments>`,
      the only way into stile's admission, and returns the child's exit code. Returns $null, so the caller carries on in
      this process, when PANGLOSS_SKIP_ADMIT=1, when PANGLOSS_ADMITTED=1 (this process already runs under stile run, e.g.
      a child run) when stile is not on PATH (CI). The child gets PANGLOSS_ADMITTED=1 so it does not wrap
      itself again. -Runner exists so tests need no real stile.
    #>
    param(
        [Parameter(Mandatory)][hashtable]$Bound,
        [string]$Mode = '',
        [ValidateSet('urgent', 'normal', 'background')][string]$Class = 'normal',
        [string]$ScriptPath = (Join-Path $PSScriptRoot 'pg.ps1'),
        [scriptblock]$Runner = $null
    )
    if ($env:PANGLOSS_SKIP_ADMIT -eq '1') { Write-Host '[pg] stile run: skipped (PANGLOSS_SKIP_ADMIT=1)'; return $null }
    if ($env:PANGLOSS_ADMITTED -eq '1') { Write-Host '[pg] stile run: skipped (already running under stile run)'; return $null }
    if (-not $Runner -and $env:STILE_RUN_SCOPE -and (Test-Path -LiteralPath '/proc/self/cgroup')) {
        $hint = Get-PgHandWrapHint -RunScope $env:STILE_RUN_SCOPE -Cgroup (Get-Content -Raw -LiteralPath '/proc/self/cgroup') -Mode $Mode
        if ($hint) { Write-Host $hint -ForegroundColor Yellow }
    }
    if (-not $Runner) {
        if (-not (Get-Command stile -ErrorAction SilentlyContinue)) { Write-Host '[pg] stile run: skipped (stile not on PATH)'; return $null }
        # Lines stream out as strings and the exit code is the one [int] at the end; see the pass-through below.
        $Runner = { param($StileArgs) & stile @StileArgs 2>&1 | ForEach-Object { "$_" }; [int]$LASTEXITCODE }
    }
    $stileArgs = @('run', '--class', $Class, '--name', "pg-$Mode", '--', 'pwsh', '-NoProfile', '-File', $ScriptPath) + @(ConvertTo-PgArgumentList -Bound $Bound)
    Write-Host "[pg] stile run --class $Class for -Mode $Mode"
    $env:PANGLOSS_ADMITTED = '1'
    # Pass the child's output on; `$code = & stile ...` swallowed it (#1346). The one [int] the runner emits is the exit code.
    $code = 1
    try {
        & $Runner $stileArgs | ForEach-Object {
            if ($_ -is [int]) { $code = $_ } else { Write-Host "$_" }
        }
    } finally { $env:PANGLOSS_ADMITTED = $null }
    if ($code -eq 137) { Write-Host "[pg] the run was killed (exit 137), most likely by a memory limit on it or on the pane it runs in; test temp files in RAM count against that limit. The next run removes any temp root it left." -ForegroundColor Red }
    return [int]$code
}


function Get-ParseCompareSummary {
    # The counts sweep.ps1 and release-corpus-check.ps1 read from parse_compare.py's report (--multiset --work).
    param([Parameter(Mandatory)][string]$Text)
    $n = [int]([regex]::Match($Text, 'words in both: (\d+)').Groups[1].Value)
    $exact = [int]([regex]::Match($Text, 'PARSE-EXACT\s+(\d+)').Groups[1].Value)
    $capped = [int]([regex]::Match($Text, 'CAPPED\s+(\d+)\s+\(\s*[\d.]+%\)\s+\(work cap').Groups[1].Value)
    $bad = [int]([regex]::Match($Text, 'NOT parse-exact\s*(\d+)').Groups[1].Value)
    $only = [int]([regex]::Match($Text, 'only-in-rust: (\d+)').Groups[1].Value) + [int]([regex]::Match($Text, 'only-in-ref: (\d+)').Groups[1].Value)
    $more = [int]([regex]::Match($Text, 'MORE-WORK\s+(\d+)').Groups[1].Value)
    [PSCustomObject]@{ Words = $n; ParseExact = $exact; Capped = $capped; NotExact = $bad; OnlyOneSide = $only; MoreWork = $more }
}
