<#
  .DESCRIPTION
  Managed entry point for the PanGloss Rust workspace. Run from any
  worktree -- it resolves its own paths (Get-RepoRoot/Get-RustRoot), same as build.ps1/test.ps1
  always have.

  This is the ONE place that decides target-dir redirection, sccache wiring, the worktree
  base-commit check, disk/build-slot gates, the fail-closed corpus contract (corpus-test), and the
  fail-closed `conformance` suite contract (test/corpus-test). rust/tools/build.ps1 and
  rust/tools/test.ps1 are thin front ends that translate their existing parameters into a call
  here, so there is exactly one place that policy is decided rather than two copies that can drift.

  Up-front gates, in every compile mode (check, quick, build, test, corpus-test, conformance-test,
  release, doc), so a tree CI would refuse fails here instead of at release time:
    rustfmt         applied to the tree (never just checked); commit the reflow with your change.
    comment hygiene fatal (exit 41) before cargo starts.
    clippy          `-D warnings` with CI's exact flags (Get-ClippyInvocation). `check` IS this
                    clippy run; every other cargo mode runs it first and stops with exit 40.
  v0.5.0 needed three release runs because clippy and rustfmt failures surfaced only in CI.

  Modes:
    lock-refresh cargo update --workspace --offline. The release script uses this managed mode after
                  stamping a workspace version and before its locked check; it accepts no Cargo
                  passthrough arguments, so the offline workspace update cannot be widened.
    check         cargo clippy --all-targets -- -D warnings, then (un-narrowed only) CI's second clippy over the foma/cascade/screen crates, read from rust-gates.yml. The fast inner loop: it type-checks TEST
                  and EXAMPLE code, which `build` never touches, lints it exactly as CI does, and stops
                  before codegen and linking. That matters because linking is where the time is --
                  a crate can have many integration test targets, and a green
                  `build` has twice hidden broken test code that only a full `test` round-trip
                  revealed. Uses the same profile as `test`.
    quick         check's question plus unit tests: `nextest run --lib --bins`. Deliberately does
                  NOT build the integration targets -- that is the expensive half and what `test`
                  is for. Same profile, so a warm loop stays inside a few minutes.
                  A green `quick` is not a green suite; it is a fast way to be wrong less often.
                  -CompileOnly (quick and test): compile exactly what the mode would run and run nothing; the
                  build-seed producer (rust/tools/build-seed.ps1) uses it to fill rust/target with test binaries.
    build        cargo build. --release unless -DebugProfile (matches build.ps1's existing
                  default exactly -- this mode exists for backward compatibility with that
                  script's long-standing behavior, not because "build" is meant to imply a dev
                  profile). -TestOptBuild builds with pg-test-opt instead, sharing check/test's
                  artifacts.
                  -ReleaseFeatures (with -Package pg-cli) adds --features foma-tools, as release.yml builds; the exe then lists `screen` in `--describe`.
    test          the fast suite, built with the pg-test-opt profile (release-derived, thin/no
                  LTO -- see rust/Cargo.toml's comment) instead of full release, unless
                  -DebugProfile. Prefers cargo-nextest when installed, like test.ps1 always has.
                  Refuses BEFORE cargo starts (exit $script:ExitCodeConformanceSuiteMissing,
                  18) if `conformance/` can't be brought to the commit named in `conformance.commit` --
                  conformance_fixtures_gate is part of this ordinary suite, not #[ignore]d, so a
                  fresh worktree that skipped this would fail minutes into a build with a
                  confusing panic instead. See Sync-ConformanceSuite in _common.ps1 (or
                  run rust/tools/conformance.ps1 standalone) for what that means: a filtered
                  clone of the suite at exactly that commit, moved when the pin moves.
                  HC_CONFORMANCE_SUITE=<path> uses a local copy and skips the pin check. The `machine`
                  submodule is not initialized: nothing the managed modes run reads its working tree.
    corpus-test   like test, but ALSO refuses BEFORE cargo starts if any required corpus-manifest
                  file is absent, sets PANGLOSS_CORPUS_REQUIRED=1 so pg_conformance_fixtures::corpus
                  panics rather than skips on a missing input, and fails afterward if cargo
                  exited 0 having recorded zero executed corpus cases.
    conformance-test
                  the same suite `test` runs, but it MUST be told which fixtures it covers:
                  -Scope local (conformance-staging/** only, this repo's own fixtures) or
                  -Scope all (those plus conformance/**). There is NO default -- an
                  unclaimed run exits $script:ExitCodeConformanceScopeUnclaimed (20) before
                  taking a build slot or starting cargo, because "green" over the staged
                  fixtures alone and "green" over those plus every upstream fixture are
                  different claims and nothing here should guess which one you meant. The
                  claim reaches the fixture walker as PANGLOSS_CONFORMANCE_SCOPE and is
                  printed. -Scope local needs no suite, so it skips that fetch entirely.
                  `test` and `corpus-test` claim `all` explicitly and print it too.
    release       cargo build --release -- the actual fat-LTO deliverable profile, for optimized
                  binaries and production-equivalent perf measurements. On success it COPIES the
                  binaries out to dist/v<version>/ with a .sha256 beside each, and exits 28 if the
                  build produced nothing to copy: the target dir is a cache gc may reclaim, so a
                  deliverable left only there is not a deliverable.
    doctor        prints the preflight record and exits non-zero on an unsafe/incomplete
                  environment -- including the `conformance` suite state (attempts the
                  same fetch test/corpus-test do, since it's cheap and idempotent once already
                  present; folded into the unsafe/exit-code decision, unlike the exhaustion history
                  below, because it describes the environment RIGHT NOW rather than a past,
                  already-recovered-from event). Runs no cargo command at all. Also reports
                  (without failing on) any Resource-Exhaustion-Detector history from the last 7
                  days -- see Get-ResourceExhaustionEvents in _common.ps1.
    gc            reports (dry-run, the default) or removes (-Apply) managed target directories
                  this repository owns and no longer needs. -WhatIf keeps every cleanup action dry.
                  Linux also reaps only verified orphan processes, using the build-slot records and
                  /proc; see _linux_gc.ps1. Target ownership remains marker- and worktree-based.
    run           runs an arbitrary PanGloss binary -- an example, a workspace bin, or an
                  already-built .exe through the same managed process seam as a Cargo launch,
                  instead of an unmanaged direct invocation. Exactly ONE of -Example / -Bin / -Exe is required:
                    -Example <name>   `cargo run --example <name>` (builds first, then runs the
                                      result as a child of cargo).
                    -Bin <name>       `cargo run --bin <name>`, same as above.
                    -Exe <path>       runs an already-built executable directly, no cargo involved.
                  Args after a literal `--` are passed through to the binary. `-Package` selects
                  which workspace crate's example/bin to build when the name is ambiguous; it is
                  ignored with -Exe. `run` DOES take a slot -- but its OWN pool (4 wide by default,
                  PANGLOSS_RUN_SLOTS / -MaxConcurrentRuns), not one of the 2 build slots, because a
                  build is bounded by disk and memory while a run is bounded by CPU, and queueing a
                  0.3s `pangloss parse` behind a three-minute build served no resource purpose. A
                  light runs use the run pool. `-Heavy` takes a BUILD slot for a probe that really is
                  build-sized (a large example). A light run that keeps consuming resources
                  is telling you something about the grammar.
    preland       required before landing on main. Light by default: fmt, clippy, source guards, the
                  changed crates' tests, the rust/tools tool tests, and conformance when an analysis
                  crate changed. `-Full` adds the heavy gates the merge queue reruns (FST test set,
                  stats manifest, wider conformance triggers). The changed crates' tests run last and do
                  not start once a step has failed; `-KeepGoing` runs every step anyway. See preland.ps1.
                  `-Base <rev>` sets the diff base (default origin/main); `-All` runs every check.

  Examples:
    rust\tools\pg.ps1 -Mode check                  # does everything, including test code, compile?
    rust\tools\pg.ps1 -Mode lock-refresh           # release only: refresh workspace versions offline
    rust\tools\pg.ps1 -Mode quick -Package pg-foma # + that package's unit tests
    rust\tools\pg.ps1 -Mode test -FailFast         # stop at the first failure (default: report all)
    rust\tools\pg.ps1 -Mode build -Package pg-foma
    rust\tools\pg.ps1 -Mode test
    rust\tools\pg.ps1 -Mode corpus-test -Package pg-foma -Filter f1_sena
    rust\tools\pg.ps1 -Mode release
    rust\tools\pg.ps1 -Mode doc            # rustdoc; the only thing that enforces the doc-link deny
    rust\tools\pg.ps1 -Mode doctor
    rust\tools\pg.ps1 -Mode preland        # before landing on main
    rust\tools\pg.ps1 -Mode gc            # dry run, reports only
    rust\tools\pg.ps1 -Mode gc -WhatIf    # explicit dry run
    rust\tools\pg.ps1 -Mode gc -Apply     # reaps verified orphans and deletes disposable targets
    rust\tools\pg.ps1 -Mode run -Package pg-foma -Example phonology_probe -- --grammar foo.xml
    rust\tools\pg.ps1 -Mode run -Bin pangloss -- batch --threads 1 --word-timeout-ms 5000
    rust\tools\pg.ps1 -Mode run -Exe C:\path\to\already-built.exe -- --some-flag
    rust\tools\pg.ps1 -Mode run -Exe .\phonology_probe.exe -Heavy            # build slot + build-sized ceilings

  -Filter vs -TestTarget (documented here because getting this backwards cost seven wrong invocations
  in one session): -Filter narrows EXECUTION ONLY -- appended as a bare positional to the test runner,
  it matches TEST NAMES as a substring, never file names or test-target names, and cargo still
  compiles and links every test target in the package regardless. -TestTarget narrows COMPILATION --
  it maps to cargo's `--test <name>`, building and linking ONE test binary instead of every target in
  the package (pg-parse has several) and the difference between a ~10s warm run
  and a ~996s cold one. A zero-match -Filter fails loudly ("no tests to run", exit 4); a PARTIAL match
  is silent -- it runs some tests, exits 0, and omits the ones you meant.

  -Jobs / -TestThreads: 0 means "derive from the machine" (Get-CargoJobBudget: logical cores minus
  the interactive reserve, narrowed further by available memory; each build is sized as if alone and BelowNormal priority shares cores when builds overlap) -- see
  docs/research/build-resource-governance.md. A positive value overrides the derivation outright for
  one run, e.g. at the console with no remote session to protect. They are separate knobs because they
  bound different phases: -Jobs caps compilation, -TestThreads caps how many test processes execute.

  Slot pools: builds and runs queue separately (-MaxConcurrent, default 2; -MaxConcurrentRuns,
  default 4). Both are named-mutex pools, so a holder that dies leaves its slot ABANDONED and the
  kernel hands it to the next waiter -- see Enter-ResourceSlot. Builds are not pre-divided across
  slots; BelowNormal priority arbitrates when builds and runs overlap. Only the build pool is swept for stale
  holders (Remove-StaleBuildSlotHolders).

  -BuildSlotTimeoutSeconds (default 1800 = 30 minutes): long enough that a normal queued build never
  trips it, short enough that a genuinely wedged holder (crashed mid-build without releasing) is
  reported rather than blocking every other worktree's build silently forever.

  Host admission: every heavy mode (check quick build test corpus-test conformance-test release doc
  preland, and `run -Heavy`) re-runs itself as `stile run --class <class> -- pwsh -NoProfile -File pg.ps1 <same
  arguments>` before taking a slot, so a queued build holds nothing while the host is loaded; stile's exit code is
  this run's. -Class urgent|normal|background (default normal; urgent for work that blocks the release queue)
  picks the class. Skipped, with one visible line, when stile is not on PATH (CI) or PANGLOSS_SKIP_ADMIT=1;
  PANGLOSS_ADMITTED=1 (set in the re-run) stops preland's child pg.ps1 runs from wrapping themselves again.

  Preland pass receipt: a passing `-Mode preland` on a clean tree is remembered (HEAD, the hashes of preland.ps1
  and pg.ps1, -Base, -Full/-All) in ~/.cache/pangloss/preland-receipts/ (newest 200). The same key later prints
  "preland already passed for <sha> at <ts>" and exits 0 before admission. A dirty tree, another key or a failed
  run runs normally; `-Force` reruns anyway (owner or lead asking explicitly). Run preland once at READY, not per
  WIP commit. PANGLOSS_PRELAND_RECEIPTS=<dir|off>. See _preland-receipt.ps1.

  Run receipts: one row per run, written by the process that does the work (the re-run under stile run; the outer
  process that wrapped it logs nothing). Each run that reaches admission, a slot or the end appends one JSON line (mode,
  worktree, HEAD, seed result, admit/slot/build/test/total seconds, exit, package selection, and what was built: see
  _timings.ps1) to
  ~/.cache/pangloss/timings/pg-runs.jsonl (PANGLOSS_TIMINGS_LOG=<path|off>); a logging failure never
  changes the run. Median/p90 by mode: `pwsh -NoProfile -File rust/tools/pg-timings.ps1`.
#>
# PositionalBinding = $false is a CORRECTNESS gate, not style. Without it every string parameter
# below is implicitly positional, so a stray or misplaced cargo flag is silently absorbed as the
# VALUE of whichever positional slot happens to be free instead of reaching $ExtraArgs. Measured:
# `pg.ps1 -Mode test -Package pg-foma --no-capture` bound "--no-capture" to -Filter, so nextest ran
# with a filter no test name can match -- "0 tests run" while looking like a successful filtered run.
# `pg.ps1 -Mode build -Package pg-foma --example foo` bound "--example" to -Path and "foo" to -Base.
# That is the self-concealing class of failure this script exists to prevent: an argument that
# changes what runs, absorbed without a word. Unknown tokens now flow to $ExtraArgs (and on to
# cargo) or fail loudly. -Mode keeps Position = 0 so `pg.ps1 build` still works rather than blocking
# on a Mandatory-parameter prompt, which in an agent context is an unattended hang.
[CmdletBinding(PositionalBinding = $false)]
param(
    [Parameter(Mandatory, Position = 0)]
    [ValidateSet('lock-refresh', 'check', 'quick', 'build', 'test', 'corpus-test', 'conformance-test', 'release', 'doc', 'doctor', 'gc', 'run', 'new-worktree', 'remove-worktree', 'preland')]
    [string]$Mode,
    # conformance-test only and MANDATORY there; no default by design (see CLAUDE.md).
    [ValidateSet('local', 'all')][string]$Scope = '',
    # new-worktree only: where to create it, which revision to base it on, and the branch name.
    [string]$Path = '',
    [string]$Base = '',
    [string]$Branch = '',
    [string]$Package = '',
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
    # build only: the pg-test-opt profile that check and test use, instead of fat-LTO --release.
    [switch]$TestOptBuild,
    # build only, with -Package pg-cli: add `--features foma-tools`, the feature set release.yml builds pangloss with; without it the exe has no `screen` command.
    [switch]$ReleaseFeatures,
    [switch]$HygieneBootstrap,
    # quick/test only: compile exactly what the mode would run and stop before running anything (the build-seed producer's way to fill target/ with test binaries).
    [switch]$CompileOnly,
    [switch]$NoNextest,
    # test only: run just the tests of crates changed since -AffectedBase (and the crates depending on them); shared paths fall back to the full suite.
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
    [ValidateSet('strict', 'development', 'off')][string]$BaseMode = 'development',
    [switch]$Apply,
    [switch]$WhatIf,
    # preland only: also run the heavy gates the merge queue reruns (path-gated, as before #715).
    [switch]$Full,
    # preland only: run every check regardless of path gating (implies -Full).
    [switch]$All,
    # preland only: rerun even when a pass receipt for this head and tool version exists.
    [switch]$Force,
    # preland only: run every step even after one has failed (see preland.ps1).
    [switch]$KeepGoing,
    # gc only: also reclaim fully-committed worktrees idle this many days; 0 (default) leaves them alone.
    [int]$StaleWorktreeDays = 0,
    # gc only: disk only. Deletes build output, never a worktree; lists stale worktrees with their `stile worktree remove` command; reaps no process or build-slot holder.
    [switch]$DiskOnly,
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$ExtraArgs = @()
)

. "$PSScriptRoot\_common.ps1"
. "$PSScriptRoot\_warm.ps1"
. "$PSScriptRoot\_timings.ps1"
. "$PSScriptRoot\_preland-receipt.ps1"
. "$PSScriptRoot\_preland-report.ps1"
. "$PSScriptRoot\_late-seed.ps1"
. "$PSScriptRoot\_test-inventory.ps1"

# Run receipt (rust/tools/_timings.ps1): one JSON line per run; never changes the run's result.
$script:PgRunClock = [Diagnostics.Stopwatch]::StartNew()
$script:PgTryClock = $null
$script:PgBuildMark = $null
$script:PgSlotSeconds = $null
$script:PgBuildSince = $null
function Save-PgRunReceipt {
    param([int]$ExitCode)
    try {
        $total = $script:PgRunClock.Elapsed.TotalSeconds
        $work = if ($script:PgTryClock) { $script:PgTryClock.Elapsed.TotalSeconds } else { 0.0 }
        $build = if ($null -ne $script:PgBuildMark) { $script:PgBuildMark } else { $work }
        $output = if ($script:PgBuildSince) { Get-PgBuildOutput -SinceUtc $script:PgBuildSince -TargetDir $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path (Get-RustRoot) 'target' }) }
        $rec = New-PgTimingRecord -Mode $Mode -RepoRoot (Get-RepoRoot) -ExitCode $ExitCode `
            -SlotSeconds $script:PgSlotSeconds -BuildSeconds $build -TestSeconds ($work - $build) -TotalSeconds $total `
            -SeedOverride $script:PgLateSeedReceipt -Output $output `
            -Packages @(Get-ExplicitPackageNames -Package $Package -ExtraArgs $ExtraArgs)
        $null = Write-PgTimingRecord -Record $rec
    } catch { }
}

if (-not $IsWindows -and -not $IsLinux) {
    Write-Host '[pg] unsupported platform: this tool supports Windows and Linux only.' -ForegroundColor Red
    exit $script:ExitCodeUnsupportedPlatform
}
if ($WhatIf -and $Mode -ne 'gc') {
    Write-Host '[pg] -WhatIf applies to -Mode gc only.' -ForegroundColor Red
    exit 2
}
if ($ReleaseFeatures -and ($Mode -ne 'build' -or $Package -ne 'pg-cli')) {
    Write-Host '[pg] -ReleaseFeatures applies to -Mode build -Package pg-cli only.' -ForegroundColor Red
    exit 2
}
if ($TestOptBuild -and ($Mode -ne 'build' -or $DebugProfile)) {
    Write-Host '[pg] -TestOptBuild applies to -Mode build only, and not with -DebugProfile.' -ForegroundColor Red
    exit 2
}
if ($Affected -and ($Mode -ne 'test' -or $Package -or $TestTarget -or $Filter)) {
    Write-Host '[pg] -Affected applies to plain -Mode test only (not with -Package, -TestTarget or -Filter).' -ForegroundColor Red
    exit 2
}
if ($CompileOnly -and $Mode -notin @('quick', 'test')) {
    Write-Host '[pg] -CompileOnly applies to -Mode quick and -Mode test only.' -ForegroundColor Red
    exit 2
}
if (($All -or $Full -or $Force -or $KeepGoing) -and $Mode -ne 'preland') {
    Write-Host '[pg] -Full, -All, -Force and -KeepGoing apply to -Mode preland only.' -ForegroundColor Red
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
if ($HygieneBootstrap -and ($Mode -ne 'build' -or $Package -ne 'pg-comment-hygiene' -or -not $DebugProfile -or $ExtraArgs.Count -gt 0 -or $TestTarget -or $Filter -or $Bin -or $Example -or $Exe -or $Scope)) {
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

# Dispatched before any slot is taken: preland runs child pg.ps1 calls that each take their own.
if ($Mode -eq 'preland') {
    if ($ExtraArgs.Count -gt 0) {
        Write-Host "[pg] -Mode preland takes only -Base, -Full, -All, -Force, -KeepGoing and -Jobs; it would ignore: $($ExtraArgs -join ' ')" -ForegroundColor Red
        exit 2
    }
    # Taken once: this script sets build variables before the run ends.
    $prelandEnvironment = Get-PrelandKeyEnvironment
    # Before admission: a repeat of a passed preland costs nothing. The re-run under stile skips this check.
    $prelandKey = Get-PrelandReceiptKey -RepoRoot (Get-RepoRoot) -Base $Base -Full:$Full -All:$All -Environment $prelandEnvironment
    if (-not $Force -and $env:PANGLOSS_ADMITTED -ne '1') {
        $passed = Find-PrelandReceipt -Key $prelandKey
        if ($passed) { Write-Host "preland already passed for $($passed.head) at $($passed.ts) (-Force reruns)"; exit 0 }
    }
    # The outer logs no run row (the re-run does); it saves the inner output as the report and ends with the verdict line (#1346).
    $prelandLines = [System.Collections.Generic.List[string]]::new()
    $prelandHead = (& git -C (Get-RepoRoot) rev-parse HEAD 2>$null | Out-String).Trim()
    $prelandCommand = "pg.ps1 $((ConvertTo-PgArgumentList -Bound $PSBoundParameters) -join ' ')"
    $wrapped = Invoke-PgUnderStileRun -Bound $PSBoundParameters -Mode $Mode -Class $Class -Capture $prelandLines
    if ($null -ne $wrapped) {
        $prelandReport = Save-PrelandReport -Lines $prelandLines -ExitCode $wrapped -Head $prelandHead -Command $prelandCommand
        Write-Host (Get-PrelandFinalLine -ExitCode $wrapped -Lines $prelandLines -ReportPath $prelandReport) -ForegroundColor $(if ($wrapped -eq 0) { 'Green' } else { 'Red' })
        exit $wrapped
    }
    $script:PgTryClock = [Diagnostics.Stopwatch]::StartNew()
    $prelandArgs = @()
    if ($Jobs -gt 0) { $prelandArgs += @('-Jobs', "$Jobs") }
    if ($Base) { $prelandArgs += @('-Base', $Base) }
    if ($Full) { $prelandArgs += '-Full' }
    if ($All) { $prelandArgs += '-All' }
    if ($KeepGoing) { $prelandArgs += '-KeepGoing' }
    if ($Force) { $prelandArgs += '-Force' }
    # Under the wrapper (PANGLOSS_ADMITTED) the outer process saves the report; here, with no outer, this process does.
    $keepReport = $env:PANGLOSS_ADMITTED -ne '1'
    # Gate builds never use incremental state.
    $env:CARGO_INCREMENTAL = '0'
    & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'preland.ps1') @prelandArgs 2>&1 | ForEach-Object { Write-Host "$_"; if ($keepReport) { $prelandLines.Add("$_") } }
    $prelandCode = $LASTEXITCODE
    Save-PgRunReceipt -ExitCode $prelandCode
    $prelandEndKey = Get-PrelandReceiptKey -RepoRoot (Get-RepoRoot) -Base $Base -Full:$Full -All:$All -Environment $prelandEnvironment
    $prelandWhy = Complete-PrelandReceipt -StartKey $prelandKey -EndKey $prelandEndKey -ExitCode $prelandCode
    if ($prelandWhy) { Write-Host "[pg] $prelandWhy" -ForegroundColor Yellow }
    if ($keepReport) {
        $prelandReport = Save-PrelandReport -Lines $prelandLines -ExitCode $prelandCode -Head $prelandHead -Command $prelandCommand
        Write-Host (Get-PrelandFinalLine -ExitCode $prelandCode -Lines $prelandLines -ReportPath $prelandReport) -ForegroundColor $(if ($prelandCode -eq 0) { 'Green' } else { 'Red' })
    }
    exit $prelandCode
}

# The thin-LTO profile rust/Cargo.toml declares as `[profile.pg-test-opt]`; see that file's comment for why.
$script:TestOptProfile = 'pg-test-opt'
$inCi = [bool]$env:GITHUB_ACTIONS
$testProfileChoice = Get-PgTestProfile -Mode $Mode -IsLinuxHost ([bool]$IsLinux) -InCi $inCi -DebugProfile ([bool]$DebugProfile) -Override "$env:PANGLOSS_TEST_PROFILE"
if ($Mode -in $script:LocalProfileModes) { $script:TestOptProfile = $testProfileChoice.Profile }

$repoRoot = Get-RepoRoot
$rustRoot = Get-RustRoot

# Validates cgroup evidence; ordinary builds use native memory admission rather than a host cap.
$linuxHostProof = $null
if ($IsLinux -and $Mode -notin @('gc', 'new-worktree', 'remove-worktree')) {
    $linuxHostProof = Get-LinuxHostCgroupPreflight
    if (-not $linuxHostProof.Ok -and $Mode -ne 'doctor') {
        Write-Host "[pg] Linux host cgroup preflight failed BEFORE Cargo: $($linuxHostProof.Detail)" -ForegroundColor Red
        Write-Host '[pg] recovery: use a valid cgroup-v2 hierarchy with readable memory.max evidence; ordinary managed builds do not require a finite cap.' -ForegroundColor Yellow
        exit $script:ExitCodeLinuxHostContainment
    }
}

if ($Mode -eq 'new-worktree') {
    # The bootstrap half of the exact-base contract: without it, no worktree has metadata and Test-WorktreeBase can only report "unverified".
    if (-not $Path) { Write-Host '[pg] new-worktree requires -Path' -ForegroundColor Red; exit 2 }
    if (-not $Base) { Write-Host '[pg] new-worktree requires -Base (a revision: branch, tag, or SHA)' -ForegroundColor Red; exit 2 }

    # Resolve to a full object ID before creating anything: a branch name resolved later is exactly how a worktree ends up on the wrong commit.
    $resolved = (git rev-parse --verify "$Base^{commit}" 2>$null)
    if ($LASTEXITCODE -ne 0 -or -not $resolved) {
        Write-Host "[pg] cannot resolve -Base '$Base' to a commit in this repository." -ForegroundColor Red
        exit $script:ExitCodeWrongBase
    }
    $resolved = $resolved.Trim()
    if (Test-Path $Path) {
        Write-Host "[pg] refusing to create a worktree at an existing path: $Path" -ForegroundColor Red
        exit 2
    }
    if (-not $Branch) { $Branch = "worktree-" + (Split-Path $Path -Leaf) }

    Write-Host "[pg] creating worktree at $Path from $Base -> $resolved (branch $Branch)" -ForegroundColor Cyan
    & git worktree add -b $Branch $Path $resolved
    if ($LASTEXITCODE -ne 0) {
        Write-Host '[pg] git worktree add failed; nothing was recorded.' -ForegroundColor Red
        exit $LASTEXITCODE
    }

    $newRoot = (Resolve-Path -LiteralPath $Path).ProviderPath
    $meta = Write-WorktreeMeta -RepoRoot $newRoot -RequestedRevision $Base -ResolvedObjectId $resolved -Branch $Branch
    Write-Host "[pg] recorded base in $(Get-WorktreeMetaPath -RepoRoot $newRoot)" -ForegroundColor Green
    Write-Host "[pg] requested '$($meta.requested_revision)' -> resolved $($meta.resolved_object_id)" -ForegroundColor DarkGray
    Write-Host '[pg] NOTE: private corpora under samples/data/ are gitignored and are NOT copied into a new worktree. Corpus-backed suites read the shared corpus root (PANGLOSS_CORPUS_ROOT, else ~/.cache/pangloss/corpus; see docs/design/shared-corpus.md) and refuse under -Mode corpus-test until it is populated.' -ForegroundColor Yellow

    # Born ready: fetches the suite now rather than leaving every fresh worktree to fail it later.
    $conformanceResult = Sync-ConformanceSuite -RepoRoot $newRoot
    if ($conformanceResult.Ok) {
        Write-Host "[pg] conformance suite ($($conformanceResult.Mode)): $($conformanceResult.Detail)" -ForegroundColor Green
    } else {
        Write-Host "[pg] conformance suite fetch FAILED: $($conformanceResult.Detail)" -ForegroundColor Red
        if ($conformanceResult.RecoveryCommand) {
            Write-Host "[pg] the worktree was created; run this by hand once fixed: $($conformanceResult.RecoveryCommand)" -ForegroundColor Yellow
        }
        exit $script:ExitCodeConformanceSuiteMissing
    }
    exit 0
}

# Before the disk/memory gates deliberately: this mode IS the disk recovery, so gating it would refuse the one command that creates some.
if ($Mode -eq 'remove-worktree') {
    if (-not $Path) { Write-Host '[pg] remove-worktree requires -Path' -ForegroundColor Red; exit 2 }
    $removal = Remove-ManagedWorktree -RepoRoot $repoRoot -Path $Path -Apply:$Apply
    if (-not $removal.Ok) {
        Write-Host "[pg] refusing to remove this worktree ($($removal.Refusal)): $($removal.Detail)" -ForegroundColor Red
        if ($removal.Refusal -eq 'dirty') {
            Write-Host '[pg] committed work would survive removal because the branch outlives the worktree; uncommitted work would not, so this one is yours to decide.' -ForegroundColor Yellow
            foreach ($p in ($removal.DirtyPaths | Select-Object -First 10)) { Write-Host "  $p" -ForegroundColor Yellow }
            if ($removal.DirtyPaths.Count -gt 10) { Write-Host "  ... and $($removal.DirtyPaths.Count - 10) more" -ForegroundColor Yellow }
        }
        exit 2
    }
    if (-not $Apply) {
        Write-Host "[pg] $($removal.Detail)" -ForegroundColor Cyan
        foreach ($t in $removal.Targets) { Write-Host "  would free $($t.SizeGB)GB  $($t.Path)" -ForegroundColor Cyan }
        Write-Host '[pg] dry run -- pass -Apply to actually remove it.' -ForegroundColor DarkGray
        exit 0
    }
    Write-Host "[pg] removed worktree $($removal.Path) (branch $($removal.Branch) is untouched and still checkoutable)" -ForegroundColor Green
    foreach ($t in $removal.TargetsRemoved) { Write-Host "  freed $($t.SizeGB)GB  $($t.Path)" -ForegroundColor Green }
    if ($removal.TargetsRemoved.Count -lt $removal.Targets.Count) {
        Write-Host "[pg] $($removal.Targets.Count - $removal.TargetsRemoved.Count) target dir(s) were left in place: $($removal.TargetSkipReason)" -ForegroundColor Yellow
    }
    exit 0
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
$fatLto = ($Mode -eq 'release') -or (($Mode -eq 'build') -and (-not $DebugProfile) -and (-not $TestOptBuild)) -or (($Mode -eq 'run') -and (-not $Exe) -and (-not $DebugProfile))
$perJobMemGB = Get-MemoryPerProcessGB -FatLto:$fatLto

$jobsExplicit = ($Jobs -gt 0)
if (-not $jobsExplicit) { $Jobs = Get-PgDefaultJobs -AvailableMemGB $availableMemGB -PerJobMemGB $perJobMemGB }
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
    # Outside rust/target, so a seed or follow-main tree never records its own path in target dep-info.
    . (Join-Path $PSScriptRoot '_comment-hygiene-tool.ps1')
    $targetDir = Get-HygieneBootstrapTargetDir
    New-Item -ItemType Directory -Force -Path $targetDir | Out-Null
} else {
    $targetDir = Resolve-TargetDir -RustRoot $rustRoot
}
if ($targetDir) { $env:CARGO_TARGET_DIR = $targetDir }

# A target removed after worktree creation would build cold; restore it from the build seed first (rust/tools/_late-seed.ps1).
if (-not $HygieneBootstrap -and -not $WhatIf -and $Mode -in @('check', 'quick', 'build', 'test', 'corpus-test', 'conformance-test', 'release')) {
    $lateSeedLine = Invoke-LateSeedRestore -RepoRoot $repoRoot -CustomTarget:([bool]$targetDir)
    if ($lateSeedLine) { Write-Host $lateSeedLine -ForegroundColor Yellow }
}

$repoId = Get-RepoIdentity -RepoRoot $repoRoot

# Warm path (_warm.ps1): a stamp holds gate verdicts only, never a test result; the runner always runs.
$warmEligible = $IsLinux -and -not $inCi -and $Mode -in @('check', 'quick', 'test') -and -not $HygieneBootstrap -and -not $Affected -and $env:PANGLOSS_WARM -ne 'off' -and $env:PANGLOSS_FRESH_PROBE -ne 'off' -and (Get-Command stile -ErrorAction SilentlyContinue)
$warmProfile = if ($DebugProfile) { 'debug' } else { $script:TestOptProfile }
$warmTargetDir = if ($targetDir) { $targetDir } else { Join-Path $rustRoot 'target' }
$warmHit = $false
$warmKey = $null
# One content key serves both the per-worktree stamp and the cross-worktree gate store (fmt, hygiene, clippy verdicts).
$storeEligible = $IsLinux -and -not $inCi -and $Mode -in @('check', 'quick', 'build', 'test', 'corpus-test', 'conformance-test', 'release') -and -not $HygieneBootstrap -and $env:PANGLOSS_LINT_CACHE -ne 'off'
$contentKey = $null
if ($warmEligible -or $storeEligible) { $contentKey = Get-WarmContentKey -RepoRoot $repoRoot -RustRoot $rustRoot }
if (-not $contentKey -and $storeEligible) { Write-Host '[pg] gate store: no content key; every gate runs for real' }
$gateKey = if ($storeEligible) { $contentKey } else { $null }
if ($warmEligible -and $contentKey) {
    $warmKey = Get-WarmTreeKey -RepoRoot $repoRoot -ContentKey $contentKey -Parts @("mode=$Mode", "profile=$warmProfile", "package=$Package", "target=$TestTarget", "debug=$DebugProfile", "nonextest=$NoNextest",
        "extra=$($ExtraArgs -join ' ')", "root=$repoRoot")
    $warmWitness = Get-WarmWitness -TargetDir $warmTargetDir -Profile $warmProfile
    if ($warmKey -and $warmWitness) { $warmHit = Test-WarmStamp -Key $warmKey -Witness $warmWitness -NewestInputTicks (Get-WarmNewestInputTicks -RepoRoot $repoRoot) }
}
# The key was taken before the gates ran, so an edit made during the run is never stamped.
function Test-ContentKeyUnchanged {
    # Recomputed after a gate passed: an edit that landed mid-run means the verdict names a tree nobody checked.
    param([string]$Key)
    if (-not $Key) { return $false }
    $now = Get-WarmContentKey -RepoRoot $repoRoot -RustRoot $rustRoot
    if ($now -eq $Key) { return $true }
    Write-Host '[pg] the tree changed while the gate ran; its verdict is not recorded' -ForegroundColor DarkGray
    $false
}
function Save-GateVerdict {
    param([Parameter(Mandatory)][string]$GateId)
    if ($gateKey -and (Test-ContentKeyUnchanged -Key $gateKey)) { Add-GateVerdict -ContentKey $gateKey -GateId $GateId }
}
function Save-PgWarmStamp {
    param([int[]]$ExitCodes = @(0))
    if (-not $warmEligible -or -not $warmKey) { return }
    if (@($ExitCodes | Where-Object { $_ -ne 0 }).Count -eq 0 -and -not (Test-ContentKeyUnchanged -Key $contentKey)) { return }
    $w = Get-WarmWitness -TargetDir $warmTargetDir -Profile $warmProfile
    if ($w) { Write-WarmStampIfPassed -Key $warmKey -Witness $w -ExitCodes $ExitCodes }
}

if ($targetDir) {
    $ownership = Write-TargetOwnership -TargetDir $targetDir -RepositoryId $repoId -WorktreePath $repoRoot
    if (-not $ownership.Ok) {
        Write-Host "[pg] $($ownership.Detail)" -ForegroundColor Red
        Write-Host '[pg] recovery: point CARGO_TARGET_DIR (or PANGLOSS_SSD_CACHE_ROOT/PANGLOSS_CARGO_CACHE_ROOT) at a target dir this repository actually owns, or remove the stale marker only if you are certain it is safe to reclaim.' -ForegroundColor Yellow
        exit $script:ExitCodeBadTargetOwnership
    }
}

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
    if ($usedSccache -and -not $warmHit) { $sccacheBlocker = Get-SccachePortBlocker }
    $sccacheHealth = if ($sccacheBlocker) {
        [PSCustomObject]@{ State = 'unreachable'; Ok = $false; Detail = 'no server on the configured port' }
    } elseif ($usedSccache -and $warmHit) {
        [PSCustomObject]@{ State = 'skipped'; Ok = $true; Detail = 'not probed on the warm path (PANGLOSS_WARM=off probes it)' }
    } elseif ($usedSccache) {
        Test-SccacheHealth
    } elseif ($sccacheOff) {
        [PSCustomObject]@{ State = 'disabled'; Ok = $true; Detail = $(if ($NoSccache) { 'disabled via -NoSccache' } else { 'disabled via PANGLOSS_SCCACHE=off' }) }
    } else {
        [PSCustomObject]@{ State = 'not-installed'; Ok = $true; Detail = 'sccache not found on PATH -- this worktree compiles every dependency itself; install sccache once per machine (docs/development/agent-build-loop.md, Sharing build output across worktrees)' }
    }
    if ($usedSccache -and -not $sccacheBlocker) { $sccacheBlocker = Get-SccacheBlocker -TargetDir $targetDir -Health $sccacheHealth }
    # By effect, not message: the compile client cargo spawns must move the counter of the server on SCCACHE_SERVER_PORT.
    if ($usedSccache -and -not $sccacheBlocker -and -not $warmHit) {
        Push-Location $rustRoot
        try { $sccacheRoundTrip = Test-SccacheCompileRoundTrip -Probe { Invoke-SccacheCargoProbe -RustRoot $rustRoot -Priority $Priority -HostCgroupProof $linuxHostProof } } finally { Pop-Location }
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
if ($usedSccache) {
    if (-not $warmHit) { $null = Set-SccacheServerPriority -Priority $Priority }
}

# Disable incremental compilation whenever sccache is active so crates cache cleanly without accumulating stale session dirs.
if ($usedSccache) { $env:CARGO_INCREMENTAL = '0' }
# After the daemon is up: a daemon auto-started inside the namespace would pin its mount.
$stableNsNote = 'off: mode keeps the real worktree path'
if ($Mode -in $script:LocalProfileModes -and -not $HygieneBootstrap -and -not $inCi -and $usedSccache) { $stableNsNote = Initialize-StableNamespace -RepoRoot $repoRoot }

$baseCheck = Test-WorktreeBase -Mode $BaseMode -RepoRoot $repoRoot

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
if ($Mode -eq 'test' -or $Mode -eq 'corpus-test' -or $Mode -eq 'doctor' -or ($Mode -eq 'conformance-test' -and $Scope -ne 'local')) {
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
    $fmtGate = Get-GateId -Gate fmt -Detail "$($fmtVersion -join ' ')|$($cargoVersion -join ' ')"
    if (Test-GateVerdict -ContentKey $gateKey -GateId $fmtGate) {
        Write-Host '[pg] rustfmt: skipped -- an identical tree already passed it (PANGLOSS_LINT_CACHE=off to force).' -ForegroundColor Green
        return
    }
    $head = @(& git -C $repo rev-parse HEAD 2>$null | Select-Object -First 1)
    if ($LASTEXITCODE -ne 0 -or -not $head) { $head = "unresolved-$([guid]::NewGuid().ToString('N'))" }
    $result = Invoke-RustFmtCached -RepoRoot $repo -RustRoot $RustRoot `
        -ToolIdentity "$($fmtVersion -join ' ')|$($cargoVersion -join ' ')" -Head "$head"
    switch ($result.Status) {
        'Cached' { Write-Host '[pg] rustfmt: cached clean.' -ForegroundColor Green; Save-GateVerdict -GateId $fmtGate }
        'Clean' {
            Save-GateVerdict -GateId $fmtGate
            $scope = if (@($result.Packages).Count) { "$(@($result.Packages).Count) changed package(s)" } else { 'workspace' }
            Write-Host "[pg] rustfmt: already formatted ($scope)." -ForegroundColor Green
        }
        'Applied' {
            $scope = if (@($result.Packages).Count) { "$(@($result.Packages).Count) changed package(s)" } else { 'workspace' }
            Write-Host "[pg] rustfmt: applied ($($result.Hunks) hunk(s), $scope -- changes are in your working tree now)." -ForegroundColor Yellow
            # The keys were taken before the reflow, so they no longer name the tree that is about to be linted and tested.
            $script:gateKey = $null; $script:warmKey = $null; $script:contentKey = $null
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
    'check' { if ($DebugProfile) { 'dev (check; no codegen, no linking)' } else { "$($script:TestOptProfile) (check; no codegen, no linking)" } }
    'quick' { if ($DebugProfile) { 'dev' } else { $script:TestOptProfile } }
    'test' { if ($DebugProfile) { 'dev' } else { $script:TestOptProfile } }
    'corpus-test' { if ($DebugProfile) { 'dev' } else { $script:TestOptProfile } }
    'conformance-test' { if ($DebugProfile) { 'dev' } else { $script:TestOptProfile } }
    'doc' { 'dev (rustdoc; no codegen)' }
    'doctor' { '<none -- doctor runs no cargo command>' }
    'gc' { '<none -- gc runs no cargo command>' }
    'run' {
        if ($Exe) { '<none -- running an already-built exe directly>' }
        elseif ($DebugProfile) { 'dev' }
        else { 'release (fat LTO)' }
    }
    'build' { if ($DebugProfile) { 'dev' } elseif ($TestOptBuild) { $script:TestOptProfile } else { 'release (fat LTO)' } }
    default { if ($DebugProfile) { 'dev' } else { 'release (fat LTO)' } }
}

if ($warmHit) { Write-Host "[pg] warm: this tree already passed fmt, hygiene and clippy for these inputs; skipping their re-run and the verbose preflight (PANGLOSS_WARM=off disables)" -ForegroundColor Green }
else { Write-Preflight -Mode $Mode -Profile $profileLabel -RepoRoot $repoRoot -TargetDir $targetDir `
    -BaseCheck $baseCheck -SccacheHealth $sccacheHealth -FreeGB $freeGB -DiskCheck $diskCheck `
    -MemoryCheck $memCheck -RunSlots $runSlots `
    -CorpusState $corpusState -ConformanceCheck $conformanceCheck `
    -MaxConcurrent $MaxConcurrent -Jobs $Jobs -JobsExplicit:$jobsExplicit `
    -JobsBudget $jobsBudget -MemoryPerJobGB $perJobMemGB `
    -TestThreads $(if ($Mode -in @('quick', 'test', 'corpus-test', 'conformance-test')) { $TestThreads } else { 0 }) `
    -TestThreadsBudget $testThreadsBudget -Priority $Priority -HostCgroupProof $linuxHostProof }

if ($Mode -in $script:LocalProfileModes) {
    Write-Host "profile choice: $($testProfileChoice.Profile) ($($testProfileChoice.Reason))"
    Write-Host "stable-path namespace: $stableNsNote"
}

if ($BaseMode -ne 'off' -and $baseCheck.Checked -and -not $baseCheck.Ok) {
    Write-Host "[pg] worktree base check FAILED ($BaseMode mode): $($baseCheck.Detail)" -ForegroundColor Red
    Write-Host '[pg] recovery: this worktree is not at the commit it was created from. Re-create the worktree at the intended base rather than rebasing/checking out automatically -- this tool never does that for you (it can discard context or invalidate a build cache you were relying on).' -ForegroundColor Yellow
    exit $script:ExitCodeWrongBase
}

if (-not $diskCheck.Ok) {
    Write-Host "[pg] $($diskCheck.Detail)" -ForegroundColor Red
    $stale = @(Get-StaleWorktreeCandidates -RepoRoot $repoRoot)
    if ($stale.Count -gt 0) {
        Write-Host "[pg] $($stale.Count) worktree(s) look reclaimable -- fully committed, and idle 3+ days:" -ForegroundColor Yellow
        foreach ($w in ($stale | Select-Object -First 8)) {
            Write-Host "  $($w.IdleDays)d idle  $($w.Name)  [$($w.Branch)]" -ForegroundColor Yellow
        }
        if ($stale.Count -gt 8) { Write-Host "  ... and $($stale.Count - 8) more" -ForegroundColor Yellow }
        Write-Host '[pg] remove one with: pg.ps1 -Mode remove-worktree -Path <path> -- it also reclaims that worktree''s target dirs, which hold far more than the checkout does.' -ForegroundColor Yellow
        Write-Host '[pg] plain `git worktree remove` would leave the managed target dirs behind, which hold far more than the checkout does.' -ForegroundColor Yellow
        Write-Host '[pg] the branch outlives the worktree either way, so committed work stays recoverable by checkout.' -ForegroundColor Yellow
        Write-Host '[pg] a worktree holding ANY uncommitted or untracked file is never listed above; decide those by hand.' -ForegroundColor Yellow
    }
    Write-Host '[pg] also: pg.ps1 -Mode gc -Apply reclaims stale managed target directories this repository owns.' -ForegroundColor Yellow
    Write-Host '[pg] sibling repositories keep their own worktrees; this list covers only this one.' -ForegroundColor DarkGray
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
    Write-Host '[pg] recovery: wait for whatever is holding memory to finish, or reap orphans with pg.ps1 -Mode gc -Apply (it kills only dead-parent processes and never a live build). Do NOT kill a large rustc/cargo blindly -- it may belong to another worktree that is building normally.' -ForegroundColor Yellow
    Write-Host "[pg] override for one run with PANGLOSS_MIN_FREE_MEM_GB=<gb> if you know the reading is stale, but understand that this gate exists because the machine was taken to zero memory twice." -ForegroundColor DarkGray
    exit $script:ExitCodeLowMemory
}

# Skipped on a warm hit: the stamp key hashes every tracked, changed and untracked file, so a hit proves the inventory is unchanged.
if (-not $warmHit -and $Mode -in @('check', 'quick', 'build', 'test', 'corpus-test', 'conformance-test', 'release')) {
    $inventoryProblems = @(Get-TestSourceCrateSpecs -RepoRoot $repoRoot | ForEach-Object {
        Get-TestSourceMappingProblems -Spec $_ -InventoryPath 'rust/tools/_test-inventory.ps1'
    })
    if ($inventoryProblems.Count -gt 0) {
        foreach ($problem in $inventoryProblems) { Write-Host "[pg] $problem" -ForegroundColor Red }
        Write-Host '[pg] refused BEFORE starting cargo: CI test-harness consolidation (rust/tools/tests/test-harness-consolidation.tests.ps1) fails this tree.' -ForegroundColor Red
        exit $script:ExitCodeTestInventory
    }
}

# The seed producer builds a commit CI already gated; rustfmt would also rewrite the tree it must save clean.
$seedProducerLean = $env:STILE_SEED_PRODUCER -eq '1' -and $Mode -eq 'test' -and $CompileOnly
if ($seedProducerLean) { Write-Host '[pg] seed producer: rustfmt and comment hygiene skipped (CI gates them); clippy is kept because worktrees reuse its artifacts.' -ForegroundColor Green }

if (-not $warmHit -and -not $seedProducerLean -and $Mode -in @('check', 'quick', 'build', 'test', 'corpus-test', 'conformance-test', 'release', 'doc')) {
    Invoke-RustFmt -RustRoot $rustRoot
}

# Fatal in every compile mode: CI refuses the same tree. doctor reports it below; a stale native checker may bootstrap a nested build.
if ($HygieneBootstrap) {
    Write-Host '[pg] hygiene preflight omitted only while compiling the checker itself.'
} elseif (-not $warmHit -and -not $seedProducerLean -and $Mode -in @('check', 'quick', 'build', 'test', 'corpus-test', 'conformance-test', 'release', 'doc')) {
    if (Test-GateVerdict -ContentKey $gateKey -GateId (Get-GateId -Gate hygiene)) {
        Write-Host '[pg] comment hygiene: skipped -- an identical tree already passed it (PANGLOSS_LINT_CACHE=off to force).' -ForegroundColor Green
    } elseif (-not (Invoke-CommentHygieneReport -ToolRoot $PSScriptRoot)) {
        Write-Host '[pg] refused BEFORE starting cargo: fix the comment-hygiene violations above (rules: .claude/skills/code-comments/SKILL.md; offenders: rust/tools/comment-hygiene.ps1 -List).' -ForegroundColor Red
        exit $script:ExitCodeCommentHygiene
    } else {
        Save-GateVerdict -GateId (Get-GateId -Gate hygiene)
    }
}

# Fatal in every compile mode: CI's lint job runs the same line-count ratchet (#975). In-process and cheap, so no verdict cache.
if (-not $HygieneBootstrap -and $Mode -in @('check', 'quick', 'build', 'test', 'corpus-test', 'conformance-test', 'release', 'doc')) {
    & (Join-Path $PSScriptRoot 'oversized-gate.ps1') -RepoRoot $repoRoot
    if ($LASTEXITCODE -ne 0) {
        Write-Host '[pg] refused BEFORE starting cargo: fix the oversized-file violations above (rust/tools/oversized-gate.ps1, allowlist rust/tools/oversized-files.txt).' -ForegroundColor Red
        exit $script:ExitCodeOversizedFile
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
    # Conformance IS folded into $unsafe: it describes the environment RIGHT NOW, same as disk/memory/base/sccache.
    # docs/research/build-resource-governance.md
    $linuxContainmentUnsafe = $IsLinux -and ($null -eq $linuxHostProof -or -not $linuxHostProof.Ok)
    $unsafe = ($baseCheck.Checked -and -not $baseCheck.Ok) -or (-not $diskCheck.Ok) -or (-not $memCheck.Ok) -or ($usedSccache -and -not $sccacheHealth.Ok) -or ($conformanceCheck -and -not $conformanceCheck.Ok) -or $linuxContainmentUnsafe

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
    $gcApply = $Apply -and -not $WhatIf
    $gcRootError = ''
    if ($IsLinux) {
        try { $gcRoots = @(Get-LinuxGcTargetRoots) } catch { $gcRootError = $_.Exception.Message; $gcRoots = @() }
    } else {
        $gcRoots = @($script:SsdCacheRoot, $script:HddCacheRoot)
    }
    $unscannedTargetDir = ''
    if ($IsLinux -and $env:CARGO_TARGET_DIR) {
        try {
            if (-not [System.IO.Path]::IsPathRooted($env:CARGO_TARGET_DIR)) { throw 'path is not absolute' }
            $explicitTargetDir = [System.IO.Path]::GetFullPath($env:CARGO_TARGET_DIR)
            $insideManagedRoot = @($gcRoots | Where-Object {
                $normalizedRoot = ([string]$_).TrimEnd('/')
                $explicitTargetDir.StartsWith($normalizedRoot + '/', [StringComparison]::Ordinal)
            }).Count -gt 0
            if (-not $insideManagedRoot) { $unscannedTargetDir = $explicitTargetDir }
        } catch { $gcRootError = "CARGO_TARGET_DIR is not a usable absolute path ($($env:CARGO_TARGET_DIR)): $($_.Exception.Message)" }
    }
    $procSnapshot = $null
    if ($IsLinux) {
        $procSnapshot = Get-LinuxProcessSnapshot
        if ($procSnapshot.Failures.Count -gt 0 -or $null -eq $procSnapshot.EffectiveUid) {
            $reason = if ($procSnapshot.Failures.Count -gt 0) { $procSnapshot.Failures -join '; ' } else { 'effective UID could not be established' }
            Write-Host "[gc] refused: Linux process census is incomplete: $reason" -ForegroundColor Red
            exit $script:ExitCodeGcUnsafe
        }
        if (-not $DiskOnly) {
            $processGc = Remove-LinuxOrphanedBuildProcesses -ProcessSnapshot $procSnapshot -Apply:$gcApply
            Write-Host "[gc] process sweep: killed $($processGc.Killed.Count); would reap $($processGc.WouldKill.Count); refused $($processGc.Refused.Count); other-user processes left untouched $($processGc.OtherUsers.Count)" -ForegroundColor Cyan
            foreach ($p in $processGc.Killed) { Write-Host "[gc] reaped PID $($p.ProcessId) ($($p.Name))" -ForegroundColor Yellow }
            foreach ($p in $processGc.WouldKill) { Write-Host "[gc] would reap PID $($p.ProcessId) ($($p.Name))" -ForegroundColor Yellow }
            foreach ($p in $processGc.Refused) { Write-Host "[gc] left PID $($p.ProcessId) ($($p.Name)): $($p.Reason)" -ForegroundColor DarkYellow }
            foreach ($p in $processGc.OtherUsers) { Write-Host "[gc] left PID $($p.ProcessId) ($($p.Name)): $($p.Reason)" -ForegroundColor DarkYellow }
            if ($processGc.SlotFailures.Count -gt 0) {
                foreach ($failure in $processGc.SlotFailures) { Write-Host "[gc] refused slot ownership: $failure" -ForegroundColor Red }
                exit $script:ExitCodeGcUnsafe
            }
            $slotGc = Get-LinuxAgedBuildSlotRefusals -ProcessSnapshot $procSnapshot
            Write-Host "[gc] aged live build slots left running: $($slotGc.Refused.Count)" -ForegroundColor Cyan
            foreach ($p in $slotGc.Refused) { Write-Host "[gc] left build-slot PID $($p.ProcessId): $($p.Reason)" -ForegroundColor DarkYellow }
        }
        $procSnapshot = Get-LinuxProcessSnapshot
        if ($procSnapshot.Failures.Count -gt 0 -or $null -eq $procSnapshot.EffectiveUid) {
            $reason = if ($procSnapshot.Failures.Count -gt 0) { $procSnapshot.Failures -join '; ' } else { 'effective UID could not be established' }
            Write-Host "[gc] refused target cleanup: Linux process census is incomplete: $reason" -ForegroundColor Red
            exit $script:ExitCodeGcUnsafe
        }
    } else {
        $procSnapshot = Get-ProcessSnapshot
        if (-not $DiskOnly) {
            Remove-OrphanedCargoProcesses -WhatIfOnly:(-not $gcApply) -Snapshot $procSnapshot
            Remove-OrphanedScanProcesses -WhatIfOnly:(-not $gcApply) -Snapshot $procSnapshot
            Remove-StaleBuildSlotHolders -WhatIfOnly:(-not $gcApply)
        }
    }

    # Worktrees first: a target dir stays `live` while its worktree is registered, so the reverse order would report the dirs this frees as untouchable.
    if ($StaleWorktreeDays -gt 0 -and $gcRoots.Count -eq 0) {
        Write-Host '[gc] refused stale worktree cleanup: no managed-target root is available for its target-directory containment check.' -ForegroundColor Red
        exit $script:ExitCodeGcUnsafe
    }
    if ($StaleWorktreeDays -gt 0) {
        $stale = @(Get-StaleWorktreeCandidates -RepoRoot $repoRoot -IdleDays $StaleWorktreeDays)
        Write-Host "[gc] $($stale.Count) worktree(s) fully committed and idle $StaleWorktreeDays+ days" -ForegroundColor Cyan
        foreach ($w in $stale) {
            if ($DiskOnly) {
                $o = Remove-WorktreeBuildOutput -Path $w.Path -Apply:$gcApply
                if ($o.Ok) { Write-Host "[gc] $(if ($gcApply) { 'freed' } else { 'would free' }) $([math]::Round($o.Freed / 1GB, 2))GB of rust/target in worktree $($w.Name) [$($w.Branch)], $($w.IdleDays)d idle" -ForegroundColor Yellow }
                else { Write-Host "[gc] skipped $($w.Name) rust/target ($($o.Refusal)): $($o.Detail)" -ForegroundColor Yellow }
                $why = Get-WorktreeRemovalRefusal -Path $w.Path
                if ($why) { Write-Host "[gc] candidate worktree $($w.Name) not removable now ($($why.Refusal)): $($why.Detail)" -ForegroundColor DarkYellow }
                else { Write-Host "[gc] candidate worktree $($w.Name) [$($w.Branch)] could go: stile worktree remove $($w.Path)" -ForegroundColor Yellow }
                continue
            }
            $busyWorktreeProcesses = if ($gcApply) { @(Get-LiveBuildProcesses -Snapshot $(if ($IsLinux) { $procSnapshot.Processes } else { $null })) } else { @() }
            $r = Remove-ManagedWorktree -RepoRoot $repoRoot -Path $w.Path -Apply:$gcApply -RepositoryId $repoId -BusyProcesses $busyWorktreeProcesses -Roots $gcRoots
            if (-not $r.Ok) {
                Write-Host "[gc] skipped $($w.Name) ($($r.Refusal)): $($r.Detail)" -ForegroundColor Yellow
                continue
            }
            $verb = if ($gcApply) { 'removed' } else { 'would remove' }
            Write-Host "[gc] $verb worktree $($w.Name) [$($w.Branch)], $($w.IdleDays)d idle -- $($r.TargetsFreedGB)GB of target dirs" -ForegroundColor Yellow
        }
    }

    if ($gcRootError) {
        $classification = @()
        Write-Host "[gc] target-directory cleanup refused: $gcRootError" -ForegroundColor Red
    } elseif ($gcRoots.Count -eq 0) {
        $classification = @()
        if ($unscannedTargetDir) {
        Write-Host "[gc] target-directory cleanup refused: CARGO_TARGET_DIR is not a target-directory child of a configured PanGloss cache root: $unscannedTargetDir" -ForegroundColor DarkYellow
        } else {
            Write-Host '[gc] no Linux managed-target roots are configured; target-directory cleanup did not run.' -ForegroundColor DarkYellow
        }
    } else {
        $classification = Get-TargetClassification -RepositoryId $repoId -Roots $gcRoots
    }
    foreach ($c in ($classification | Sort-Object Class, Path)) {
        $color = switch ($c.Class) {
            'disposable' { 'Yellow' }
            'unknown' { 'DarkGray' }
            default { 'Gray' }
        }
        Write-Host "[gc] $($c.Class): $($c.Path) ($($c.SizeGB)GB) -- $($c.Detail)" -ForegroundColor $color
    }

    $busy = @(Get-LiveBuildProcesses -Snapshot $(if ($IsLinux) { $procSnapshot.Processes } else { $null }))
    $gcResult = if ($gcRoots.Count -gt 0) {
        Invoke-TargetGc -Classification $classification -Apply:$gcApply -BusyProcesses $busy -Roots $gcRoots
    } else {
        [PSCustomObject]@{
            Disposable = @(); Deleted = @(); SkippedDirs = @(); BytesFreed = [long]0; BytesWouldFree = [long]0
            Skipped = $true; SkipReason = 'no configured managed-target roots'
        }
    }
    $plural = if ($gcResult.Disposable.Count -eq 1) { 'y' } else { 'ies' }
    if (-not $gcApply) {
        Write-Host "[gc] would free $($gcResult.BytesWouldFree) file bytes from $($gcResult.Disposable.Count) disposable director$plural; nothing deleted." -ForegroundColor Cyan
    } elseif ($gcResult.Skipped) {
        Write-Host "[gc] $($gcResult.SkipReason) ($($gcResult.Disposable.Count) disposable director$plural found)" -ForegroundColor Red
    } else {
        Write-Host "[gc] removed $($gcResult.Deleted.Count) director$plural; freed $($gcResult.BytesFreed) file bytes." -ForegroundColor Yellow
    }
    foreach ($skipped in @($gcResult.SkippedDirs)) {
        Write-Host "[gc] left target directory $($skipped.Path): $($skipped.Reason)" -ForegroundColor DarkYellow
    }
    if ($gcRootError -or $unscannedTargetDir) { exit $script:ExitCodeGcUnsafe }
    exit 0
}

# `run` builds its own, much simpler launch command below rather than falling through this cargo-invocation-shaping block.
if ($Mode -ne 'run') {

# build / test / corpus-test / release all run cargo from here.
$useNextest = ($Mode -in @('quick', 'test', 'corpus-test', 'conformance-test')) -and (-not $NoNextest) -and (Get-Command cargo-nextest -ErrorAction SilentlyContinue)
if (($Mode -in @('quick', 'test', 'corpus-test', 'conformance-test')) -and -not $useNextest) {
    if ($NoNextest) { Write-Host '[pg] -NoNextest: running plain `cargo test`.' -ForegroundColor DarkGray }
    else { Write-Host '[pg] cargo-nextest is not installed; falling back to plain `cargo test` (slower, no per-test timeout). Install: see "Testing" in rust/README.md.' -ForegroundColor Yellow }
}

$cargoArgs = @()
$ciLintArgs = $null
# A test file absorbed into a consolidated harness is still addressable by its own stem, in every mode.
$harnessModule = $null
if ($TestTarget -and $Package) {
    $absorbed = Resolve-HarnessTestTarget -TestsDir (Join-Path $rustRoot "crates\$Package\tests") -TestTarget $TestTarget
    if ($absorbed) {
        Write-Host "[pg] -TestTarget $TestTarget lives in harness '$($absorbed.Target)'; running only its '$($absorbed.Module)::' tests." -ForegroundColor DarkGray
        $TestTarget = $absorbed.Target
        $harnessModule = $absorbed.Module
    }
}
$doctestPackages = @()
$doctestScoped = $false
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
        exit 0
    } elseif ($affScope) {
        Write-Host "[pg] -Affected: changed $($affScope.Changed -join ', '); testing $($affScope.Closure.Count) crate(s) via rdeps." -ForegroundColor Cyan
        if ($useNextest) {
            $ExtraArgs = @($ExtraArgs) + @('-E', (($affScope.Changed | ForEach-Object { "rdeps($_)" }) -join ' | '))
            $doctestScoped = $true
            $doctestPackages = @($wsPackages | Where-Object { $affScope.Closure -contains $_.Name -and $_.HasDoctests } | ForEach-Object { $_.Name })
        } else {
            Write-Host '[pg] -Affected needs nextest; running the full suite.' -ForegroundColor Yellow
        }
    }
}
if ($Mode -in @('quick', 'test', 'corpus-test', 'conformance-test')) {
    $testInvocation = Get-CargoTestInvocation -Mode $Mode -UseNextest:$useNextest -DebugProfile:$DebugProfile `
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
            $cargoArgs = @(Get-ClippyInvocation -Package $Package -DebugProfile:$DebugProfile -TestTarget $TestTarget -ExtraArgs $ExtraArgs)
            # CI's lint job runs a second clippy over the foma/cascade/screen crates with their features; an un-narrowed check runs it too.
            if (-not $Package -and -not $TestTarget -and -not $ExtraArgs) { $ciLintArgs = @(Get-CiFeatureClippyInvocation -DebugProfile:$DebugProfile) }
        }
        'build' {
            $cargoArgs += 'build'
            if ($TestOptBuild) { $cargoArgs += @('--profile', $script:TestOptProfile) } elseif (-not $DebugProfile) { $cargoArgs += '--release' }
            if ($ReleaseFeatures) { $cargoArgs += @('--features', 'foma-tools') }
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
        if ($Package) { $cargoArgs += @('-p', $Package) }
        if ($TestTarget) { $cargoArgs += @('--test', $TestTarget) }
        if ($ExtraArgs) { $cargoArgs += $ExtraArgs }
    }
}

# Every other compile mode runs the same clippy first, so a tree CI's clippy job would refuse stops here.
$lintArgs = $null
# A build's lint verdict does not depend on its output profile, so it lints where check and test already built the dependencies.
$lintProfile = if ($Mode -eq 'build') { (Get-PgTestProfile -Mode 'check' -IsLinuxHost ([bool]$IsLinux) -InCi $inCi -DebugProfile ([bool]$DebugProfile) -Override "$env:PANGLOSS_TEST_PROFILE").Profile } else { '' }
if ($Mode -in @('quick', 'build', 'test', 'corpus-test', 'conformance-test', 'release') -and -not $HygieneBootstrap) {
    $lintArgs = @(Get-ClippyInvocation -Package $Package -DebugProfile:$DebugProfile -ProfileName $lintProfile -ExtraArgs @((Split-CargoFeatureArgs -ExtraArgs $ExtraArgs).CargoArgs))
}

} # end: if ($Mode -ne 'run')

if ($Mode -eq 'corpus-test') { $env:PANGLOSS_CORPUS_REQUIRED = '1' }

# 'test'/'corpus-test' claim 'all' HERE, not as a library default, so the claim is visible and printed.
if ($Mode -in @('quick', 'test', 'corpus-test', 'conformance-test')) {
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

if ($Mode -ne 'run' -and -not $runnerLabel) {
    $runnerLabel = if ($useNextest) { 'nextest' } elseif ($Mode -eq 'lock-refresh') { 'cargo update --workspace --offline' } elseif ($Mode -eq 'check') { 'cargo clippy' } elseif ($Mode -eq 'build' -or $Mode -eq 'release') { 'cargo build' } elseif ($Mode -eq 'doc') { 'rustdoc' } else { 'cargo test' }
}

# A clean clippy run recorded for this exact content and command (any worktree, this user) makes the lint gate redundant.
$lintGate = $null
if ($lintArgs -and $Mode -ne 'check' -and $gateKey) {
    $lintGate = Get-GateId -Gate clippy -Detail ($lintArgs -join ' ')
    if (Test-GateVerdict -ContentKey $gateKey -GateId $lintGate) {
        Write-Host "[pg] lint gate: skipped -- an identical tree and command already passed clippy ($($gateKey.Substring(0, 12)); PANGLOSS_LINT_CACHE=off to force)" -ForegroundColor Green
        $lintArgs = $null
        $lintGate = $null
    }
}

# Fresh tree: the clippy and compile-only steps would compile nothing, so skip admission, the build slot and both steps.
$freshTree = $false
if ($warmHit) {
    $freshTree = $true
    $lintArgs = $null
} elseif ($IsLinux -and -not $inCi -and $Mode -in @('check', 'quick', 'test') -and -not $HygieneBootstrap -and (Get-Command stile -ErrorAction SilentlyContinue)) {
    $probeCommands = if ($Mode -eq 'check') { if ($ciLintArgs) { @(,$cargoArgs; ,$ciLintArgs) } else { @(,$cargoArgs) } } elseif ($lintArgs) { @(,$lintArgs; ,@(Get-CompileOnlyArgs -CargoArgs $cargoArgs)) } else { @(,@(Get-CompileOnlyArgs -CargoArgs $cargoArgs)) }
    $freshTree = Test-FreshBuildTree -Commands $probeCommands -WorkingDirectory $rustRoot
    if ($freshTree) { $lintArgs = $null; Save-PgWarmStamp -ExitCodes @(0) }
}
# `run` still takes a slot, but its own pool; -Heavy opts a build-sized probe back into the build pool.
# docs/research/build-resource-governance.md
$slotPool = if ($Mode -eq 'run' -and -not $Heavy) { 'run' } else { 'build' }
$slotLimit = if ($slotPool -eq 'run') { $runSlots } else { $MaxConcurrent }
$script:CurrentPgMode = $Mode
# Heavy modes re-run themselves under `stile run` before taking a slot, after every refusal above so a refused run never waits.
if (-not $freshTree -and ($Mode -in @('check', 'quick', 'build', 'test', 'corpus-test', 'conformance-test', 'release', 'doc') -or ($Mode -eq 'run' -and $Heavy))) {
    $wrapped = Invoke-PgUnderStileRun -Bound $PSBoundParameters -Mode $Mode -Class $Class
    if ($null -ne $wrapped) { exit $wrapped }
}
if ($freshTree) { $slotPool = 'run'; $slotLimit = $runSlots }
$slotClock = [Diagnostics.Stopwatch]::StartNew()
$sem = if ($freshTree -and $Mode -eq 'check') { $null } else { Enter-ResourceSlot -Pool $slotPool -MaxConcurrent $slotLimit -TimeoutSeconds $BuildSlotTimeoutSeconds }
$script:PgSlotSeconds = [Math]::Round($slotClock.Elapsed.TotalSeconds, 1)
if (-not $sem -and -not ($freshTree -and $Mode -eq 'check')) {
    Write-Host "[pg] timed out after ${BuildSlotTimeoutSeconds}s waiting for a $slotPool slot (max $slotLimit concurrent across all worktrees) -- another worktree is holding them all." -ForegroundColor Red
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
    # Only a compiling run needs it, and the slot is held so no other run of this worktree is mid-compile.
    if (-not $freshTree -and $testProfileChoice.Local -and $Mode -in $script:LocalProfileModes) {
        $minFree = 30.0
        if ($env:PANGLOSS_INCREMENTAL_MIN_FREE_GB) {
            $parsedFree = 0.0
            if ([double]::TryParse($env:PANGLOSS_INCREMENTAL_MIN_FREE_GB, [ref]$parsedFree)) { $minFree = $parsedFree }
            else { Write-Host "[pg] PANGLOSS_INCREMENTAL_MIN_FREE_GB='$($env:PANGLOSS_INCREMENTAL_MIN_FREE_GB)' is not a number; using 30" -ForegroundColor Yellow }
        }
        $incrTarget = if ($targetDir) { $targetDir } else { Join-Path $rustRoot 'target' }
        $null = Invoke-IncrementalDiskGuard -TargetDir $incrTarget -FreeGB (Get-FreeSpaceGB -Path $(if (Test-Path $incrTarget) { $incrTarget } else { $rustRoot })) -MinFreeGB $minFree
    }
    $lintCode = 0
    if ($lintArgs) {
        Write-Host "[pg] lint gate: cargo $($lintArgs -join ' ')" -ForegroundColor Cyan
        $lintInvoke = @{ Exe = 'cargo'; CmdArgs = $lintArgs; WorkingDirectory = $rustRoot; Priority = $Priority }
        if ($null -ne $linuxHostProof) { $lintInvoke['HostCgroupProof'] = $linuxHostProof }
        $lintCode = Invoke-ManagedProcess @lintInvoke
        if ($lintCode -eq 0 -and $lintGate) { Save-GateVerdict -GateId $lintGate }
    }
    # No compile-only step follows on a fresh tree, so the lint gate is all the build there is; the runner below is the test half.
    if ($Mode -in @('quick', 'test', 'conformance-test') -and $freshTree -and -not $CompileOnly) { $script:PgBuildMark = $script:PgTryClock.Elapsed.TotalSeconds }
    if ($lintCode -ne 0) {
        Write-Host "[pg] lint gate FAILED (cargo exit $lintCode): fix the clippy errors above before $Mode runs. It is the same command CI's clippy job runs." -ForegroundColor Red
        $code = $script:ExitCodeLint
    } elseif ($freshTree -and $Mode -eq 'check') {
        $code = 0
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
        if ($null -ne $linuxHostProof) { $invokeArgs['HostCgroupProof'] = $linuxHostProof }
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
            if ($null -ne $linuxHostProof) { $invokeArgs['HostCgroupProof'] = $linuxHostProof }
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
        if ($null -ne $linuxHostProof) { $invokeArgs['HostCgroupProof'] = $linuxHostProof }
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
        if ($null -ne $linuxHostProof) { $invokeArgs['HostCgroupProof'] = $linuxHostProof }
        if ($Mode -in @('quick', 'test', 'conformance-test') -and (-not $freshTree -or $CompileOnly)) {
            # Tests run in the run pool: a long test run is test-thread CPU and must not pin a build slot.
            $compileInvoke = $invokeArgs.Clone()
            $compileInvoke['CmdArgs'] = @(Get-CompileOnlyArgs -CargoArgs $cargoArgs)
            Write-Host "[pg] cargo $($compileInvoke.CmdArgs -join ' ')  (compile only; the build slot is released before the tests run)" -ForegroundColor Cyan
            $code = Invoke-ManagedProcess @compileInvoke
            $script:PgBuildMark = $script:PgTryClock.Elapsed.TotalSeconds
            if ($code -eq 0 -and $CompileOnly) {
                Write-Host '[pg] -CompileOnly: compiled; nothing was run.' -ForegroundColor Green
            } elseif ($code -eq 0) {
                Save-PgWarmStamp -ExitCodes @($lintCode, $code)
                Exit-ResourceSlot -Slot $sem
                $sem = Enter-ResourceSlot -Pool 'run' -MaxConcurrent $runSlots -TimeoutSeconds $BuildSlotTimeoutSeconds
                if (-not $sem) {
                    Write-Host "[pg] compiled, but timed out after ${BuildSlotTimeoutSeconds}s waiting for a run slot (max $runSlots concurrent across all worktrees); the tests did not run. Rerun: nothing recompiles." -ForegroundColor Red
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
                    }
                }
            }
        } else {
            $enterBlocked = $false
            if ($Mode -in @('quick', 'test', 'conformance-test')) {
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
        if ($Mode -eq 'check' -and $code -eq 0 -and $ciLintArgs) {
            $ciLintClock = [Diagnostics.Stopwatch]::StartNew()
            Write-Host "[pg] CI feature-set lint (rust-gates.yml's second clippy): cargo $($ciLintArgs -join ' ')" -ForegroundColor Cyan
            $ciLintInvoke = $invokeArgs.Clone()
            $ciLintInvoke['CmdArgs'] = $ciLintArgs
            $code = Invoke-ManagedProcess @ciLintInvoke
            Write-Host "[pg] CI feature-set lint: $([math]::Round($ciLintClock.Elapsed.TotalSeconds, 1))s, exit $code" -ForegroundColor $(if ($code -eq 0) { 'Green' } else { 'Red' })
            if ($code -ne 0) { $code = $script:ExitCodeLint }
        }
        if ($Mode -eq 'check' -and -not $freshTree) { Save-PgWarmStamp -ExitCodes @($lintCode, $code) }
        # nextest does not run doctests; without this step they would silently stop being tested.
        if ($code -eq 0 -and $useNextest -and $Mode -eq 'test' -and -not $TestTarget -and -not $CompileOnly) {
            $skipDoc = $false
            if ($doctestScoped -and $doctestPackages.Count -eq 0) { $skipDoc = $true }
            $docArgs = $null
            if (-not $skipDoc -and $Package -and $Filter -and -not $doctestScoped -and (Test-DoctestsCannotMatch -Filter $Filter -CrateDir (Join-Path $rustRoot "crates/$Package"))) {
                $skipDoc = $true
                Write-Host "[pg] doctests skipped: '$Filter' appears in no file of $Package, so no doctest name can match (PANGLOSS_DOCTEST_SKIP=off runs them)." -ForegroundColor DarkGray
            }
            if (-not $skipDoc) {
                $docWs = @(Get-WorkspacePackages -RustRoot $rustRoot -RepoRoot $repoRoot)
                $docArgs = Get-DoctestInvocation -DebugProfile:$DebugProfile -TestThreads $TestThreads `
                    -Package $Package -Packages $doctestPackages -Filter $Filter -FailFast:$FailFast -ExtraArgs $ExtraArgs -WorkspacePackages $docWs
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
            Write-Host "[pg] test processes wrote $(Format-PgBytes $writes.Total) to disk" -ForegroundColor DarkGray
            if ($writes.Total -gt $script:PgDiskWriteWarnBytes) {
                Write-Host "[pg] WARNING: that is over $(Format-PgBytes $script:PgDiskWriteWarnBytes). Largest: $(($writes.Top | ForEach-Object { "$($_.Test) $(Format-PgBytes $_.Bytes)" }) -join '; ')" -ForegroundColor Yellow
            }
        }
    }
    $code = Resolve-PgTestExitCode -Code $code -CapState $capState -Writes $writes -Strict ($env:PANGLOSS_TEST_DISK_STRICT -eq '1')
    Remove-PgRunTempRoot -Root $runTempRoot -PreviousTmpDir $previousTmpDir
    if ($HygieneBootstrap) { $env:PANGLOSS_HYGIENE_BUILD_FINGERPRINT = $hygienePreviousStamp }
    Exit-ResourceSlot -Slot $sem
    # Post-run disk check: preflight runs BEFORE cargo and cannot see space consumed during the build itself.
    $freeAfter = if ($targetDir) { Get-FreeSpaceGB $targetDir } else { $null }
    if ($null -ne $freeAfter -and $freeAfter -lt 15) {
        Write-Host "[pg] WARNING: only ${freeAfter}GB free on the target drive after this run." -ForegroundColor Red
        Write-Host '[pg] Recover with: pg.ps1 -Mode gc (dry run, then -Apply). It only removes target dirs this repository owns and never touches an unmarked, other-repo, or still-live one.' -ForegroundColor Yellow
        Write-Host '[pg] If that frees little, the space is likely a LOCAL rust/target from a bare-cargo run, which sits on the system drive because it bypassed target-dir redirection.' -ForegroundColor Yellow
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
        $pkgGlob = if ($Package) { $Package } else { '*' }
        $testsDir = Join-Path $rustRoot (Join-Path 'crates' (Join-Path $pkgGlob 'tests'))
        $targets = @(Get-ChildItem -Path $testsDir -Filter '*.rs' -File -ErrorAction SilentlyContinue |
            ForEach-Object { [IO.Path]::GetFileNameWithoutExtension($_.Name) })
    } catch { $targets = @() }

    foreach ($line in (Get-FilterZeroMatchHint -Filter $Filter -TestTargets $targets)) {
        Write-Host $line.Text -ForegroundColor $line.Color
    }
}

if ($Mode -eq 'release' -and $code -eq 0 -and $targetDir) {
    # A failed build has no deliverable to export, so this runs only after cargo itself reports success.
    $version = Get-WorkspaceVersion -RustRoot $rustRoot
    if (-not $version) {
        Write-Host '[pg] release: could not read the workspace version from rust/Cargo.toml -- the binary is NOT exported and stays only in the target dir, which gc may reclaim.' -ForegroundColor Red
        $code = $script:ExitCodeReleaseArtifactNotExported
    } else {
        $export = Export-ReleaseArtifact -TargetDir $targetDir -RepoRoot $repoRoot -Version $version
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

Save-PgRunReceipt -ExitCode $code
exit $code

