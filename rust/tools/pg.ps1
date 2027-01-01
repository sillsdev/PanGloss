<#
  .DESCRIPTION
  Managed entry point for the PanGloss Rust workspace; it resolves its paths from its own location. It owns target-dir
  placement, sccache, disk and slot gates, and the corpus and conformance contracts. Worktrees are `stile worktree`'s job.

  Every compile mode first applies rustfmt (commit the reflow), then refuses on comment hygiene (exit 41) and on
  clippy `-D warnings` with CI's flags (exit 40). check also lints the optimization ledger (exit 42).

  -Package takes one crate or a comma-separated list; -TestTarget and -Mode run take one.

  Modes:
    lock-refresh      `cargo update --workspace --offline`, for the release script. Takes no passthrough arguments.
    check             clippy over all targets, then pg-repo-guards.
    build             `cargo build`, --release unless -DebugProfile.
    test              the suite on the dev profile, with cargo-nextest when installed. -CompileOnly runs nothing.
                      Exit 18 when `conformance/` cannot be brought to the commit in `conformance.commit`;
                      HC_CONFORMANCE_SUITE=<path> uses a local copy instead.
    corpus-test       test, but refuses on a missing corpus file and fails when zero corpus cases ran.
    conformance-test  the conformance program only. -Scope local (conformance-staging/**) or all (plus conformance/**)
                      is required (exit 20): the two green results are different claims. With -Scope all and no
                      narrowing flags, also runs rust/tools/run-conformance.sh (reads conformance/status.yaml
                      plus local exceptions) when the
                      machine submodule, bash and python3 are available (warns loudly otherwise).
    wasm-check        builds, smokes and size-checks the shipped browser wasm (rust/tools/wasm-size-budget.sh check).
    release           fat-LTO build, then copies the binaries to dist/v<version>/ with .sha256 files (exit 28 if none).
    doc               rustdoc, the only mode that enforces the doc-link deny.
    doctor            prints the preflight record and exits non-zero on an unsafe environment; runs no cargo.
    gc                Windows only: lists (default) or ends (-Apply) orphaned build processes and stale build-slot
                      holders; -WhatIf is dry. It deletes no files. On Linux it refuses and names what to use.
    run               launches exactly one of -Example <name>, -Bin <name> or -Exe <path>; arguments after `--` go to
                      it. It takes a run slot (-MaxConcurrentRuns, default 4), or a build slot with -Heavy.

  Examples:
    pg.ps1 -Mode check
    pg.ps1 -Mode test -FailFast
    pg.ps1 -Mode corpus-test -Package pg-foma -Filter f1_sena
    pg.ps1 -Mode gc -Apply                                 (Windows)
    pg.ps1 -Mode run -Bin pangloss -- batch --threads 1 --word-timeout-ms 5000

  -Filter narrows execution only: it matches test names, and every test target is still compiled. -TestTarget <name>
  narrows compilation to one test binary. A partly matching -Filter is silent about what it left out.

  -Jobs and -TestThreads: 0 derives the value from cores and available memory
  (docs/research/build-resource-governance.md). Builds queue in their own slots (-MaxConcurrent, default 2;
  -Class urgent may use one more, -Class background never the first);
  -BuildSlotTimeoutSeconds (default 1800) bounds the wait.

  Heavy modes (all compile modes, and `run -Heavy`) re-run themselves under `stile run --class <class>` before taking a
  slot (-Class urgent|normal|background). Skipped when stile is not on PATH (CI) or PANGLOSS_SKIP_ADMIT=1.

  -Mode check and -Mode test hand `stile run` a key of their inputs (_pass-key.ps1): the same key passed in the last
  24 h returns at once. CI, STILE_NO_REUSE=1 and any unkeyable input run the check.

  A temporary probe need not pass clippy: build and run it with `-Mode run -Bin|-Example <name> -Heavy`, which has no
  lint gate. -Mode build lints first and stops before the build.

  Each run appends one JSON line to ~/.cache/pangloss/timings/pg-runs.jsonl (PANGLOSS_TIMINGS_LOG=<path|off>);
  `pg-timings.ps1` reports medians by mode.
#>
# PositionalBinding = $false: otherwise a stray cargo flag binds silently to a free parameter instead of $ExtraArgs
# (`--no-capture` once became -Filter and ran zero tests). -Mode stays positional, so `pg.ps1 build` does not prompt.
[CmdletBinding(PositionalBinding = $false)]
param(
    [Parameter(Mandatory, Position = 0)]
    [ValidateSet('lock-refresh', 'check', 'build', 'test', 'corpus-test', 'conformance-test', 'release', 'doc', 'doctor', 'gc', 'run', 'wasm-check')]
    [string]$Mode,
    # conformance-test only and MANDATORY there; no default by design (see CLAUDE.md).
    [ValidateSet('local', 'all')][string]$Scope = '',
    # One or more crate names; `-Package a,b` works under `pwsh -File` too, where it arrives as one string.
    [string[]]$Package = @(),
    # Narrows EXECUTION only, by test NAME substring -- never file/target names. See this script's own header.
    [string]$Filter = '',
    # Narrows COMPILATION: maps to cargo's `--test <name>`. See this script's own header.
    [string]$TestTarget = '',
    # run only: exactly ONE of these three selects what to run -- see this script's own header.
    [string]$Example = '',
    [string]$Bin = '',
    [string]$Exe = '',
    # run only: takes a BUILD slot for a probe that is genuinely build-sized.
    [switch]$Heavy,

    # `run` only. Without it the child's stdout goes to the inherited console, where an outer PowerShell `*>` captures NOTHING -- two long censuses lost their entire output that way. Live console output is what you give up by passing it.
    [string]$RunCaptureStdout = '',
    [switch]$DebugProfile,
    [switch]$HygieneBootstrap,
    # test only: compile exactly what the mode would run and stop before running anything.
    [switch]$CompileOnly,
    [switch]$NoNextest,
    # test only: lint and run just the tests of crates changed since -AffectedBase (and the conformance package when it is built from one); shared paths fall back to the full suite.
    [switch]$Affected,
    [string]$AffectedBase = 'origin/main',
    # Stop at the first failing test. Off by default -- see the header block.
    [switch]$FailFast,
    [int]$MaxConcurrent = 2,
    # 0 = the machine's configured run pool (PANGLOSS_RUN_SLOTS, default 4); see this script's own header.
    [int]$MaxConcurrentRuns = 0,
    # 0 = derive from the machine; see this script's own header.
    [int]$Jobs = 0,
    # 0 = same derivation as -Jobs, but for a different phase: this caps test-process execution, not compilation.
    [int]$TestThreads = 0,
    # BelowNormal by default so sshd and Chrome Remote Desktop's encoder preempt compiler work.
    [ValidateSet('Idle', 'BelowNormal', 'Normal')][string]$Priority = 'BelowNormal',
    # 30 minutes: long enough not to trip on a normal queue, short enough to report a genuinely wedged holder.
    [int]$BuildSlotTimeoutSeconds = 1800,
    # The stile run priority class heavy modes run under (urgent: work that blocks the release queue).
    [ValidateSet('urgent', 'normal', 'background')][string]$Class = 'normal',
    [switch]$NoSccache,
    [switch]$Apply,
    [switch]$WhatIf,
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$ExtraArgs = @()
)

# Read before anything here sets a variable: the pass-reuse key hashes what the caller passed in.
$entryEnvironment = @{}
foreach ($entry in [Environment]::GetEnvironmentVariables().GetEnumerator()) { $entryEnvironment[$entry.Key] = $entry.Value }

. "$PSScriptRoot\_common.ps1"
. "$PSScriptRoot\_timings.ps1"

$Package = @(Split-PackageList -Package $Package)

# Run receipt (rust/tools/_timings.ps1): one JSON line per run; never changes the run's result.
$script:PgRunClock = [Diagnostics.Stopwatch]::StartNew()
$script:PgTryClock = $null
$script:PgBuildMark = $null
$script:PgSlotSeconds = $null
$script:PgBuildSince = $null
$script:PgTestWriteBytes = $null
$script:PgVoidReason = ''
$script:PgSkipped = [Collections.Generic.List[string]]::new()
# Set on the run under `stile run --key`: the key it was recorded under and the state hash behind it.
$script:PgPassKey = "$env:PANGLOSS_PASS_KEY"
$passState = "$env:PANGLOSS_PASS_STATE"
# Written only at the very end of a genuine exit-0 completion, never in finally.
$passCompleteFile = "$env:PANGLOSS_PASS_COMPLETE_FILE"
Remove-Item Env:PANGLOSS_PASS_KEY, Env:PANGLOSS_PASS_STATE, Env:PANGLOSS_PASS_COMPLETE_FILE -ErrorAction SilentlyContinue
function Save-PgRunReceipt {
    param([int]$ExitCode)
    try {
        $total = $script:PgRunClock.Elapsed.TotalSeconds
        $work = if ($script:PgTryClock) { $script:PgTryClock.Elapsed.TotalSeconds } else { 0.0 }
        $build = if ($null -ne $script:PgBuildMark) { $script:PgBuildMark } else { $work }
        $output = if ($script:PgBuildSince) { Get-PgBuildOutput -SinceUtc $script:PgBuildSince -TargetDir (Get-CargoTargetDir -RustRoot (Get-RustRoot)) }
        $rec = New-PgTimingRecord -Mode $Mode -RepoRoot (Get-RepoRoot) -ExitCode $ExitCode `
            -SlotSeconds $script:PgSlotSeconds -BuildSeconds $build -TestSeconds ($work - $build) -TotalSeconds $total `
            -Output $output -TestWriteBytes $script:PgTestWriteBytes `
            -Filter $Filter -Key $script:PgPassKey -Void $script:PgVoidReason `
            -Packages @(Get-ExplicitPackageNames -Package $Package -ExtraArgs $ExtraArgs)
        $null = Write-PgTimingRecord -Record $rec
    } catch { }
}

if (-not $IsWindows -and -not $IsLinux) {
    Write-Host '[pg] unsupported platform: this tool supports Windows and Linux only.' -ForegroundColor Red
    exit $script:ExitCodeUnsupportedPlatform
}
if ($IsLinux -and $Mode -eq 'gc') {
    Write-Host '[pg] -Mode gc is Windows only: on Linux use `stile worktree remove <path>` for a finished worktree, `stile reap <pid>` for a leftover process, or `cargo clean` for build output.' -ForegroundColor Red
    exit 2
}
if ($WhatIf -and $Mode -ne 'gc') {
    Write-Host '[pg] -WhatIf applies to -Mode gc only.' -ForegroundColor Red
    exit 2
}
if ($DebugProfile -and $Mode -notin @('build', 'run')) {
    Write-Host '[pg] -DebugProfile applies to -Mode build and run only; every other mode already uses the dev profile.' -ForegroundColor Red
    exit 2
}
if ($Package.Count -gt 1 -and ($Mode -eq 'run' -or $TestTarget)) {
    Write-Host "[pg] -Mode run and -TestTarget take one -Package; got $($Package -join ', ')." -ForegroundColor Red
    exit 2
}
if ($Affected -and ($Mode -ne 'test' -or $Package -or $TestTarget -or $Filter)) {
    Write-Host '[pg] -Affected applies to plain -Mode test only (not with -Package, -TestTarget or -Filter).' -ForegroundColor Red
    exit 2
}
if ($CompileOnly -and $Mode -ne 'test') {
    Write-Host '[pg] -CompileOnly applies to -Mode test only.' -ForegroundColor Red
    exit 2
}
# FIRST thing after loading the library: every mode below resolves paths from the CWD-derived repo root.
Assert-ScriptAndCwdAgreeOnWorktree -ScriptRoot $PSScriptRoot

# Binder-proof passthrough for callers that cannot use the call operator; appended AFTER $ExtraArgs so an explicit arg still wins.
if ($env:PANGLOSS_EXTRA_ARGS) {
    $ExtraArgs = @($ExtraArgs) + @(Split-ExtraArgsSpec $env:PANGLOSS_EXTRA_ARGS)
}
if ($Mode -eq 'lock-refresh' -and ($ExtraArgs.Count -gt 0 -or $Package -or $TestTarget -or $Filter -or $Scope)) {
    Write-Host '[pg] -Mode lock-refresh accepts no Cargo passthrough args, package/test selectors, or conformance scope; the release lock refresh must stay workspace-wide and offline.' -ForegroundColor Red
    exit 2
}
if ($Mode -eq 'wasm-check' -and ($ExtraArgs.Count -gt 0 -or $Package -or $TestTarget -or $Filter -or $Scope)) {
    Write-Host '[pg] -Mode wasm-check builds and checks the shipped pg-wasm package; drop Cargo passthrough args, package/test selectors, and conformance scope.' -ForegroundColor Red
    exit 2
}
if ($Mode -eq 'wasm-check' -and -not (Get-Command bash -ErrorAction SilentlyContinue)) {
    Write-Host '[pg] -Mode wasm-check requires bash on PATH to run rust/tools/wasm-size-budget.sh.' -ForegroundColor Red
    exit 2
}
if ($HygieneBootstrap -and ($Mode -ne 'build' -or ($Package -join ',') -ne 'pg-comment-hygiene' -or -not $DebugProfile -or $ExtraArgs.Count -gt 0 -or $TestTarget -or $Filter -or $Bin -or $Example -or $Exe -or $Scope)) {
    Write-Host '[pg] -HygieneBootstrap requires exactly -Mode build -Package pg-comment-hygiene -DebugProfile, without Cargo passthrough arguments.' -ForegroundColor Red
    exit 2
}

# Refuse an unclaimed scope before ANY work -- no build slot, no cargo, no suite fetch.
if ($Mode -eq 'conformance-test' -and [string]::IsNullOrWhiteSpace($Scope)) {
    Write-Host "[pg] conformance-test requires -Scope, and has no default." -ForegroundColor Red
    Write-Host "     -Scope local  conformance-staging/** only (this repo's own fixtures)"
    Write-Host "     -Scope all    those plus conformance/** (every upstream fixture)"
    Write-Host "     A green conformance run has to say what it covered, so this will not guess."
    exit $script:ExitCodeConformanceScopeUnclaimed
}
# -Scope on a mode that cannot honour it would read as scoping while scoping nothing.
if ($Scope -and $Mode -ne 'conformance-test') {
    Write-Host "[pg] -Scope applies to -Mode conformance-test only; '$Mode' would ignore it." -ForegroundColor Red
    Write-Host "     -Mode test and -Mode corpus-test always cover every fixture, and say so."
    exit $script:ExitCodeConformanceScopeUnclaimed
}

# Conformance is one program, so the mode selects it and takes no other selection.
if ($Mode -eq 'conformance-test') {
    if ($Package -and ($Package -join ',') -ne 'pg-conformance-fixtures') {
        Write-Host "[pg] conformance-test runs pg-conformance-fixtures; drop -Package $Package." -ForegroundColor Red
        exit 2
    }
    $Package = 'pg-conformance-fixtures'
}

$inCi = [bool]$env:GITHUB_ACTIONS
# Set by Invoke-PgUnderStileRun after outer pg.ps1 ran sccache probe, hooksPath, conformance sync, fresh-tree, rustfmt, hygiene, and oversized checks.
$preflightDone = ($env:PANGLOSS_ADMITTED -eq '1') -and ($env:PANGLOSS_PREFLIGHT_DONE -eq '1')
Remove-Item Env:PANGLOSS_PREFLIGHT_DONE -ErrorAction SilentlyContinue

$repoRoot = Get-RepoRoot
$rustRoot = Get-RustRoot
$startTimes = if ($script:PgPassKey) { try { Get-PgWriteTimes -RepoRoot $repoRoot } catch { $null } }

function Get-DiskRecoveryHint {
    'recovery: remove finished worktrees (stile worktree list PanGloss, then stile worktree remove <path>), or run cargo clean in a lane you keep.'
}

if ($Mode -eq 'run') {
    # Fail fast on usage errors before the expensive preflight machinery below runs; the -Exe existence check stays here since it touches the filesystem.
    $runTargetCheck = Resolve-RunTarget -Example $Example -Bin $Bin -Exe $Exe
    if (-not $runTargetCheck.Ok) {
        Write-Host "[pg] $($runTargetCheck.Detail)" -ForegroundColor Red
        exit 2
    }
    if ($Exe -and -not (Test-Path -LiteralPath $Exe -PathType Leaf)) {
        Write-Host "[pg] -Mode run: -Exe path not found: $Exe" -ForegroundColor Red
        exit 2
    }
}

if ($NoSccache) {
    # Explicit and noisy: forcing MaxConcurrent to 1 stops no-cache from also doubling uncached CPU/disk contention.
    Write-Host '[pg] NO-CACHE EMERGENCY MODE (-NoSccache): this build will not share compiled artifacts with any other worktree. Forcing MaxConcurrent=1.' -ForegroundColor Magenta
    $MaxConcurrent = 1
}

# Validate pool widths before anything runs; MaxConcurrentRuns=0 means the default, negatives never do.
if ($MaxConcurrent -lt 1 -or $MaxConcurrent -gt $script:MaxResourceSlotWidth) {
    Write-Host "[pg] -MaxConcurrent must be in 1..$($script:MaxResourceSlotWidth); got $MaxConcurrent." -ForegroundColor Red
    exit 2
}
if ($MaxConcurrentRuns -lt 0 -or $MaxConcurrentRuns -gt $script:MaxResourceSlotWidth) {
    Write-Host "[pg] -MaxConcurrentRuns must be 0 (configured default) or in 1..$($script:MaxResourceSlotWidth); got $MaxConcurrentRuns." -ForegroundColor Red
    exit 2
}

# Resolved once, here, because the run pool's width narrows the BUILD job budget below as well as bounding runs.
$runSlots = if ($MaxConcurrentRuns -gt 0) { $MaxConcurrentRuns } else { $script:DefaultRunSlots }
if ($runSlots -lt 1 -or $runSlots -gt $script:MaxResourceSlotWidth) {
    Write-Host "[pg] configured run-slot width must be in 1..$($script:MaxResourceSlotWidth); got $runSlots." -ForegroundColor Red
    exit 2
}

# Computed AFTER -NoSccache (which can lower MaxConcurrent) since the job budget is per-slot, and narrowed by
# available memory as well as cores. docs/research/build-resource-governance.md
$availableMemGB = Get-AvailableMemoryGB
$memCheck = Test-MemoryReserve -AvailableGB $availableMemGB

# `run -Exe` compiles nothing, so it must not be counted in this COMPILE-time process memory estimate -- see Get-MemoryPerProcessGB.
$fatLto = ($Mode -in @('release', 'wasm-check')) -or (($Mode -eq 'build') -and (-not $DebugProfile)) -or (($Mode -eq 'run') -and (-not $Exe) -and (-not $DebugProfile))
$perJobMemGB = Get-MemoryPerProcessGB -FatLto:$fatLto

$jobsExplicit = ($Jobs -gt 0)
if (-not $jobsExplicit) { $Jobs = Get-PgDefaultJobs -AvailableMemGB $availableMemGB -PerJobMemGB $perJobMemGB -MaxConcurrent $MaxConcurrent -RunSlots $runSlots }
$env:CARGO_BUILD_JOBS = "$Jobs"

# The EXECUTION half: CARGO_BUILD_JOBS bounds compilation only, and nextest/libtest fan out test processes
# at their own uncapped default. Sized against a heavier per-process allowance. docs/research/build-resource-governance.md
$testThreadsExplicit = ($TestThreads -gt 0)
$testThreadsBudget = Resolve-ConcurrencyBudget -CpuBudget (Get-CargoJobBudget -MaxConcurrent 1 -RunSlots 0) `
    -MemoryBudget (Get-MemoryProcessBudget -AvailableGB $availableMemGB -PerProcessGB $script:MemoryPerTestProcessGB -MaxConcurrent 1) `
    -Explicit:$testThreadsExplicit
if (-not $testThreadsExplicit) {
    $TestThreads = $testThreadsBudget.Value
    if ($TestThreads -gt $script:MaxTestThreads) { $TestThreads = $script:MaxTestThreads }
}

if ($HygieneBootstrap) {
    # Outside rust/target, so no tree records its own path in target dep-info.
    . (Join-Path $PSScriptRoot '_comment-hygiene-tool.ps1')
    $targetDir = Get-HygieneBootstrapTargetDir
    New-Item -ItemType Directory -Force -Path $targetDir | Out-Null
} else {
    $targetDir = Resolve-TargetDir -RustRoot $rustRoot
}
if ($targetDir) { $env:CARGO_TARGET_DIR = $targetDir }

# Linux requires sccache; the only ways around it are explicit and echoed: -NoSccache or PANGLOSS_SCCACHE=off.
$sccacheOff = $NoSccache -or ($env:PANGLOSS_SCCACHE -eq 'off')
if ($sccacheOff -and -not $NoSccache) {
    Write-Host '[pg] PANGLOSS_SCCACHE=off: building without sccache on purpose.' -ForegroundColor Yellow
}
$sccacheOnPath = [bool](Get-Command sccache -CommandType Application -ErrorAction SilentlyContinue)
$sccacheBlocker = if ($sccacheOff) { $null } else { Get-SccacheBlocker -TargetDir $targetDir -Installed $sccacheOnPath }
if (-not $sccacheBlocker) {
    $usedSccache = $false
    if (-not $sccacheOff) {
        try { $usedSccache = Use-Sccache }
        catch { $sccacheBlocker = [PSCustomObject]@{ Code = $script:ExitCodeCacheUnavailable; Message = "sccache setup failed: $($_.Exception.Message) Or pass -NoSccache or set PANGLOSS_SCCACHE=off to build uncached on purpose." } }
    }
    # A port the caller named must already have a server: a client would otherwise auto-start one there and every later check would pass.
    if ($usedSccache) { $sccacheBlocker = Get-SccachePortBlocker }
    $sccacheHealth = if ($sccacheBlocker) {
        [PSCustomObject]@{ State = 'unreachable'; Ok = $false; Detail = 'no server on the configured port' }
    } elseif ($usedSccache) {
        Test-SccacheHealth
    } elseif ($sccacheOff) {
        [PSCustomObject]@{ State = 'disabled'; Ok = $true; Detail = $(if ($NoSccache) { 'disabled via -NoSccache' } else { 'disabled via PANGLOSS_SCCACHE=off' }) }
    } else {
        [PSCustomObject]@{ State = 'not-installed'; Ok = $true; Detail = 'sccache not found on PATH -- this worktree compiles every dependency itself; install sccache once per machine (docs/development/agent-build-loop.md, Sharing build output across worktrees)' }
    }
    if ($usedSccache -and -not $sccacheBlocker) { $sccacheBlocker = Get-SccacheBlocker -TargetDir $targetDir -Health $sccacheHealth }
    # By effect, not message: the compile client cargo spawns must move the counter of the server on SCCACHE_SERVER_PORT.
    if ($usedSccache -and -not $sccacheBlocker -and -not $preflightDone) {
        Push-Location $rustRoot
        try { $sccacheRoundTrip = Test-SccacheCompileRoundTrip -Probe { Invoke-SccacheCargoProbe -RustRoot $rustRoot -Priority $Priority } } finally { Pop-Location }
        if (-not $sccacheRoundTrip.Ok) { $sccacheBlocker = [PSCustomObject]@{ Code = $script:ExitCodeCacheUnavailable; Message = "sccache cannot serve compiles: $($sccacheRoundTrip.Detail)" } }
        else { Write-Host "[pg] sccache: $(Get-SccacheExe): $($sccacheRoundTrip.Detail)" -ForegroundColor DarkGray }
    }
    if ($usedSccache -and -not $sccacheBlocker) {
        $sccacheErrorBaseline = Get-SccacheErrorCounts
        if ($sccacheHealth.Warning) { Write-Host "[pg] WARNING: sccache: $($sccacheHealth.Warning)" -ForegroundColor Yellow }
    }
}
if ($sccacheBlocker) {
    Write-Host "[pg] $($sccacheBlocker.Message)" -ForegroundColor Red
    exit $sccacheBlocker.Code
}

# Must come after the health check (starts the daemon) and before cargo runs (priority is inherited at spawn).
# Called unconditionally, even for 'Normal' -- see docs/research/build-resource-governance.md.
if ($usedSccache) { $null = Set-SccacheServerPriority -Priority $Priority }

# Disable incremental compilation whenever sccache is active so crates cache cleanly without accumulating stale session dirs.
if ($usedSccache) { $env:CARGO_INCREMENTAL = '0' }
# After the daemon is up: a daemon auto-started inside the namespace would pin its mount.
$stableNsNote = 'off: mode keeps the real worktree path'
if ($Mode -in $script:LocalModes -and -not $HygieneBootstrap -and -not $inCi -and $usedSccache) { $stableNsNote = Initialize-StableNamespace -RepoRoot $repoRoot }
if (-not $preflightDone -and -not $inCi -and $Mode -notin @('doctor', 'gc') -and (Test-Path -LiteralPath (Join-Path $repoRoot '.githooks') -PathType Container)) {
    try {
        $null = & git -C $repoRoot config --get core.hooksPath 2>$null
        if ($LASTEXITCODE -eq 1) {
            $null = & git -C $repoRoot config core.hooksPath .githooks
            if ($LASTEXITCODE -ne 0) {
                Write-Host '[pg] warning: could not set git config core.hooksPath .githooks.' -ForegroundColor Yellow
            }
        }
    } catch {
        Write-Host "[pg] warning: could not check/set git config core.hooksPath: $_" -ForegroundColor Yellow
    }
}

$freeGB = Get-FreeSpaceGB -Path $(if ($targetDir) { $targetDir } else { $rustRoot })
$diskCheck = Test-DiskReserve -FreeGB $freeGB

$corpusManifest = $null
$corpusState = $null
if ($Mode -eq 'corpus-test') {
    $corpusManifest = Get-CorpusManifest -RepoRoot $repoRoot
    $corpusState = Test-CorpusPresent -RepoRoot $repoRoot -Manifest $corpusManifest
}

# Not computed for build/release/gc/run: those modes never reach conformance_fixtures_gate, so even a fast-path Test-Path is an avoidable tax.
$conformanceCheck = $null
if (-not $preflightDone -and ($Mode -eq 'test' -or $Mode -eq 'corpus-test' -or $Mode -eq 'doctor' -or ($Mode -eq 'conformance-test' -and $Scope -ne 'local'))) {
    # -Scope local reads conformance-staging/** only, so it does not need the suite at all.
    $conformanceCheck = Sync-ConformanceSuite -RepoRoot $repoRoot
}

function Invoke-CommentHygieneReport {
    <#
      .DESCRIPTION
      Runs on every compile mode and in doctor. Returns $true only on a clean verdict; the caller
      decides whether a violation is fatal. Every compile mode treats it as fatal, because CI's release
      gate refuses the same tree and a problem found at release time costs a whole release run
      (v0.5.0 needed three). doctor only reports.

      Prints its own timing (a few seconds against several hundred files). If that cost ever becomes
      the reason someone reaches for bare cargo, move it to changed files only rather than drop it.
    #>
    param([Parameter(Mandatory)][string]$ToolRoot)
    $hygiene = Join-Path $ToolRoot 'comment-hygiene.ps1'
    if (-not (Test-Path $hygiene)) {
        Write-Host "[pg] comment hygiene CHECKER MISSING at $hygiene -- no hygiene verdict." -ForegroundColor Red
        return $false
    }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    # In-process: comment-hygiene.ps1 is a thin wrapper, and a child pwsh costs ~1 s of start-up per run.
    $hygieneExit = 2
    try {
        . (Join-Path $ToolRoot '_comment-hygiene-tool.ps1')
        $binary = Resolve-HygieneTool
        # Another worktree's eviction can remove the binary between resolve and exec: resolve again (rebuilds) and retry once.
        if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) { $binary = Resolve-HygieneTool }
        $hygieneOut = & $binary --repo-root (Join-Path $ToolRoot '../..') --list-limit 400 2>&1
        $hygieneExit = $LASTEXITCODE
    } catch {
        $hygieneOut = @("comment-hygiene: $_")
    }
    $sw.Stop()
    $secs = [math]::Round($sw.Elapsed.TotalSeconds, 1)
    if ($hygieneExit -eq 0) {
        Write-Host "[pg] comment hygiene: clean (${secs}s)." -ForegroundColor Green
        return $true
    }
    if ($hygieneExit -eq 1) {
        Write-Host "[pg] comment hygiene: violations present (${secs}s)." -ForegroundColor Red
    } else {
        Write-Host "[pg] comment hygiene CHECKER FAILED (exit $hygieneExit) -- no hygiene verdict (${secs}s)." -ForegroundColor Red
    }
    $hygieneOut | ForEach-Object { Write-Host "  $_" -ForegroundColor Red }
    $false
}

function Invoke-RustFmt {
    <#
      .DESCRIPTION
      Formatting is APPLIED, not merely checked, before any mode that is about to compile: it is the
      one cleanup that is provably semantics-preserving, and removes a whole class of diff churn.
      Safe specifically because agents in this repo are instructed not to build -- the compile modes
      are the coordinator's path, so this never rewrites a file out from under an agent mid-edit. If
      that ever changes, this must become a check instead.

      No rustfmt.toml on purpose: stock defaults already match this repo's conventions, and a config
      file is an invitation to relitigate settings nothing depends on. `wrap_comments` stays off, so
      this never rewrites comment TEXT -- that is the comment checker's job, and the two must not
      fight over the same lines.
    #>
    param([Parameter(Mandatory)][string]$RustRoot)
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { return }
    . (Join-Path $PSScriptRoot '_rustfmt-tool.ps1')
    $repo = (Resolve-Path (Join-Path $RustRoot '..')).Path
    $fmtVersion = @(& cargo fmt --version 2>&1)
    $fmtExit = $LASTEXITCODE
    $cargoVersion = @(& cargo --version 2>&1)
    if ($fmtExit -ne 0 -or $LASTEXITCODE -ne 0) {
        Write-Host '[pg] rustfmt: could not identify cargo/rustfmt -- continuing to the build for a real diagnostic.' -ForegroundColor Yellow
        return
    }
    $head = @(& git -C $repo rev-parse HEAD 2>$null | Select-Object -First 1)
    if ($LASTEXITCODE -ne 0 -or -not $head) { $head = "unresolved-$([guid]::NewGuid().ToString('N'))" }
    $result = Invoke-RustFmtCached -RepoRoot $repo -RustRoot $RustRoot `
        -ToolIdentity "$($fmtVersion -join ' ')|$($cargoVersion -join ' ')" -Head "$head"
    switch ($result.Status) {
        'Cached' { Write-Host '[pg] rustfmt: cached clean.' -ForegroundColor Green }
        'Clean' {
            $scope = if (@($result.Packages).Count) { "$(@($result.Packages).Count) changed package(s)" } else { 'workspace' }
            Write-Host "[pg] rustfmt: already formatted ($scope)." -ForegroundColor Green
        }
        'Applied' {
            $scope = if (@($result.Packages).Count) { "$(@($result.Packages).Count) changed package(s)" } else { 'workspace' }
            Write-Host "[pg] rustfmt: applied ($($result.Hunks) hunk(s), $scope -- changes are in your working tree now)." -ForegroundColor Yellow
        }
        'ChangedDuringCheck' {
            Write-Host '[pg] rustfmt: inputs changed during formatting/check; result was not cached.' -ForegroundColor Yellow
            $result.Output | ForEach-Object { Write-Host "  $_" -ForegroundColor Yellow }
        }
        default {
            # A parse error is the usual cause and will fail the build a moment later with a better message.
            Write-Host '[pg] rustfmt: could not run (syntax error?) -- continuing to the build for a real diagnostic.' -ForegroundColor Yellow
            $result.Output | ForEach-Object { Write-Host "  $_" -ForegroundColor Yellow }
        }
    }
}

$profileLabel = switch ($Mode) {
    'lock-refresh' { '<none -- offline lockfile refresh>' }
    'release' { 'release (fat LTO)' }
    'wasm-check' { 'release (wasm32-unknown-unknown)' }
    'check' { 'dev (check; no codegen, no linking)' }
    'test' { 'dev' }
    'corpus-test' { 'dev' }
    'conformance-test' { 'dev' }
    'doc' { 'dev (rustdoc; no codegen)' }
    'doctor' { '<none -- doctor runs no cargo command>' }
    'gc' { '<none -- gc runs no cargo command>' }
    'run' {
        if ($Exe) { '<none -- running an already-built exe directly>' }
        elseif ($DebugProfile) { 'dev' }
        else { 'release (fat LTO)' }
    }
    'build' { if ($DebugProfile) { 'dev' } else { 'release (fat LTO)' } }
    default { if ($DebugProfile) { 'dev' } else { 'release (fat LTO)' } }
}
if (-not $preflightDone) {
    Write-Preflight -Mode $Mode -Profile $profileLabel -RepoRoot $repoRoot -TargetDir $targetDir `
        -SccacheHealth $sccacheHealth -FreeGB $freeGB -DiskCheck $diskCheck `
        -MemoryCheck $memCheck -RunSlots $runSlots `
        -CorpusState $corpusState -ConformanceCheck $conformanceCheck `
        -MaxConcurrent $MaxConcurrent -Jobs $Jobs -JobsExplicit:$jobsExplicit `
        -JobsBudget $jobsBudget -MemoryPerJobGB $perJobMemGB `
        -TestThreads $(if ($Mode -in @('test', 'corpus-test', 'conformance-test')) { $TestThreads } else { 0 }) `
        -TestThreadsBudget $testThreadsBudget -Priority $Priority

    if ($Mode -in $script:LocalModes) {
        Write-Host "stable-path namespace: $stableNsNote"
    }
}

if (-not $diskCheck.Ok) {
    Write-Host "[pg] $($diskCheck.Detail)" -ForegroundColor Red
    Write-Host "[pg] $(Get-DiskRecoveryHint)" -ForegroundColor Yellow
    exit $script:ExitCodeLowDisk
}

# The spawn gate. gc and doctor are exempt: neither spawns a build, gc IS the recovery, and doctor folds this check into its own exit code below.
if (-not $memCheck.Ok -and $Mode -notin @('gc', 'doctor')) {
    Write-Host "[pg] $($memCheck.Detail)" -ForegroundColor Red
    $top = @(Get-TopMemoryConsumers -Top 5)
    if ($top.Count -gt 0) {
        Write-Host '[pg] largest working sets right now:' -ForegroundColor Yellow
        foreach ($p in $top) { Write-Host "  $($p.WorkingSetGB)GB  $($p.ProcessName) (pid $($p.Id))" -ForegroundColor Yellow }
    }
    $leftover = if ($IsLinux) { "end a run that left processes behind with systemctl --user stop <unit> (systemctl --user list-units 'stile-*' names it), or one with no unit by its pid: stile reap <pid>, or kill for a process you started" } else { 'reap orphans with pg.ps1 -Mode gc -Apply (it kills only dead-parent processes and never a live build)' }
    Write-Host "[pg] recovery: wait for whatever is holding memory to finish, or $leftover. Do NOT kill a large rustc/cargo blindly -- it may belong to another worktree that is building normally." -ForegroundColor Yellow
    Write-Host "[pg] override for one run with PANGLOSS_MIN_FREE_MEM_GB=<gb> if you know the reading is stale, but understand that this gate exists because the machine was taken to zero memory twice." -ForegroundColor DarkGray
    exit $script:ExitCodeLowMemory
}

$needsDotnet = ($Mode -eq 'conformance-test') -or (($Mode -in @('test', 'corpus-test')) -and (-not $Package -or $Package -contains 'pg-conformance-fixtures'))
if ($needsDotnet) {
    $dotnetInit = Initialize-DotnetRoot
    if (-not $dotnetInit.Ok) {
        Write-Host "[pg] $($dotnetInit.Message)" -ForegroundColor Red
        exit 2
    }
} elseif ([string]::IsNullOrWhiteSpace($env:DOTNET_ROOT)) {
    $null = Initialize-DotnetRoot
}

if ($preflightDone) {
    Write-Host '[pg] preflight: skipped (already done before stile run)'
} else {
    if ($Mode -in @('check', 'build', 'test', 'corpus-test', 'conformance-test', 'release', 'doc')) {
        Invoke-RustFmt -RustRoot $rustRoot
    }

    # Fatal in every compile mode: CI refuses the same tree. doctor reports it below; a stale native checker may bootstrap a nested build.
    if ($HygieneBootstrap) {
        Write-Host '[pg] hygiene preflight omitted only while compiling the checker itself.'
    } elseif ($Mode -in @('check', 'build', 'test', 'corpus-test', 'conformance-test', 'release', 'doc')) {
        if (-not (Invoke-CommentHygieneReport -ToolRoot $PSScriptRoot)) {
            Write-Host '[pg] refused BEFORE starting cargo: fix the comment-hygiene violations above (rules: .claude/skills/code-comments/SKILL.md; offenders: rust/tools/comment-hygiene.ps1 -List).' -ForegroundColor Red
            exit $script:ExitCodeCommentHygiene
        }
    }

    # CI's script tests lint the optimization ledger, so check refuses a bad row before the push.
    if ($Mode -eq 'check') {
        & (Join-Path $PSScriptRoot 'ledger-check.ps1') -Mode Lint
        if ($LASTEXITCODE -ne 0) {
            Write-Host '[pg] refused BEFORE starting cargo: fix the ledger rows above (rerun alone with pwsh -NoProfile -File rust/tools/ledger-check.ps1).' -ForegroundColor Red
            exit $script:ExitCodeLedger
        }
    }

    # Fatal in every compile mode: CI's lint job runs the same line-count ratchet (#975). In-process and cheap, so no verdict cache.
    if (-not $HygieneBootstrap -and $Mode -in @('check', 'build', 'test', 'corpus-test', 'conformance-test', 'release', 'doc')) {
        & (Join-Path $PSScriptRoot 'oversized-gate.ps1') -RepoRoot $repoRoot
        if ($LASTEXITCODE -ne 0) {
            Write-Host '[pg] refused BEFORE starting cargo: fix the oversized-file violations above (rust/tools/oversized-gate.ps1, allowlist rust/tools/oversized-files.txt).' -ForegroundColor Red
            exit $script:ExitCodeOversizedFile
        }
    }
}

if ($HygieneBootstrap) {
    . (Join-Path $PSScriptRoot '_comment-hygiene-tool.ps1')
    $hygieneFingerprint = Get-HygieneInputFingerprint -RepoRoot $repoRoot
}

if ($Mode -eq 'corpus-test' -and -not $corpusState.Ok) {
    Write-Host '[pg] corpus-test refused BEFORE starting cargo -- required corpus file(s) missing:' -ForegroundColor Red
    foreach ($m in $corpusState.Missing) { Write-Host "  $m" -ForegroundColor Red }
    Write-Host "[pg] recovery: $(Get-CorpusPopulateHint -CorpusRoot $corpusState.CorpusRoot)" -ForegroundColor Yellow
    exit $script:ExitCodeMissingCorpus
}

# Same fail-closed shape as the corpus-missing gate above: conformance_fixtures_gate is part of the ordinary suite.
if (($Mode -in @('test', 'corpus-test', 'conformance-test')) -and $conformanceCheck -and -not $conformanceCheck.Ok) {
    Write-Host "[pg] conformance suite unavailable BEFORE starting cargo: $($conformanceCheck.Detail)" -ForegroundColor Red
    if ($conformanceCheck.RecoveryCommand) {
        Write-Host "[pg] recovery: $($conformanceCheck.RecoveryCommand)  (or: pwsh -File rust\tools\conformance.ps1)" -ForegroundColor Yellow
    }
    exit $script:ExitCodeConformanceSuiteMissing
}

if ($Mode -eq 'doctor') {
    # Conformance IS folded into $unsafe: it describes the environment RIGHT NOW, same as disk/memory/sccache.
    # docs/research/build-resource-governance.md
    $unsafe = (-not $diskCheck.Ok) -or (-not $memCheck.Ok) -or ($usedSccache -and -not $sccacheHealth.Ok) -or ($conformanceCheck -and -not $conformanceCheck.Ok)

    # Exhaustion HISTORY is deliberately NOT folded into $unsafe: it describes something already recovered from.
    # docs/research/build-resource-governance.md
    $exhaustion = Get-ResourceExhaustionEvents -Since ((Get-Date).AddDays(-7))
    if (-not $exhaustion.Queryable) {
        Write-Host "[pg] resource-exhaustion history: $($exhaustion.Detail)" -ForegroundColor DarkGray
    } elseif ($exhaustion.Events.Count -eq 0) {
        Write-Host '[pg] resource-exhaustion history: none in the last 7 days.' -ForegroundColor Green
    } else {
        Write-Host "[pg] resource-exhaustion history: $($exhaustion.Events.Count) event(s) in the last 7 days -- THIS MACHINE HIT ITS COMMIT LIMIT RECENTLY." -ForegroundColor Red
        $latest = $exhaustion.Events | Sort-Object TimeCreated -Descending | Select-Object -First 1
        Write-Host "  most recent: $($latest.TimeCreated)" -ForegroundColor Red
        if ($latest.Consumers.Count -gt 0) {
            foreach ($c in $latest.Consumers) { Write-Host "    $($c.ProcessName) (pid $($c.Pid)): $($c.GB)GB" -ForegroundColor Red }
        } else {
            Write-Host "    (could not parse consumer names from the event message -- raw text: $($latest.RawMessage))" -ForegroundColor Red
        }
        Write-Host "  if this keeps happening: use 'pg.ps1 -Mode run' for binaries so they participate in the run-slot pool." -ForegroundColor Yellow
    }

    $null = Invoke-CommentHygieneReport -ToolRoot $PSScriptRoot

    if ($unsafe) {
        Write-Host '[pg] doctor: environment is UNSAFE for a managed build (see failures above).' -ForegroundColor Red
        exit 1
    }
    Write-Host '[pg] doctor: environment looks safe for a managed build.' -ForegroundColor Green
    exit 0
}

if ($Mode -eq 'gc') {
    # Windows only: Linux was refused above.
    $gcApply = $Apply -and -not $WhatIf
    $procSnapshot = Get-ProcessSnapshot
    Remove-OrphanedCargoProcesses -WhatIfOnly:(-not $gcApply) -Snapshot $procSnapshot
    Remove-OrphanedScanProcesses -WhatIfOnly:(-not $gcApply) -Snapshot $procSnapshot
    Remove-StaleBuildSlotHolders -WhatIfOnly:(-not $gcApply)
    exit 0
}

# `run` and `wasm-check` build their own launch command below rather than falling through this cargo-invocation-shaping block.
if ($Mode -notin @('run', 'wasm-check')) {

# build / test / corpus-test / release all run cargo from here.
$useNextest = ($Mode -in @('test', 'corpus-test', 'conformance-test')) -and (-not $NoNextest) -and (Get-Command cargo-nextest -ErrorAction SilentlyContinue)
if (($Mode -in @('test', 'corpus-test', 'conformance-test')) -and -not $useNextest) {
    if ($NoNextest) { Write-Host '[pg] -NoNextest: running plain `cargo test`.' -ForegroundColor DarkGray }
    else { Write-Host '[pg] cargo-nextest is not installed; falling back to plain `cargo test` (slower, no per-test timeout). Install: see "Testing" in rust/README.md.' -ForegroundColor Yellow }
}

$cargoArgs = @()
# A test file absorbed into a consolidated harness is still addressable by its own stem, in every mode.
$harnessModule = $null
if ($TestTarget -and $Package) {
    $absorbed = Resolve-HarnessTestTarget -TestsDir (Join-Path $rustRoot "crates\$($Package[0])\tests") -TestTarget $TestTarget
    if ($absorbed) {
        Write-Host "[pg] -TestTarget $TestTarget lives in harness '$($absorbed.Target)'; running only its '$($absorbed.Module)::' tests." -ForegroundColor DarkGray
        $TestTarget = $absorbed.Target
        $harnessModule = $absorbed.Module
    }
}
$lintPackages = @($Package)
if ($Affected) {
    try {
        $wsPackages = @(Get-WorkspacePackages -RustRoot $rustRoot -RepoRoot $repoRoot)
        $affScope = Get-AffectedScope -ChangedPaths @(Get-ChangedPaths -RepoRoot $repoRoot -Base $AffectedBase) -Packages $wsPackages
    } catch {
        Write-Host "[pg] -Affected: $_ -- running the full suite." -ForegroundColor Yellow
        $affScope = $null
    }
    if ($affScope -and $affScope.Global) {
        Write-Host "[pg] -Affected: $($affScope.Reason); running the full suite." -ForegroundColor Yellow
    } elseif ($affScope -and $affScope.Changed.Count -eq 0) {
        Write-Host "[pg] -Affected: no Rust crate changed since $AffectedBase; nothing to run." -ForegroundColor Green
        Set-PgRunVoid
        Set-PgPassComplete -Path $passCompleteFile
        exit 0
    } elseif ($affScope) {
        Write-Host "[pg] -Affected: changed $($affScope.Changed -join ', '); linting and testing $($affScope.Test -join ', ')." -ForegroundColor Cyan
        Write-Host '[pg] Crates that only depend on a change are not compiled by an -Affected run; the PR lint job checks them once the PR is ready, and pwsh -NoProfile -File rust/tools/pg.ps1 -Mode check checks them locally now.' -ForegroundColor Yellow
        $callerArgs = @($ExtraArgs).Count
        $lintPackages = @($affScope.Test)
        $ExtraArgs = @($ExtraArgs) + @($affScope.Test | ForEach-Object { '-p'; $_ })
        # A changed crate may have no tests of its own, which nextest otherwise reports as a failure; a caller's own filter matching nothing must still fail.
        if ($useNextest -and $callerArgs -eq 0) { $ExtraArgs += '--no-tests=warn' }
    }
}
if ($Mode -in @('test', 'corpus-test', 'conformance-test')) {
    $testInvocation = Get-CargoTestInvocation -Mode $Mode -UseNextest:$useNextest `
        -TestThreads $TestThreads -Package $Package -TestTarget $TestTarget -Filter $Filter `
        -FailFast:$FailFast -HarnessModule $harnessModule -ExtraArgs $ExtraArgs
    $cargoArgs = @($testInvocation.CargoArgs)
    $runnerLabel = $testInvocation.RunnerLabel
} else {
    switch ($Mode) {
        'lock-refresh' {
            # Refresh only workspace package versions offline before the locked check.
            $cargoArgs = @('update', '--workspace', '--offline')
        }
        'check' {
            # Clippy is cargo check plus lints: all targets and examples, no codegen, `-D warnings` as in CI.
            $cargoArgs = @(Get-ClippyInvocation -Package $Package -TestTarget $TestTarget -ExtraArgs $ExtraArgs)
            $guardArgs = @((Get-CargoTestInvocation -Mode test -UseNextest:([bool](Get-Command cargo-nextest -ErrorAction SilentlyContinue)) -TestThreads $TestThreads -Package 'pg-repo-guards').CargoArgs)
        }
        'build' {
            $cargoArgs += 'build'
            if (-not $DebugProfile) { $cargoArgs += '--release' }
        }
        'release' {
            $cargoArgs += @('build', '--release')
        }
        'doc' {
            # The only thing here running rustdoc; see this repo's own CLAUDE.md for why each flag below is required.
            $cargoArgs += @('doc', '--no-deps', '--document-private-items', '--keep-going')
            # Without this the mode printed rustdoc warnings and exited 0, so the release gate refused what every local run had called clean.
            if (-not $env:RUSTDOCFLAGS) { $env:RUSTDOCFLAGS = '-D warnings' }
        }
    }
    if ($Mode -ne 'check') {
        foreach ($name in $Package) { $cargoArgs += @('-p', $name) }
        if ($TestTarget -eq 'lib') { $cargoArgs += '--lib' } elseif ($TestTarget) { $cargoArgs += @('--test', $TestTarget) }
        if ($ExtraArgs) { $cargoArgs += $ExtraArgs }
    }
}

# Every other compile mode runs the same clippy first, so a tree CI's clippy job would refuse stops here.
$lintArgs = $null
if ($Mode -in @('build', 'test', 'corpus-test', 'conformance-test', 'release') -and -not $HygieneBootstrap) {
    $lintArgs = @(Get-ClippyInvocation -Package $lintPackages -ExtraArgs @((Split-CargoFeatureArgs -ExtraArgs $ExtraArgs).CargoArgs))
}

} # end: if ($Mode -notin @('run', 'wasm-check'))

if ($Mode -eq 'corpus-test') { $env:PANGLOSS_CORPUS_REQUIRED = '1' }

# 'test'/'corpus-test' claim 'all' HERE, not as a library default, so the claim is visible and printed.
if ($Mode -in @('test', 'corpus-test', 'conformance-test')) {
    $claimedScope = if ($Mode -eq 'conformance-test') { $Scope } else { 'all' }
    $env:PANGLOSS_CONFORMANCE_SCOPE = $claimedScope
    Write-Host "[pg] conformance scope: $claimedScope" -ForegroundColor DarkCyan
}

$runPlan = $null
if ($Mode -eq 'run') {
    # Resolves -Exe to an absolute path against the CALLER's cwd now, before WorkingDirectory switches to $rustRoot below.
    $exeResolved = if ($Exe) { (Resolve-Path -LiteralPath $Exe).ProviderPath } else { '' }
    $runPlan = Resolve-RunTarget -Example $Example -Bin $Bin -Exe $exeResolved -Package $Package -DebugProfile:$DebugProfile -ExtraArgs $ExtraArgs
    if (-not $runPlan.Ok) {
        # Unreachable in practice, but Resolve-RunTarget is general-purpose and must not assume its caller already validated.
        Write-Host "[pg] $($runPlan.Detail)" -ForegroundColor Red
        exit 2
    }
}

if ($Mode -notin @('run', 'wasm-check') -and -not $runnerLabel) {
    $runnerLabel = if ($useNextest) { 'nextest' } elseif ($Mode -eq 'lock-refresh') { 'cargo update --workspace --offline' } elseif ($Mode -eq 'check') { 'cargo clippy' } elseif ($Mode -eq 'build' -or $Mode -eq 'release') { 'cargo build' } elseif ($Mode -eq 'doc') { 'rustdoc' } else { 'cargo test' }
} elseif ($Mode -eq 'wasm-check') {
    $runnerLabel = 'wasm-size-budget.sh'
}

# Match CI's conformance step (rust-gates.yml) by running run-conformance.sh on full `-Scope all` runs when prerequisites exist.
$driverCheckRequested = ($Mode -eq 'conformance-test') -and ($Scope -eq 'all') -and (-not $CompileOnly) -and (-not $Filter) -and (-not $TestTarget)
$driverCheckReady = $false
$driverCheckMissing = @()
$driverBashExe = ''
$driverPanglossBin = ''
if ($driverCheckRequested) {
    $driverCsproj = Join-Path $repoRoot 'machine/src/SIL.Machine.Morphology.HermitCrab.Conformance/SIL.Machine.Morphology.HermitCrab.Conformance.csproj'
    if (-not (Test-Path -LiteralPath $driverCsproj -PathType Leaf)) { $driverCheckMissing += 'machine submodule (git submodule update --init machine)' }
    $bashCmd = Get-Command bash -ErrorAction SilentlyContinue
    if (-not $bashCmd) { $driverCheckMissing += 'bash on PATH' } else { $driverBashExe = $bashCmd.Source }
    if (-not (Get-Command python3 -ErrorAction SilentlyContinue)) { $driverCheckMissing += 'python3 on PATH' }
    $driverCheckReady = ($driverCheckMissing.Count -eq 0)
    $machineProblem = if ($driverCheckReady) { Get-PgMachineProblem -RepoRoot $repoRoot }
    if ($machineProblem) { Write-Host "[pg] WARNING: the C# driver check does not speak for the pinned reference engine: $machineProblem" -ForegroundColor Yellow }
    $confTargetDir = if ($targetDir) { $targetDir } else { Get-CargoTargetDir -RustRoot $rustRoot }
    $driverPanglossBin = Join-Path $confTargetDir (Join-Path 'debug' $(if ($IsWindows) { 'pangloss.exe' } else { 'pangloss' }))
}

# The pass-reuse key: after rustfmt, which may have changed files, and before the fresh probe, which the target marker affects.
$passKey = $null
if (-not $preflightDone -and $Mode -in @('check', 'test') -and (Get-PgStileReuse)) {
    $made = Get-PgPassKey -Mode $Mode -RepoRoot $repoRoot -Bound $PSBoundParameters -Environment $entryEnvironment
    if ($made.Key) {
        try {
            $names = @(Get-WorkspacePackages -RustRoot $rustRoot -RepoRoot $repoRoot | ForEach-Object Name)
            $own = if ($targetDir) { $targetDir } else { Get-CargoTargetDir -RustRoot $rustRoot }
            if (Confirm-PgTargetTrust -TargetDir $own -RepoRoot $repoRoot -CrateNames $names) { $passKey = $made }
            else { $made.Reason = "$own was not built by this worktree (no .pg-built-here marker)" }
        } catch { $made.Reason = "cannot check the target folder: $($_.Exception.Message)" }
    }
    if ($passKey) { $script:PgPassKey = $passKey.Key; Write-Host "[pg] pass key: $($passKey.Key)" }
    else { Write-Host "[pg] no pass key, so this run is not reusable: $($made.Reason)" -ForegroundColor DarkGray }
}

# Fresh tree: the clippy and compile-only steps would compile nothing, so skip admission, the build slot and both steps.
$freshTree = $false
if (-not $preflightDone -and $IsLinux -and -not $inCi -and $Mode -in @('check', 'test') -and -not $HygieneBootstrap -and (Get-Command stile -ErrorAction SilentlyContinue)) {
    $probeCommands = if ($Mode -eq 'check') { @(,$cargoArgs; ,@(Get-CompileOnlyArgs -CargoArgs $guardArgs)) } elseif ($lintArgs) { @(,$lintArgs; ,@(Get-CompileOnlyArgs -CargoArgs $cargoArgs)) } else { @(,@(Get-CompileOnlyArgs -CargoArgs $cargoArgs)) }
    $freshTree = Test-FreshBuildTree -Commands $probeCommands -WorkingDirectory $rustRoot
    # A recorded pass goes through stile, which returns it without admission.
    if ($freshTree -and $passKey -and (Test-PgRecordedPass -Key $passKey.Key)) { $freshTree = $false }
    if ($freshTree) { $lintArgs = $null }
}
# `run` still takes a slot, but its own pool; -Heavy opts a build-sized probe back into the build pool.
# docs/research/build-resource-governance.md
$slotPool = if ($Mode -eq 'run' -and -not $Heavy) { 'run' } else { 'build' }
$slotLimit = if ($slotPool -eq 'run') { $runSlots } else { $MaxConcurrent }
$script:CurrentPgMode = $Mode
# -NoSccache forces one build at a time, so it gets no extra urgent slot.
$script:CurrentPgClass = if ($NoSccache -and $Class -eq 'urgent') { 'normal' } else { $Class }
# Heavy modes re-run themselves under `stile run` before taking a slot, after every refusal above so a refused run never waits.
if (-not $freshTree -and ($Mode -in @('check', 'build', 'test', 'corpus-test', 'conformance-test', 'release', 'doc', 'wasm-check') -or ($Mode -eq 'run' -and $Heavy))) {
    $wrapped = Invoke-PgUnderStileRun -Bound $PSBoundParameters -Mode $Mode -Class $Class -PreflightDone `
        -Key "$($passKey.Key)" -State "$($passKey.State)"
    if ($null -ne $wrapped) {
        if ($script:PgStileReused) { Save-PgRunReceipt -ExitCode $wrapped }
        exit $wrapped
    }
}
# stile recorded nothing for a run that did not go under it.
if (-not $preflightDone) { $script:PgPassKey = '' }
if ($freshTree) { $slotPool = 'run'; $slotLimit = $runSlots }
$slotClock = [Diagnostics.Stopwatch]::StartNew()
$sem = if ($freshTree -and $Mode -eq 'check') { $null } else { Enter-ResourceSlot -Pool $slotPool -MaxConcurrent $slotLimit -TimeoutSeconds $BuildSlotTimeoutSeconds }
$script:PgSlotSeconds = [Math]::Round($slotClock.Elapsed.TotalSeconds, 1)
if (-not $sem -and -not ($freshTree -and $Mode -eq 'check')) {
    Write-Host "[pg] timed out after ${BuildSlotTimeoutSeconds}s waiting for a $slotPool slot (-Class $($script:CurrentPgClass) may use $(@(Get-ResourceSlotIndices -Width $slotLimit -Class $script:CurrentPgClass).Count) of them) -- other runs are holding them." -ForegroundColor Red
    Save-PgRunReceipt -ExitCode $script:ExitCodeBuildSlotTimeout
    exit $script:ExitCodeBuildSlotTimeout
}

# Re-check available physical memory after the slot wait (up to 30 min); this remains a courtesy gate.
$memCheckNow = Test-MemoryReserve -AvailableGB (Get-AvailableMemoryGB)
if (-not $memCheckNow.Ok) {
    Exit-ResourceSlot -Slot $sem
    Write-Host "[pg] memory dropped below the reserve while waiting for a $slotPool slot: $($memCheckNow.Detail)" -ForegroundColor Red
    Write-Host '[pg] nothing was started. Re-run when the build that was ahead of this one has finished.' -ForegroundColor Yellow
    Save-PgRunReceipt -ExitCode $script:ExitCodeLowMemory
    exit $script:ExitCodeLowMemory
}

$script:PgTryClock = [Diagnostics.Stopwatch]::StartNew()
$script:PgBuildSince = [DateTime]::UtcNow
$code = 1
$hygienePreviousStamp = $env:PANGLOSS_HYGIENE_BUILD_FINGERPRINT
$runTempRoot = $null
$previousTmpDir = $null
$capGuard = $null
$writtenBefore = $null
$writeLog = $null
$oomBefore = $null
try {
    $lintCode = 0
    if ($lintArgs) {
        Write-Host "[pg] lint gate: cargo $($lintArgs -join ' ')" -ForegroundColor Cyan
        $lintInvoke = @{ Exe = 'cargo'; CmdArgs = $lintArgs; WorkingDirectory = $rustRoot; Priority = $Priority }
        $lintCode = Invoke-ManagedProcess @lintInvoke
    }
    # No compile-only step follows on a fresh tree, so the lint gate is all the build there is; the runner below is the test half.
    if ($Mode -in @('test', 'conformance-test') -and $freshTree -and -not $CompileOnly) { $script:PgBuildMark = $script:PgTryClock.Elapsed.TotalSeconds }
    if ($lintCode -ne 0) {
        Write-Host "[pg] lint gate FAILED (cargo exit $lintCode): fix the clippy errors above before $Mode runs. It is the same command CI's clippy job runs." -ForegroundColor Red
        $code = $script:ExitCodeLint
    } elseif ($freshTree -and $Mode -eq 'check') {
        $code = 0
    } elseif ($Mode -eq 'wasm-check') {
        $bashExe = (Get-Command bash -ErrorAction Stop).Source
        Write-Host "[pg] wasm-check: $bashExe tools/wasm-size-budget.sh check" -ForegroundColor Cyan
        $code = Invoke-ManagedProcess -Exe $bashExe -CmdArgs @('tools/wasm-size-budget.sh', 'check') -WorkingDirectory $rustRoot -Priority $Priority
    } elseif ($Mode -eq 'run') {
        Write-Host "[pg] run ($($runPlan.Label)): $($runPlan.LaunchExe) $($runPlan.LaunchArgs -join ' ')  (target-dir: $(if ($targetDir) { $targetDir } else { '<default>' }))" -ForegroundColor Cyan
        $invokeArgs = @{
            Exe = $runPlan.LaunchExe; CmdArgs = $runPlan.LaunchArgs; WorkingDirectory = $rustRoot
            Priority = $Priority
        }
        if ($RunCaptureStdout) {
            $invokeArgs['CaptureStdoutPath'] = $RunCaptureStdout
            Write-Host "[pg] run: stdout -> $RunCaptureStdout (console stays quiet until it exits; tail the file to watch it)" -ForegroundColor Cyan
        }
        $code = Invoke-ManagedProcess @invokeArgs
        if ($RunCaptureStdout -and (Test-Path $RunCaptureStdout)) {
            Write-Host "[pg] run: captured $((Get-Item $RunCaptureStdout).Length) byte(s) to $RunCaptureStdout" -ForegroundColor Cyan
        }
    } elseif ($HygieneBootstrap) {
        $capturePath = Join-Path $repoRoot ".tmp/hygiene-build-$([guid]::NewGuid().ToString('N')).jsonl"
        New-Item -ItemType Directory -Force (Split-Path $capturePath) | Out-Null
        $env:PANGLOSS_HYGIENE_BUILD_FINGERPRINT = $hygieneFingerprint
        try {
            $invokeArgs = @{
                Exe = 'cargo'; CmdArgs = @($cargoArgs) + @('--locked', '--message-format=json-render-diagnostics')
                WorkingDirectory = $rustRoot; CaptureStdoutPath = $capturePath
                Priority = $Priority
            }
            $code = Invoke-ManagedProcess @invokeArgs
            $artifactLines = @(Get-Content -LiteralPath $capturePath)
            foreach ($line in $artifactLines) {
                if (-not $line.StartsWith('{')) { continue }
                $message = $line | ConvertFrom-Json
                if ($message.reason -eq 'compiler-message' -and $message.message.rendered) { Write-Host $message.message.rendered }
            }
            if ($code -eq 0) {
                $artifact = Get-HygieneArtifactPath -Lines $artifactLines
                Publish-HygieneTool -RepoRoot $repoRoot -SourcePath $artifact -Fingerprint $hygieneFingerprint
            }
        } catch {
            Write-Host "[pg] hygiene checker not published: $_" -ForegroundColor Red
            $code = 2
        } finally {
            if (Test-Path -LiteralPath $capturePath) { Remove-Item -LiteralPath $capturePath -Force -ErrorAction SilentlyContinue }
        }
    } elseif ($Mode -eq 'corpus-test') {
        Write-Host "[pg] cargo $($cargoArgs -join ' ')  (target-dir: $(if ($targetDir) { $targetDir } else { '<default>' }), runner: $runnerLabel)" -ForegroundColor Cyan
        $capturePath = Join-Path ([System.IO.Path]::GetTempPath()) "pg-corpus-test-$PID.log"
        $invokeArgs = @{
            Exe = 'cargo'; CmdArgs = $cargoArgs; WorkingDirectory = $rustRoot; CaptureStdoutPath = $capturePath
            Priority = $Priority
        }
        $code = Invoke-ManagedProcess @invokeArgs
        $lines = if (Test-Path $capturePath) { Get-Content $capturePath } else { @() }
        $lines | ForEach-Object { Write-Host $(if ($global:PgStableNs) { Convert-FromStablePath -Text $_ -RepoRoot $global:PgStableNs.RepoRoot -StableRoot $global:PgStableNs.StableRoot } else { $_ }) }
        $caseLines = @($lines | Where-Object { $_ -match '^PANGLOSS_CORPUS_CASES\s+(\S+)\s+(\d+)$' })
        $totalCases = 0
        foreach ($line in $caseLines) {
            $null = $line -match '^PANGLOSS_CORPUS_CASES\s+(\S+)\s+(\d+)$'
            $totalCases += [int]$Matches[2]
        }
        Remove-Item -Force $capturePath -ErrorAction SilentlyContinue
        if ($code -eq 0 -and $totalCases -eq 0) {
            Write-Host '[pg] corpus-test exited 0 but recorded ZERO executed corpus cases -- a suite that compiles, runs, and exercises nothing is a failure, not a pass. Check that the run actually reached a test calling pg_conformance_fixtures::corpus::record_cases (a too-narrow -Filter/-Package can also cause this).' -ForegroundColor Red
            Save-PgRunReceipt -ExitCode $script:ExitCodeZeroCorpusCases
            exit $script:ExitCodeZeroCorpusCases
        }
        Write-Host "[pg] corpus-test executed $totalCases corpus case(s) across $($caseLines.Count) label(s)." -ForegroundColor Green
    } else {
        Write-Host "[pg] cargo $($cargoArgs -join ' ')  (target-dir: $(if ($targetDir) { $targetDir } else { '<default>' }), runner: $runnerLabel)" -ForegroundColor Cyan
        $invokeArgs = @{
            Exe = 'cargo'; CmdArgs = $cargoArgs; WorkingDirectory = $rustRoot
            Priority = $Priority
        }
        if ($Mode -in @('test', 'conformance-test') -and (-not $freshTree -or $CompileOnly)) {
            # Tests run in the run pool: a long test run is test-thread CPU and must not pin a build slot.
            $compileInvoke = $invokeArgs.Clone()
            $compileInvoke['CmdArgs'] = @(Get-CompileOnlyArgs -CargoArgs $cargoArgs)
            Write-Host "[pg] cargo $($compileInvoke.CmdArgs -join ' ')  (compile only; the build slot is released before the tests run)" -ForegroundColor Cyan
            $code = Invoke-ManagedProcess @compileInvoke
            if ($code -eq 0 -and $driverCheckReady) {
                Write-Host '[pg] conformance-test: building dev pangloss binary for rust/tools/run-conformance.sh' -ForegroundColor Cyan
                $code = Invoke-ManagedProcess -Exe 'cargo' -CmdArgs @('build', '-p', 'pg-cli', '--locked') -WorkingDirectory $rustRoot -Priority $Priority
            }
            $script:PgBuildMark = $script:PgTryClock.Elapsed.TotalSeconds
            if ($code -eq 0 -and $CompileOnly) {
                Write-Host '[pg] -CompileOnly: compiled; nothing was run.' -ForegroundColor Green
            } elseif ($code -eq 0) {
                Exit-ResourceSlot -Slot $sem
                $sem = Enter-ResourceSlot -Pool 'run' -MaxConcurrent $runSlots -TimeoutSeconds $BuildSlotTimeoutSeconds
                if (-not $sem) {
                    Write-Host "[pg] compiled, but timed out after ${BuildSlotTimeoutSeconds}s waiting for a run slot (-Class $($script:CurrentPgClass) may use $(@(Get-ResourceSlotIndices -Width $runSlots -Class $script:CurrentPgClass).Count) of them); the tests did not run. Rerun: nothing recompiles." -ForegroundColor Red
                    $code = $script:ExitCodeBuildSlotTimeout
                } else {
                    # Enter the per-run TMPDIR only for test execution, after verifying the sccache server is up (#1390).
                    $entered = Enter-PgRunTempRoot -UseSccache:$usedSccache
                    $previousTmpDir = $entered.PreviousTmpDir
                    $runTempRoot = $entered.Root
                    if ($entered.InRam) {
                        $capGuard = Start-PgTmpCapGuard -Root $runTempRoot
                        $writeLog = Start-PgTestWriteLog -Root $runTempRoot
                        $oomBefore = Get-PgOomKills
                    }
                    $writtenBefore = Get-PgWriteBytes
                    if ($entered.Blocker) {
                        Write-Host "[pg] $($entered.Blocker.Message)" -ForegroundColor Red
                        $code = $entered.Blocker.Code
                    } else {
                        Write-Host '[pg] build slot released; running the tests in the run pool.' -ForegroundColor DarkGray
                        $code = Invoke-ManagedProcess @invokeArgs
                        if ($code -eq 0 -and $driverCheckReady) {
                            $prevPanglossBin = $env:PANGLOSS_BIN
                            $env:PANGLOSS_BIN = $driverPanglossBin
                            try {
                                Write-Host '[pg] conformance-test: running C# driver + divergence check (rust/tools/run-conformance.sh)' -ForegroundColor Cyan
                                $code = Invoke-ManagedProcess -Exe $driverBashExe -CmdArgs @('rust/tools/run-conformance.sh') -WorkingDirectory $repoRoot -Priority $Priority
                            } finally {
                                if ($null -eq $prevPanglossBin) { Remove-Item Env:PANGLOSS_BIN -ErrorAction SilentlyContinue } else { $env:PANGLOSS_BIN = $prevPanglossBin }
                            }
                        } elseif ($code -eq 0 -and $driverCheckRequested) {
                            Write-Host "[pg] WARNING: C# conformance driver check (rust/tools/run-conformance.sh / conformance/status.yaml) NOT run; missing: $($driverCheckMissing -join ', ')." -ForegroundColor Yellow
                            $script:PgSkipped.Add('C# conformance driver check')
                        }
                    }
                }
            }
        } else {
            $enterBlocked = $false
            if ($Mode -in @('test', 'conformance-test')) {
                $entered = Enter-PgRunTempRoot -UseSccache:$usedSccache
                $previousTmpDir = $entered.PreviousTmpDir
                $runTempRoot = $entered.Root
                if ($entered.InRam) {
                    $capGuard = Start-PgTmpCapGuard -Root $runTempRoot
                    $writeLog = Start-PgTestWriteLog -Root $runTempRoot
                    $oomBefore = Get-PgOomKills
                }
                $writtenBefore = Get-PgWriteBytes
                if ($entered.Blocker) {
                    Write-Host "[pg] $($entered.Blocker.Message)" -ForegroundColor Red
                    $code = $entered.Blocker.Code
                    $enterBlocked = $true
                }
            }
            if (-not $enterBlocked) {
                $code = Invoke-ManagedProcess @invokeArgs
            }
        }
        # nextest does not run doctests; without this step they would silently stop being tested.
        if ($code -eq 0 -and $useNextest -and $Mode -eq 'test' -and -not $TestTarget -and -not $CompileOnly) {
            $skipDoc = $false
            $docArgs = $null
            if (-not $skipDoc -and $Package -and $Filter -and -not @($Package | Where-Object { -not (Test-DoctestsCannotMatch -Filter $Filter -CrateDir (Join-Path $rustRoot "crates/$_")) })) {
                $skipDoc = $true
                Write-Host "[pg] doctests skipped: '$Filter' appears in no file of $($Package -join ', '), so no doctest name can match (PANGLOSS_DOCTEST_SKIP=off runs them)." -ForegroundColor DarkGray
            }
            if (-not $skipDoc) {
                $docWs = @(Get-WorkspacePackages -RustRoot $rustRoot -RepoRoot $repoRoot)
                $docArgs = Get-DoctestInvocation -TestThreads $TestThreads `
                    -Package $Package -Filter $Filter -FailFast:$FailFast -ExtraArgs $ExtraArgs -WorkspacePackages $docWs
                if ($null -eq $docArgs) {
                    $skipDoc = $true
                    $scoped = (Get-ExplicitPackageNames -Package $Package -ExtraArgs $ExtraArgs) -join ', '
                    Write-Host "[pg] doctests skipped: $scoped has no library with doctests, so there are none to run." -ForegroundColor DarkGray
                }
            }
            if (-not $skipDoc) {
                Write-Host "[pg] cargo $($docArgs -join ' ')  (doctests; nextest does not run them)" -ForegroundColor Cyan
                $docInvoke = $invokeArgs.Clone()
                $docInvoke['CmdArgs'] = $docArgs
                $docBefore = Get-PgWriteBytes
                $code = Invoke-ManagedProcess @docInvoke
                if ($null -ne $docBefore) { Write-Host "[pg] doctest step wrote $(Format-PgBytes ((Get-PgWriteBytes) - $docBefore)) to disk, compiler output included; the doctest programs' own writes are in the test-process total" -ForegroundColor DarkGray }
            }
        }
    }
    if ($Mode -eq 'check' -and $code -eq 0) {
        # These guards read docs and skills, which no compile step sees, so every check runs them.
        $entered = Enter-PgRunTempRoot -UseSccache:$usedSccache
        $previousTmpDir = $entered.PreviousTmpDir
        $runTempRoot = $entered.Root
        if ($entered.Blocker) {
            Write-Host "[pg] $($entered.Blocker.Message)" -ForegroundColor Red
            $code = $entered.Blocker.Code
        } else {
            if ($entered.InRam) { $capGuard = Start-PgTmpCapGuard -Root $runTempRoot }
            Write-Host "[pg] repository guards: cargo $($guardArgs -join ' ')" -ForegroundColor Cyan
            $guardInvoke = @{ Exe = 'cargo'; CmdArgs = $guardArgs; WorkingDirectory = $rustRoot; Priority = $Priority }
            $guardClock = [Diagnostics.Stopwatch]::StartNew()
            $code = Invoke-ManagedProcess @guardInvoke
            Write-Host "[pg] repository guards: $([math]::Round($guardClock.Elapsed.TotalSeconds, 1))s, exit $code" -ForegroundColor $(if ($code -eq 0) { 'Green' } else { 'Red' })
            if ($code -eq 0 -and $IsLinux -and (Get-Command bash -ErrorAction SilentlyContinue)) {
                $svcPaths = @()
                try { $svcPaths = @(Get-ChangedPaths -RepoRoot $repoRoot) } catch {
                    $script:PgSkipped.Add('service-types check of committed changes (origin/main unavailable)')
                    Write-Host '[pg] warning: origin/main unavailable; checking uncommitted changes against HEAD only (committed branch changes in pg-service are not checked).' -ForegroundColor Yellow
                    $svcPaths = @(& git -C $repoRoot diff --name-only --no-renames HEAD 2>$null) + @(& git -C $repoRoot ls-files --others --exclude-standard 2>$null)
                }
                $svcChanged = @($svcPaths | Where-Object {
                    $_ -like 'rust/crates/pg-service/*' -or $_ -in @('docs/formats/pangloss-service.schema.json', 'docs/formats/cost-table.schema.json', 'packages/service-types/index.d.ts')
                })
                if ($svcChanged.Count -gt 0) {
                    $missing = @('node', 'npm', 'sha256sum' | Where-Object { -not (Get-Command $_ -ErrorAction SilentlyContinue) })
                    if ($missing.Count -gt 0) {
                        Write-Host "[pg] warning: skipping service-types check (missing: $($missing -join ', '))." -ForegroundColor Yellow
                        $script:PgSkipped.Add('service-types check')
                    } else {
                        $bashExe = (Get-Command bash).Source
                        Write-Host '[pg] service-types check: bash rust/tools/gen-service-types.sh --check' -ForegroundColor Cyan
                        $code = Invoke-ManagedProcess -Exe $bashExe -CmdArgs @('rust/tools/gen-service-types.sh', '--check') -WorkingDirectory $repoRoot -Priority $Priority
                        if ($code -eq 1) { Write-Host '[pg] service-types check failed (stale types or skipped-field violation above): run `bash rust/tools/gen-service-types.sh` and commit the result.' -ForegroundColor Red }
                        elseif ($code -ne 0) { Write-Host "[pg] service-types check errored (exit $code; see output above)." -ForegroundColor Red }
                    }
                }
            }
        }
    }
} finally {
    $capState = Stop-PgTmpCapGuard $capGuard
    if ($capState -and $capState.Exceeded) {
        Write-Host "[pg] $(Get-PgCapMessage -Peak $capState.Peak -Cap $capState.Cap)" -ForegroundColor Red
    }
    if ($null -ne $oomBefore -and (Get-PgOomKills) -gt $oomBefore) {
        Write-Host "[pg] the kernel killed $((Get-PgOomKills) - $oomBefore) process(es) of this run for memory. The test temp root is in RAM and counts against the run's memory limit (peak $(Format-PgBytes $capState.Peak)); raise stile run --memory-max or run when the pane holds less." -ForegroundColor Red
    }
    $writes = Stop-PgTestWriteLog $writeLog
    if ($null -ne $writtenBefore -and -not $CompileOnly) {
        $written = (Get-PgWriteBytes) - $writtenBefore
        $ramNote = if ($capState) { "; temp root peak $(Format-PgBytes $capState.Peak) in RAM, cap $(Format-PgBytes $capState.Cap)" } else { '' }
        Write-Host "[pg] test phase wrote $(Format-PgBytes $written) to disk from pg.ps1 and its child processes; not counted: the sccache server's compiles and cache writes, filesystem metadata, writes after this line$ramNote" -ForegroundColor DarkGray
        if ($writes) {
            $script:PgTestWriteBytes = $writes.Total
            if ($writes.Total -gt $script:PgDiskWriteLimitBytes) {
                Write-Host "[pg] WARNING: test processes wrote $(Format-PgBytes $writes.Total) to disk, over the $(Format-PgBytes $script:PgDiskWriteLimitBytes) limit. Largest: $(($writes.Top | ForEach-Object { "$($_.Test) $(Format-PgBytes $_.Bytes)" }) -join '; ')" -ForegroundColor Yellow
            } else {
                Write-Host "[pg] test processes wrote $(Format-PgBytes $writes.Total) to disk" -ForegroundColor DarkGray
            }
        }
    }
    if ($code -eq 0 -and -not $writes -and -not $CompileOnly -and $Mode -in @('test', 'corpus-test', 'conformance-test')) {
        Write-Host "[pg] the tests' disk writes were not measured, so the $(Format-PgBytes $script:PgDiskWriteLimitBytes) limit was not checked (no RAM temp root here, or a cargo target runner is already set)." -ForegroundColor Yellow
    }
    $code = Resolve-PgTestExitCode -Code $code -CapState $capState
    Remove-PgRunTempRoot -Root $runTempRoot -PreviousTmpDir $previousTmpDir
    if ($HygieneBootstrap) { $env:PANGLOSS_HYGIENE_BUILD_FINGERPRINT = $hygienePreviousStamp }
    Exit-ResourceSlot -Slot $sem
    # Post-run disk check: preflight runs BEFORE cargo and cannot see space consumed during the build itself.
    $freeAfter = if ($targetDir) { Get-FreeSpaceGB $targetDir } else { $null }
    if ($null -ne $freeAfter -and $freeAfter -lt 15) {
        Write-Host "[pg] WARNING: only ${freeAfter}GB free on the target drive after this run." -ForegroundColor Red
        Write-Host "[pg] $(Get-DiskRecoveryHint)" -ForegroundColor Yellow
    }
}

# Errors the daemon counted before this run only warn; errors that appear while this run compiled mean its misses were not stored.
if ($usedSccache -and $sccacheErrorBaseline -and $code -ne $script:ExitCodeCacheUnavailable) {
    $sccacheErrorsNow = Get-SccacheErrorCounts
    if ($sccacheErrorsNow -and ($sccacheErrorsNow.Write -gt $sccacheErrorBaseline.Write -or $sccacheErrorsNow.Read -gt $sccacheErrorBaseline.Read)) {
        Write-Host "[pg] sccache cache errors grew during this run (write $($sccacheErrorBaseline.Write) -> $($sccacheErrorsNow.Write), read $($sccacheErrorBaseline.Read) -> $($sccacheErrorsNow.Read)): its misses were not stored. Fix: check SCCACHE_DIR's disk space and permissions, then sccache --stop-server when no build runs (it also resets these counters)." -ForegroundColor Red
        $code = $script:ExitCodeCacheUnavailable
    }
}

# nextest exits 4 for "no tests to run" but doesn't say WHY; the most common cause is a test TARGET name passed to -Filter.
if ($code -eq 4 -and $Filter -and -not $TestTarget) {
    $targets = @()
    try {
        $pkgGlobs = if ($Package) { $Package } else { '*' }
        $testsDirs = @($pkgGlobs | ForEach-Object { Join-Path $rustRoot (Join-Path 'crates' (Join-Path $_ 'tests')) })
        $targets = @(Get-ChildItem -Path $testsDirs -Filter '*.rs' -File -ErrorAction SilentlyContinue |
            ForEach-Object { [IO.Path]::GetFileNameWithoutExtension($_.Name) })
    } catch { $targets = @() }

    foreach ($line in (Get-FilterZeroMatchHint -Filter $Filter -TestTargets $targets)) {
        Write-Host $line.Text -ForegroundColor $line.Color
    }
}

if ($Mode -eq 'release' -and $code -eq 0) {
    # A failed build has no deliverable to export, so this runs only after cargo itself reports success.
    $exportTargetDir = if ($targetDir) { $targetDir } else { Get-CargoTargetDir -RustRoot $rustRoot }
    $version = Get-WorkspaceVersion -RustRoot $rustRoot
    if (-not $version) {
        Write-Host '[pg] release: could not read the workspace version from rust/Cargo.toml -- the binary is NOT exported and stays only in the target dir, which goes with the worktree.' -ForegroundColor Red
        $code = $script:ExitCodeReleaseArtifactNotExported
    } else {
        $export = Export-ReleaseArtifact -TargetDir $exportTargetDir -RepoRoot $repoRoot -Version $version
        if (-not $export.Ok) {
            Write-Host "[pg] release: $($export.Detail) -- nothing exported. A release build that produces no binary is a failure, not a pass." -ForegroundColor Red
            $code = $script:ExitCodeReleaseArtifactNotExported
        } else {
            foreach ($e in $export.Exported) {
                Write-Host "[pg] release artifact: $($e.Path) ($($e.SizeMB) MB, sha256 $($e.Sha256))" -ForegroundColor Green
            }
        }
    }
}

# A pass that skipped part of its claim, or whose inputs moved while it ran, is never reused.
if ($code -eq 0) {
    if ($preflightDone -and $script:PgPassKey) {
        $base = if ($Affected) { $AffectedBase } else { '' }
        $script:PgVoidReason = Get-PgVoidReason -Skipped $script:PgSkipped -RepoRoot $repoRoot -Environment $entryEnvironment `
            -State $passState -AffectedBase $base -StartTimes $startTimes
    } elseif ($script:PgSkipped.Count) { $script:PgVoidReason = "skipped: $($script:PgSkipped -join '; ')" }
    if ($script:PgVoidReason) {
        Set-PgRunVoid
        Write-Host "[pg] this pass will not be reused: $($script:PgVoidReason)" -ForegroundColor Yellow
    }
}
Save-PgRunReceipt -ExitCode $code
if ($code -eq 0) { Set-PgPassComplete -Path $passCompleteFile }
exit $code

