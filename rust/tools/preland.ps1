<#
  .DESCRIPTION
  The pre-land check: the CI failures a local `-Mode check` cannot see, in a few minutes on a warm
  build. Run through `pg.ps1 -Mode preland`; required before landing on main.

  The default is light: it runs what CI cannot run for you, and leaves the heavy gates that the merge queue
  (`merge_group` Rust CI) reruns on every PR to CI. Six prelands at once once took 30-80 minutes mostly
  waiting for build slots (#715). `-Full` adds those heavy gates back, path-gated as before.

  Order: tool-tests start first and run beside the rest; then fmt, clippy, ci-doc-gate, source-guards,
  stats-manifest, motif-contract, wasm-api, wasm-size, pg-cli-gates, conformance-fixtures-gate, wordmaker-parity
  (CI runs it only at release), conformance, and last focused-tests (the crates the diff touches).
  Queue-owned and so skipped by default, run by -Full: pg-cli-gates, stats-manifest, and conformance for any
  trigger but an analysis crate. The step-to-CI map is in docs/preland.md.

  A fmt failure stops every step that compiles. A step that passed on the same clean HEAD, base commit, scripts and
  options within 24 h is reused, not rerun (-Force reruns; killed, timed-out and skipped steps never are). A killed or
  memory-refused step is KILLED, not FAIL, and the run exits 137 (#1570 for the .NET check made before any step).
  focused-tests, the longest default step, does not start once a step has failed or timed out: its row reads
  `NOT RUN  focused-tests  NOT RUN: <step> failed` and the run exits non-zero. Tool tests still running at that
  point are not waited for. -KeepGoing runs everything anyway (a failed clippy then no longer stops the builds),
  for one run that reports every failure.

  Checks, each named in the summary with its duration, or SKIPPED with the reason:
    clippy        `pg.ps1 -Mode check` (rustfmt, comment hygiene, both of CI's clippy runs). Always.
    ci-doc-gate   rust/tools/ci-doc-gate.sh, the script CI's lint job runs (comment hygiene, rustdoc, stderr ratchet,
                  oversized files, service types). Always. Here it builds in the local test profile through sccache; that
                  profile has debug_assertions off where CI's dev build has them on, so an item under
                  cfg(debug_assertions) is documented in CI only.
    source-guards the complete pg-cli source_guards Cargo target, also discovered by CI. Always.
    focused-tests `pg.ps1 -Mode test --package=<crate>...` for each workspace crate the diff touches, except
                  the FST crates (pg-foma*, queue-owned: their cascade fuzz tests are the CI critical path).
                  Not run when the diff is only docs, tools or workflows.
    stats-manifest real CLI import/batch/facts round trips and stats replay. -Full only (CI's nextest runs it).
    tool-tests    rust/tools/tests/*.tests.ps1, in parallel, as CI's Windows job runs them (CI runs all of
                  them on every PR). Only when the diff touches a path they read (rust/tools/, .github/,
                  the root docs they check, crate manifests and tests/ trees; PrelandToolTestRoots), and
                  the slow release-*.tests.ps1 scripts only when release.ps1, a release test or the shared
                  harness changed. -All or an unresolvable base runs every script. Overlaps the cargo checks.
    conformance   the C# Machine driver over conformance with a freshly built `pangloss` as
                  its adapter, filtered by known-conformance-divergences.txt exactly as
                  run-conformance.sh does in the `build + test` job of Rust CI. `pangloss` is built with the
                  pg-test-opt profile check and test share. Path-gated. By default it runs when the diff
                  touches an analysis crate (PrelandAnalysisCrates: parser, rules, grammar, feature
                  structures, shape, fst, analyzer, cost) because an analysis or work-counter change moves what it
                  grades; -Full widens the triggers to pg-cli, docs/formats and the shared build inputs.
    motif-contract pg-cli's motif_contract with pg-cli/foma-tools, when pg-cli or pg-service changed (or a forced run) and
                  pg-cli-gates does not run. focused-tests builds pg-cli without foma-tools, where that test compiles out
                  and passes, so CI's FST job failed on a contract change that preland passed (#1346).
    wasm-api      builds pg-wasm for wasm32-unknown-unknown, runs wasm-bindgen into a temp dir, and checks
                  the generated JS/.d.ts signatures with rust/tools/check-wasm-api.js when rust/crates/pg-wasm/
                  or rust/tools/check-wasm-api.js changed (or a forced run). Fails loudly with an install hint
                  when wasm32-unknown-unknown, wasm-bindgen or node is missing (#1353).
    wasm-size     builds pg-wasm for wasm32-unknown-unknown (--release) and runs rust/tools/wasm-size-budget.sh
                  check (wasm-bindgen, wasm-opt -O1, f4-wasm-smoke.js, brotli size budget) when any crate in
                  pg-wasm's non-optional wasm32 dependency closure or the wasm packaging/size-budget scripts change
                  (or a forced run). A changed .rs test file (pg-service's engine-test-files.txt) does not count. Fails loudly with
                  an install hint when any tool is missing (#1421).
    pg-cli-gates  the package set of CI's `FST nextest (ci profile)` and its doctests: pg-foma,
                  pg-cascade-gates, pg-cli, pg-service, pg-ffi and pg-wasm with `--features pg-cli/foma-tools,pg-ffi/screen,pg-wasm/screen`, nextest
                  `ci` profile, pg-test-opt, --locked, conformance scope all (#351). Path-gated on the
                  union of those four crates' closures (`cargo metadata`, optional deps included), the
                  non-crate inputs pg-cli tests read, and the shared build inputs. The pg-foma*
                  suites inside it run only when the closure of the three pg-foma* crates, those inputs or the shared
                  inputs changed; otherwise pg-cli alone runs (one `[preland] cascade/screen suites` line says which).
    conformance-fixtures-gate  pg-parse's conformance_fixtures_gate (graduation duplicates, reference-defect
                  rows, the known-divergence list). Runs even in the light default when
                  the diff touches conformance.commit, conformance-staging/, docs/divergences/,
                  rust/tools/known-conformance-divergences.txt, or oracle-conformance-known-divergences.json (#796).

  Gating diffs the working tree (plus untracked files) against merge-base(HEAD, -Base). If the base
  cannot be resolved every check runs and the summary says why. -All runs every check regardless (it
  implies -Full).

  Usage:
    rust\tools\pg.ps1 -Mode preland
    rust\tools\pg.ps1 -Mode preland -Full
    rust\tools\pg.ps1 -Mode preland -KeepGoing
    rust\tools\pg.ps1 -Mode preland -Base origin/main -All
    pwsh rust/tools/preland.ps1 -Plan    # print each check's gate decision and the pg.ps1 args, run nothing

  Exit codes: 0 every check that ran passed; $script:ExitCodePrelandFailed (42) otherwise,
  including a check that could not run (missing driver, unmatched pin, unresolvable binary);
  $script:ExitCodePrelandTimeout (43) when a build-slot or admission wait timed out and nothing failed.
  A NOT RUN step never changes which of the two applies.
  The first step is `cargo fmt --all -- --check`, the CI command (pg.ps1 -Mode check applies rustfmt instead).
#>
[CmdletBinding()]
param(
    [string]$Base = 'origin/main',
    [switch]$Full,
    [switch]$All,
    [switch]$Plan,
    [switch]$KeepGoing,
    # Rerun every step: reuse nothing that passed earlier on this tree.
    [switch]$Force,
    [ValidateRange(0, 12)][int]$Jobs = 0,
    [ValidateRange(1, 32)][int]$ToolTestThrottle = 8
)

. "$PSScriptRoot\_common.ps1"
. "$PSScriptRoot\_preland-receipt.ps1"

function Test-PrelandPathTrigger {
    <#
      .DESCRIPTION
      Pure: returns the first changed path matching a trigger root, or $null. A root ending in `/`
      matches a whole directory; any other root matches that exact path (e.g. the `machine` gitlink).
    #>
    param([string[]]$ChangedPaths, [string[]]$Roots)
    foreach ($path in $ChangedPaths) {
        foreach ($root in $Roots) {
            if ($root.EndsWith('/')) {
                if ($path.StartsWith($root, [StringComparison]::Ordinal)) { return $path }
            } elseif ($path -eq $root) {
                return $path
            }
        }
    }
    return $null
}

function Get-PrelandGateDecision {
    <#
      .DESCRIPTION
      Pure: decides whether one path-gated check runs. Returns Run and Reason; the reason names the
      triggering path, the forcing condition, or why it skipped.
    #>
    param([string[]]$ChangedPaths, [string[]]$Roots, [string]$ForceReason = '', [string]$RootsLabel = '')
    if ($ForceReason) { return [PSCustomObject]@{ Run = $true; Reason = $ForceReason } }
    $hit = Test-PrelandPathTrigger -ChangedPaths $ChangedPaths -Roots $Roots
    if ($hit) { return [PSCustomObject]@{ Run = $true; Reason = "changed: $hit" } }
    $watched = if ($RootsLabel) { $RootsLabel } else { $Roots -join ', ' }
    return [PSCustomObject]@{ Run = $false; Reason = "no changed path under: $watched" }
}

function Get-WorkspaceCrateClosure {
    <#
      .DESCRIPTION
      Repo-relative directories (`rust/crates/x/`) of $Package and every path dependency it can
      observe: its own normal, dev and build dependencies, then normal and build dependencies
      transitively. Throws when `cargo metadata` cannot answer.
    #>
    param([Parameter(Mandatory)][string]$RustRoot, [Parameter(Mandatory)][string]$RepoRoot, [Parameter(Mandatory)][string]$Package)
    $json = & cargo metadata --no-deps --offline --format-version 1 --manifest-path (Join-Path $RustRoot 'Cargo.toml') 2>$null
    if ($LASTEXITCODE -ne 0 -or -not $json) { throw "cargo metadata failed (exit $LASTEXITCODE)" }
    $meta = ($json -join "`n") | ConvertFrom-Json
    $byName = @{}
    foreach ($p in $meta.packages) { $byName[$p.name] = $p }
    if (-not $byName.ContainsKey($Package)) { throw "package $Package is not a workspace member" }
    $repoFull = [System.IO.Path]::GetFullPath($RepoRoot).TrimEnd('\', '/')
    $toRelative = {
        param([string]$dir)
        $full = [System.IO.Path]::GetFullPath($dir).TrimEnd('\', '/')
        if (-not $full.StartsWith($repoFull, [StringComparison]::OrdinalIgnoreCase)) { return $null }
        return ($full.Substring($repoFull.Length).TrimStart('\', '/') -replace '\\', '/') + '/'
    }
    $dirs = [System.Collections.Generic.HashSet[string]]::new()
    $seen = [System.Collections.Generic.HashSet[string]]::new()
    $queue = [System.Collections.Generic.Queue[object]]::new()
    $queue.Enqueue([PSCustomObject]@{ Name = $Package; Root = $true })
    while ($queue.Count -gt 0) {
        $item = $queue.Dequeue()
        if (-not $seen.Add($item.Name)) { continue }
        $pkg = $byName[$item.Name]
        if (-not $pkg) { continue }
        $rel = & $toRelative (Split-Path -Parent $pkg.manifest_path)
        if ($rel) { $null = $dirs.Add($rel) }
        foreach ($dep in $pkg.dependencies) {
            if (-not $dep.path) { continue }
            if ($dep.kind -eq 'dev' -and -not $item.Root) { continue }
            $depRel = & $toRelative $dep.path
            if ($depRel) { $null = $dirs.Add($depRel) }
            $queue.Enqueue([PSCustomObject]@{ Name = $dep.name; Root = $false })
        }
    }
    return @($dirs | Sort-Object)
}

# Mirrors the fst-build archive and fst-shard jobs in rust-gates.yml (`--package=x`: pg.ps1 binds -p and --package to its own -Package); pg.ps1 adds --locked, pg-test-opt, the doctests and the conformance scope.
$script:PgCliGatePackages = @('pg-foma', 'pg-cascade-gates', 'pg-cli', 'pg-service', 'pg-ffi', 'pg-wasm')
$script:PgCliGateArgs = @('-Mode', 'test') + @($script:PgCliGatePackages | ForEach-Object { "--package=$_" }) + @('--features', 'pg-cli/foma-tools,pg-ffi/screen,pg-wasm/screen', '--profile', 'ci')
# Files pg-cli's tests read from outside the crate closure.
$script:PgCliGateInputs = @('samples/data/', 'conformance-staging/underdefined/', 'docs/divergences/', 'docs/formats/', 'rust/tools/fixtures/', 'rust/.config/nextest.toml')

# The cascade/screen suites (pg-foma*) are most of pg-cli-gates' time; they run only when their own closure or inputs changed.
$script:PgCliGateCascadePackages = @('pg-foma', 'pg-cascade-gates')
function Get-PgCliGateArgs {
    <# .DESCRIPTION Pure: the pg-cli-gates pg.ps1 arguments; the pg-foma* packages are dropped unless $Cascade. #>
    param([bool]$Cascade)
    if ($Cascade) { return $script:PgCliGateArgs }
    @('-Mode', 'test', '--package=pg-cli', '--features', 'pg-cli/foma-tools', '--profile', 'ci')
}

# motif_contract compiles out without pg-cli/foma-tools, which focused-tests omits, so it passed here and failed in CI (#1346). pg-keyboard feeds the embedded layout list in --describe.
$script:PrelandMotifContractRoots = @('rust/crates/pg-cli/', 'rust/crates/pg-keyboard/', 'rust/crates/pg-service/')
$script:PrelandMotifContractArgs = @('-Mode', 'test', '-Package', 'pg-cli', '-TestTarget', 'motif_contract', '--features', 'pg-cli/foma-tools')
function Get-PrelandMotifContractGate {
    <# .DESCRIPTION Pure: whether motif_contract runs. -pg-cli-gates already includes it when it runs, so it then does not run twice. #>
    param([string[]]$ChangedPaths, [string]$ForceReason = '', [bool]$PgCliGatesRun = $false)
    if ($PgCliGatesRun) { return [PSCustomObject]@{ Run = $false; Reason = 'covered by pg-cli-gates (pg-cli with foma-tools runs motif_contract)' } }
    return Get-PrelandGateDecision -ChangedPaths $ChangedPaths -Roots $script:PrelandMotifContractRoots -ForceReason $ForceReason
}

# A changed pg-wasm #[wasm_bindgen] signature compiles on the host target and passes native tests, so preland builds wasm32 and runs check-wasm-api.js when pg-wasm or its API checker changes (#1353).
$script:PrelandWasmApiRoots = @('rust/crates/pg-wasm/', 'rust/tools/check-wasm-api.js')
$script:PrelandWasmApiBuildArgs = @('-Mode', 'build', '-Package', 'pg-wasm', '-DebugProfile', '--target', 'wasm32-unknown-unknown')
function Get-PrelandWasmApiGate {
    <# .DESCRIPTION Pure: whether wasm-api runs. #>
    param([string[]]$ChangedPaths, [string]$ForceReason = '')
    return Get-PrelandGateDecision -ChangedPaths $ChangedPaths -Roots $script:PrelandWasmApiRoots -ForceReason $ForceReason
}

# Crates in pg-wasm's non-optional wasm32 closure plus wasm packaging/size scripts; checked against cargo metadata in preland.tests.ps1 (#1421).
$script:PrelandWasmSizeRoots = @(
    'rust/crates/pg-analyzer/',
    'rust/crates/pg-cascade/',
    'rust/crates/pg-cost/',
    'rust/crates/pg-featstruct/',
    'rust/crates/pg-fst/',
    'rust/crates/pg-grammar/',
    'rust/crates/pg-grammar-model/',
    'rust/crates/pg-health/',
    'rust/crates/pg-lexicon/',
    'rust/crates/pg-load/',
    'rust/crates/pg-pack/',
    'rust/crates/pg-parse/',
    'rust/crates/pg-rules/',
    'rust/crates/pg-service/',
    'rust/crates/pg-shape/',
    'rust/crates/pg-snapshot/',
    'rust/crates/pg-wasm/',
    'rust/tools/wasm-package.sh',
    'rust/tools/wasm-size-budget.sh',
    'rust/tools/wasm-size-budget.js',
    'rust/tools/wasm-size-budget.json',
    'rust/tools/f4-wasm-smoke.js',
    'rust/tools/fixtures/supplied-lexicon-binding.json',
    'rust/tools/fixtures/wasm-session/',
    'rust/tools/wasm-session-smoke.js',
    'rust/Cargo.toml',
    'rust/Cargo.lock',
    'rust/rust-toolchain.toml'
)
$script:PrelandWasmSizeBuildArgs = @('-Mode', 'build', '-Package', 'pg-wasm', '--target', 'wasm32-unknown-unknown')
function Test-EngineTestFile {
    <# .DESCRIPTION Whether a repository path is test code by pg-service's engine-test-files.txt, the rule build.rs applies. #>
    param([string]$Path, [string]$RulesPath = (Join-Path $PSScriptRoot '../crates/pg-service/engine-test-files.txt'))
    if ($Path -cnotmatch '^rust/crates/[^/]+/(?<inside>.+)$') { return $false }
    $parts = @($Matches.inside -split '/')
    $name = $parts[-1]
    $dirs = @($parts | Select-Object -SkipLast 1)
    $inSrc = $dirs.Count -gt 0 -and $dirs[0] -ceq 'src' -and $name.EndsWith('.rs', [StringComparison]::Ordinal)
    # No rule file, nothing is known to be a test file.
    if (-not (Test-Path -LiteralPath $RulesPath -PathType Leaf)) { return $false }
    foreach ($line in Get-Content -LiteralPath $RulesPath) {
        $kind, $value = $line -split ' ', 2
        $hit = switch -CaseSensitive ($kind) {
            'crate-dir' { $dirs.Count -gt 0 -and $dirs[0] -ceq $value }
            'src-dir' { $inSrc -and @($dirs | Select-Object -Skip 1) -ccontains $value }
            'src-name' { $inSrc -and $name -ceq $value }
            'src-suffix' { $inSrc -and $name.EndsWith($value, [StringComparison]::Ordinal) }
            default { $false }
        }
        if ($hit) { return $true }
    }
    return $false
}
function Get-PrelandWasmSizeGate {
    <# .DESCRIPTION Pure: whether wasm-size runs. A changed .rs test file does not count; data under tests/ does, since the smoke scripts read it. #>
    param([string[]]$ChangedPaths, [string]$ForceReason = '')
    $product = @($ChangedPaths | Where-Object { -not ($_.EndsWith('.rs', [StringComparison]::Ordinal) -and (Test-EngineTestFile -Path $_)) })
    return Get-PrelandGateDecision -ChangedPaths $product -Roots $script:PrelandWasmSizeRoots -ForceReason $ForceReason `
        -RootsLabel 'the pg-wasm dependency closure, wasm size/package scripts, or workspace build inputs'
}

# FST crates: the merge queue's FST job owns their tests (cascade fuzz is most of its 950 s); -Full's pg-cli-gates runs them.
$script:PrelandQueueOwnedCrates = @('pg-foma', 'pg-cascade-gates')
# Crates whose change moves analyses or work counters, which only the conformance gate grades.
$script:PrelandAnalysisCrates = @('pg-parse', 'pg-rules', 'pg-grammar', 'pg-grammar-model', 'pg-featstruct', 'pg-shape', 'pg-fst', 'pg-analyzer', 'pg-cost')
# Non-crate inputs of the conformance gate that are cheap to trigger on in the default run.
$script:PrelandConformanceInputs = @('machine', 'conformance', 'rust/tools/run-conformance.sh', 'rust/tools/conformance-driver-overrides.targets', 'rust/tools/known-conformance-divergences.txt')
# Inputs of the cargo-side conformance checks (graduation duplicates, reference-defect rows, the known-divergence list). A pin bump can fail these while the C# driver passes (#796), so a diff touching one runs pg-parse's conformance_fixtures_gate.
$script:PrelandConformanceCargoGateInputs = @('conformance.commit', 'conformance-staging/', 'docs/divergences/', 'rust/tools/known-conformance-divergences.txt', 'rust/tools/oracle-conformance-known-divergences.json')

# Paths whose change can alter any crate's tests; the same list rust-ci.yml's windows/fst filters treat as global.
$script:PrelandGlobalInputs = @('rust/Cargo.toml', 'rust/Cargo.lock', 'rust/rust-toolchain.toml', 'rust/.config/', '.cargo/', 'rust/.cargo/')
# Fixture and data inputs the tests read, with the crates that read them (they also trigger conformance).
$script:PrelandFixtureReaders = $script:FixtureReaders

function Get-PrelandFocusedScope {
    <#
      .DESCRIPTION
      Pure given $Packages (Get-WorkspacePackages): the crates whose tests the diff can change, reusing
      pg.ps1 -Affected's Get-AffectedScope (changed crates plus every reverse dependency). Fixture inputs add
      the crates that read them; a global input (workspace manifest, lock, toolchain, nextest config) sets
      All. Returns Packages (sorted, FST crates removed), QueueOwned (FST crates in the closure) and All.
    #>
    param([string[]]$ChangedPaths, [Parameter(Mandatory)]$Packages)
    $all = @($ChangedPaths | Where-Object { $p = $_; $script:PrelandGlobalInputs | Where-Object { $p -eq $_.TrimEnd('/') -or $p.StartsWith($_) } }).Count -gt 0
    $readers = @($ChangedPaths | ForEach-Object { $p = $_; foreach ($k in $script:PrelandFixtureReaders.Keys) { if ($p.StartsWith($k)) { $script:PrelandFixtureReaders[$k] } } })
    $crateRoots = @($ChangedPaths | Where-Object { $_ -match '^rust/crates/' })
    $scope = Get-AffectedScope -ChangedPaths $crateRoots -Packages $Packages
    $closure = [System.Collections.Generic.HashSet[string]]::new()
    foreach ($n in $scope.Closure) { $null = $closure.Add($n) }
    foreach ($r in $readers) {
        $readerScope = Get-AffectedScope -ChangedPaths @("rust/crates/$r/x") -Packages $Packages
        foreach ($n in $readerScope.Closure) { $null = $closure.Add($n) }
    }
    $names = @($closure | Sort-Object)
    [PSCustomObject]@{
        All        = ($all -or $scope.Global)
        Packages   = @($names | Where-Object { $script:PrelandQueueOwnedCrates -notcontains $_ })
        QueueOwned = @($names | Where-Object { $script:PrelandQueueOwnedCrates -contains $_ })
    }
}

function Get-PrelandSelection {
    <#
      .DESCRIPTION
      Pure: which steps the run takes. Focused is the changed crates and their reverse dependencies minus the queue-owned FST crates (all default members when a global input changed). The
      three heavy gates take their decision from $Full: off by default with the reason naming the CI job that
      reruns them (conformance still runs when an analysis crate changed), path-gated as before under -Full,
      and forced by $ForceReason (-All, an unresolvable base).
    #>
    param(
        [string[]]$ChangedPaths, [Parameter(Mandatory)]$Packages, [switch]$Full, [string]$ForceReason = '',
        [string[]]$PgCliRoots, [string[]]$ConformanceFullRoots,
        [string]$PgCliLabel = ''
    )
    $scope = Get-PrelandFocusedScope -ChangedPaths $ChangedPaths -Packages $Packages
    $analysisRoots = @($script:PrelandAnalysisCrates | ForEach-Object { "rust/crates/$_/" }) + $script:PrelandConformanceInputs + @($script:PrelandFixtureReaders.Keys)
    $queueReason = { param($job) "left to the merge queue ($job reruns it); -Full runs it locally" }
    if ($Full -or $ForceReason) {
        $pgCli = Get-PrelandGateDecision -ChangedPaths $ChangedPaths -Roots $PgCliRoots -ForceReason $ForceReason -RootsLabel $PgCliLabel
        $conformance = Get-PrelandGateDecision -ChangedPaths $ChangedPaths -Roots $ConformanceFullRoots -ForceReason $ForceReason
    } else {
        $pgCli = [PSCustomObject]@{ Run = $false; Reason = (& $queueReason 'the `FST build + test` job') }
        $conformance = Get-PrelandGateDecision -ChangedPaths $ChangedPaths -Roots $analysisRoots -RootsLabel "the analysis crates ($($script:PrelandAnalysisCrates -join ', ')) and the conformance inputs; the queue's build + test job reruns it for any other change, -Full widens the triggers"
    }
    $cargoTrigger = Get-PrelandGateDecision -ChangedPaths $ChangedPaths -Roots $script:PrelandConformanceCargoGateInputs -ForceReason $ForceReason -RootsLabel ($script:PrelandConformanceCargoGateInputs -join ', ')
    $conformanceFixtures = if ($cargoTrigger.Run) { [PSCustomObject]@{ Run = $true; Reason = "$($cargoTrigger.Reason) (conformance pin or fixture input; the C# driver does not run this cargo-side check, #796)" } } else { [PSCustomObject]@{ Run = $false; Reason = "no changed path under: $($script:PrelandConformanceCargoGateInputs -join ', ')" } }
    [PSCustomObject]@{
        ConformanceFixtures = $conformanceFixtures
        Focused     = $scope.Packages
        FocusedAll  = $scope.All
        QueueOwned  = $scope.QueueOwned
        StatsManifest = [bool]($Full -or $ForceReason)
        WordmakerParity = [bool]($Full -or $ForceReason -or (Test-PrelandPathTrigger -ChangedPaths $ChangedPaths -Roots $analysisRoots))
        PgCli       = $pgCli
        Conformance = $conformance
    }
}

# Repo paths the tool tests read; preland.tests.ps1 fails when a script reads one this list misses.
$script:PrelandToolTestRoots = @(
    'rust/tools/', '.github/', '.claude/hooks/', 'AGENTS.md', 'CLAUDE.md', 'THIRD_PARTY_NOTICES.md',
    'docs/development/', 'docs/preland.md', 'docs/research/optimization/README.md',
    'rust/Cargo.toml', 'rust/Cargo.lock', 'rust/rust-toolchain.toml',
    'rust/crates/pg-analyzer/tests/wordmaker_parity.rs',
    'conformance.commit', 'conformance', 'conformance/', 'machine', 'machine/'
)
# test-harness-consolidation reads each crate's manifest and tests/ tree.
$script:PrelandToolTestCratePattern = '^rust/crates/[^/]+/(Cargo\.toml$|tests/)'
# The slow release-*.tests.ps1 scripts test the standalone release.ps1, so only these paths need them.
$script:PrelandReleaseToolTestPattern = '^rust/tools/(release\.ps1$|tests/(release-[^/]*|_release-fixture\.ps1|_test-harness\.ps1)$)'
$script:PrelandReleaseToolTests = @('release-corpus-check.tests.ps1', 'release-lock-check.tests.ps1', 'release-prepare.tests.ps1', 'release-tag.tests.ps1')
# The sources doctest-off reads: a change only there runs that script alone.
$script:PrelandDoctestOffRoots = @('rust/crates/pg-ffi/src/', 'rust/crates/pg-repo-guards/src/')

function Get-PrelandToolTestSelection {
    <#
      .DESCRIPTION
      Pure: which rust/tools/tests/*.tests.ps1 scripts a diff needs. CI's Windows job runs all of them
      on every PR; locally they are the longest preland step and a Rust-only diff cannot break them.
      Run is $false (Files empty) when no changed path is one a script reads (PrelandToolTestRoots, the
      crate manifests and tests/ trees). When it runs, the slow release-*.tests.ps1 scripts are kept
      only when release.ps1, a release test or the shared harness changed. $ForceReason (-All, an
      unresolvable base) selects every script. Files are FileInfo objects from $ToolTestFiles.
    #>
    param([string[]]$ChangedPaths, [string]$ForceReason = '', [Parameter(Mandatory)]$ToolTestFiles)
    $all = @($ToolTestFiles)
    if ($ForceReason) { return [PSCustomObject]@{ Run = $true; Reason = $ForceReason; Files = $all } }
    $hit = Test-PrelandPathTrigger -ChangedPaths $ChangedPaths -Roots $script:PrelandToolTestRoots
    if (-not $hit) { $hit = @($ChangedPaths | Where-Object { $_ -match $script:PrelandToolTestCratePattern }) | Select-Object -First 1 }
    if (-not $hit) {
        $source = Test-PrelandPathTrigger -ChangedPaths $ChangedPaths -Roots $script:PrelandDoctestOffRoots
        $only = @($all | Where-Object { $_.Name -eq 'doctest-off.tests.ps1' })
        if ($source -and $only.Count -gt 0) { return [PSCustomObject]@{ Run = $true; Files = $only; Reason = "changed: $source; only doctest-off reads it" } }
        return [PSCustomObject]@{ Run = $false; Files = @(); Reason = "no changed path a tool test reads (rust/tools/, .github/, root docs the scripts check, crate manifests and tests/); CI's Windows job runs them all" }
    }
    $releaseHit = @($ChangedPaths | Where-Object { $_ -match $script:PrelandReleaseToolTestPattern }) | Select-Object -First 1
    if ($releaseHit) { return [PSCustomObject]@{ Run = $true; Files = $all; Reason = "changed: $hit; release scripts included (changed: $releaseHit)" } }
    $fast = @($all | Where-Object { $_.Name -notin $script:PrelandReleaseToolTests })
    [PSCustomObject]@{ Run = $true; Files = $fast; Reason = "changed: $hit; $($all.Count - $fast.Count) slow release script(s) skipped (no release tooling changed)" }
}

function Get-PrelandFocusedArgs {
    <# .DESCRIPTION Pure: the pg.ps1 arguments of the focused-tests step for these packages. #>
    param([string[]]$Packages, [switch]$All)
    if ($All) { return @('-Mode', 'test') }
    @('-Mode', 'test') + @($Packages | ForEach-Object { "--package=$_" })
}

function Get-PrelandPlan {
    <#
      .DESCRIPTION
      Pure: one line per path-gated check, naming whether it runs, why, and the pg.ps1 arguments.
    #>
    param([Parameter(Mandatory)]$Gates)
    foreach ($g in $Gates) { "{0,-13} {1,-7} {2}  [pg.ps1 {3}]" -f $g.Check, $(if ($g.Run) { 'RUN' } else { 'SKIP' }), $g.Reason, ($g.PgArgs -join ' ') }
}

function Get-PrelandChangedPaths {
    <#
      .DESCRIPTION
      Paths changed between merge-base(HEAD, $Base) and the working tree, plus untracked files.
      Ok is $false, with Detail, when the base cannot be resolved.
    #>
    param([Parameter(Mandatory)][string]$RepoRoot, [Parameter(Mandatory)][string]$Base)
    $mergeBase = (& git --no-optional-locks -C $RepoRoot merge-base HEAD $Base 2>$null | Select-Object -First 1)
    if ($LASTEXITCODE -ne 0 -or -not $mergeBase) {
        return [PSCustomObject]@{ Ok = $false; MergeBase = $null; Paths = @(); Detail = "cannot resolve merge-base(HEAD, $Base)" }
    }
    $diff = @(& git --no-optional-locks -C $RepoRoot diff --name-only --no-renames $mergeBase 2>$null)
    if ($LASTEXITCODE -ne 0) {
        return [PSCustomObject]@{ Ok = $false; MergeBase = $mergeBase; Paths = @(); Detail = "git diff against $mergeBase failed" }
    }
    $untracked = @(& git --no-optional-locks -C $RepoRoot ls-files --others --exclude-standard 2>$null)
    $paths = @(@($diff) + @($untracked) | Where-Object { $_ } | Sort-Object -Unique)
    return [PSCustomObject]@{ Ok = $true; MergeBase = $mergeBase.Trim(); Paths = $paths; Detail = "$($paths.Count) changed path(s) since $($mergeBase.Substring(0, 12)) (merge-base with $Base)" }
}

function Get-SlotWaitSeconds {
    <#
      .DESCRIPTION
      Pure: total seconds a child pg.ps1 spent queued for a slot, from the `[build-env] took ... slot`
      lines Enter-ResourceSlot prints. Lets the summary separate other worktrees' load from this run's work.
    #>
    param([string[]]$Lines)
    $total = 0.0
    foreach ($line in $Lines) {
        if ($line -match '\[build-env\] took \w+ slot \d+ after ([\d.]+)s') { $total += [double]::Parse($Matches[1], [Globalization.CultureInfo]::InvariantCulture) }
    }
    return $total
}

function Get-TargetDirFromBuildOutput {
    <#
      .DESCRIPTION
      Pure: the target dir a child `pg.ps1` build wrote to, from its `[pg] cargo build` line, or $null.
    #>
    param([string[]]$Lines, [Parameter(Mandatory)][string]$RustRoot)
    $line = $Lines | Where-Object { $_ -match '^\[pg\] cargo build .*\(target-dir: (.+?), runner:' } | Select-Object -Last 1
    if (-not $line) { return $null }
    $null = $line -match '\(target-dir: (.+?), runner:'
    if ($Matches[1] -eq '<default>') { return [IO.Path]::Combine($RustRoot, 'target') }
    return $Matches[1]
}

function Get-PanglossFromBuildOutput {
    <#
      .DESCRIPTION
      Pure: the pangloss the build child just built, from the target dir its `[pg] cargo build` line
      names, so the driver never grades a binary from a different target dir.
    #>
    param([string[]]$Lines, [Parameter(Mandatory)][string]$RustRoot)
    $dir = Get-TargetDirFromBuildOutput -Lines $Lines -RustRoot $RustRoot
    if (-not $dir) { return $null }
    return [IO.Path]::Combine($dir, 'pg-test-opt', $(if ($IsWindows) { 'pangloss.exe' } else { 'pangloss' }))
}

function Get-PgWasmFromBuildOutput {
    <#
      .DESCRIPTION
      Pure: the wasm32 cdylib `pg-wasm` build output from the target dir the build child named, or $null.
    #>
    param([string[]]$Lines, [Parameter(Mandatory)][string]$RustRoot, [switch]$Release)
    $dir = Get-TargetDirFromBuildOutput -Lines $Lines -RustRoot $RustRoot
    if (-not $dir) { return $null }
    $profileDir = if ($Release) { 'release' } else { 'debug' }
    return [IO.Path]::Combine($dir, 'wasm32-unknown-unknown', $profileDir, 'pg_wasm.wasm')
}

function Resolve-WasmOptPath {
    <#
      .DESCRIPTION
      Locates wasm-opt on PATH or at $HomeDir/.local/binaryen/node_modules/binaryen/bin/wasm-opt; returns $null if absent.
    #>
    param([string]$HomeDir = $env:HOME, [scriptblock]$CommandResolver = { param($name) Get-Command $name -ErrorAction SilentlyContinue })
    $onPath = & $CommandResolver 'wasm-opt'
    if ($onPath) {
        if ($onPath -is [string]) { return $onPath }
        return $onPath.Source
    }
    if (-not [string]::IsNullOrWhiteSpace($HomeDir)) {
        $fallback = [IO.Path]::Combine($HomeDir, '.local', 'binaryen', 'node_modules', 'binaryen', 'bin', 'wasm-opt')
        if (Test-Path -LiteralPath $fallback -PathType Leaf) { return $fallback }
    }
    return $null
}

function Get-WasmApiPrereqError {
    <#
      .DESCRIPTION
      Pure: returns an actionable error naming install commands when wasm32-unknown-unknown,
      wasm-bindgen or node is missing; otherwise $null.
    #>
    param(
        [bool]$HasWasmTarget,
        [bool]$HasWasmBindgen,
        [bool]$HasNode,
        [string]$WasmBindgenVersion = '0.2.126'
    )
    $missing = [System.Collections.Generic.List[string]]::new()
    if (-not $HasWasmTarget) {
        $missing.Add('Rust target wasm32-unknown-unknown missing (install in rust/: rustup target add wasm32-unknown-unknown)')
    }
    if (-not $HasWasmBindgen) {
        $missing.Add("wasm-bindgen CLI missing (install: cargo install wasm-bindgen-cli --version $WasmBindgenVersion --locked)")
    }
    if (-not $HasNode) {
        $missing.Add('node missing on PATH (install Node.js to run rust/tools/check-wasm-api.js)')
    }
    if ($missing.Count -eq 0) { return $null }
    return ($missing -join '; ')
}

function Get-WasmSizePrereqError {
    <#
      .DESCRIPTION
      Pure: returns an actionable error naming install commands when any wasm-size tool is missing; otherwise $null.
    #>
    param(
        [bool]$HasWasmTarget,
        [bool]$HasWasmBindgen,
        [bool]$HasNode,
        [bool]$HasWasmOpt,
        [bool]$HasBash,
        [string]$WasmBindgenVersion = '0.2.126',
        [int]$BinaryenVersion = 132
    )
    $missing = [System.Collections.Generic.List[string]]::new()
    $apiErr = Get-WasmApiPrereqError -HasWasmTarget $HasWasmTarget -HasWasmBindgen $HasWasmBindgen -HasNode $HasNode -WasmBindgenVersion $WasmBindgenVersion
    if ($apiErr) { $missing.Add($apiErr) }
    if (-not $HasWasmOpt) {
        $missing.Add("wasm-opt missing (install: npm install --prefix ~/.local/binaryen binaryen@${BinaryenVersion}.0.0 and put ~/.local/binaryen/node_modules/binaryen/bin on PATH)")
    }
    if (-not $HasBash) {
        $missing.Add('bash missing on PATH (required to run rust/tools/wasm-size-budget.sh)')
    }
    if ($missing.Count -eq 0) { return $null }
    return ($missing -join '; ')
}

function Test-WasmToolchainPrereqs {
    param([Parameter(Mandatory)][string]$RustRoot)
    $hasWasmBindgen = [bool](Get-Command 'wasm-bindgen' -ErrorAction SilentlyContinue)
    $hasNode = [bool](Get-Command 'node' -ErrorAction SilentlyContinue)
    $hasWasmTarget = $false
    if (Get-Command 'rustup' -ErrorAction SilentlyContinue) {
        Push-Location $RustRoot
        try {
            $targets = @(& rustup target list --installed 2>$null | ForEach-Object { "$_".Trim() })
            if ($LASTEXITCODE -eq 0 -and ($targets -contains 'wasm32-unknown-unknown')) {
                $hasWasmTarget = $true
            }
        } finally {
            Pop-Location
        }
    } elseif (Get-Command 'rustc' -ErrorAction SilentlyContinue) {
        Push-Location $RustRoot
        try {
            $libdir = (& rustc --print target-libdir --target wasm32-unknown-unknown 2>$null | Select-Object -First 1)
            if ($LASTEXITCODE -eq 0 -and $libdir -and (Test-Path -LiteralPath $libdir)) {
                $hasWasmTarget = $true
            }
        } finally {
            Pop-Location
        }
    }
    return [PSCustomObject]@{ HasWasmTarget = $hasWasmTarget; HasWasmBindgen = $hasWasmBindgen; HasNode = $hasNode }
}

function Test-WasmApiPrereqs {
    param([Parameter(Mandatory)][string]$RustRoot)
    $t = Test-WasmToolchainPrereqs -RustRoot $RustRoot
    $err = Get-WasmApiPrereqError -HasWasmTarget $t.HasWasmTarget -HasWasmBindgen $t.HasWasmBindgen -HasNode $t.HasNode
    if ($err) { return [PSCustomObject]@{ Ok = $false; Detail = $err } }
    return [PSCustomObject]@{ Ok = $true; Detail = '' }
}

function Test-WasmSizePrereqs {
    param([Parameter(Mandatory)][string]$RustRoot)
    $t = Test-WasmToolchainPrereqs -RustRoot $RustRoot
    $hasWasmOpt = [bool](Resolve-WasmOptPath)
    $hasBash = [bool](Get-Command 'bash' -ErrorAction SilentlyContinue)
    $err = Get-WasmSizePrereqError -HasWasmTarget $t.HasWasmTarget -HasWasmBindgen $t.HasWasmBindgen -HasNode $t.HasNode -HasWasmOpt $hasWasmOpt -HasBash $hasBash
    if ($err) { return [PSCustomObject]@{ Ok = $false; Detail = $err } }
    return [PSCustomObject]@{ Ok = $true; Detail = '' }
}

function Get-PrelandDriverWriteProblem {
    <# .DESCRIPTION Pure: why the writes of a measured child fail its step, or $null. -Expected is whether they should have been measured. #>
    param([Parameter(Mandatory)][string]$Name, [bool]$Expected, [AllowNull()]$Written, [long]$Limit = $script:PrelandTestWriteLimitBytes)
    if (-not $Expected) { return }
    if ($null -eq $Written) { return "disk writes were not measured for $Name, which ran through the write runner." }
    if ($Written -gt $Limit) { return "$Name and its children sent $(Format-PgBytes $Written) to disk, over the $(Format-PgBytes $Limit) limit for a test run." }
}

function Invoke-PrelandInTestTempRoot {
    <#
      .DESCRIPTION
      Runs one child process with its temp files under a per-run test temp root and prints what was written to disk.
      TMPDIR is set for that child only: the tool tests run in parallel runspaces that share this process's environment.
      Returns { Result = { Lines; ExitCode }; Problem; Written }; Written is $null where writes are not measured. Problem is set when there was no RAM for the root (the child
      did not run), the cap was passed, the child and its children sent more than -WriteLimit to disk, or their
      writes should have been measured and were not.
    #>
    param([Parameter(Mandatory)][string]$FilePath, [string[]]$ArgumentList = @(), [long]$WriteLimit = $script:PrelandTestWriteLimitBytes)
    $entered = Enter-PgRunTempRoot -LeaveProcessEnv
    if ($entered.Blocker) { return [PSCustomObject]@{ Result = $null; Problem = $entered.Blocker.Message; Written = $null } }
    $guard = if ($entered.InRam) { Start-PgTmpCapGuard -Root $entered.Root }
    $log = if ($entered.InRam -and (Test-Path -LiteralPath '/proc/self/io')) { Join-Path $entered.Root 'child-writes.tsv' }
    $written = $null
    $state = $null
    try {
        $exe = $FilePath
        $argv = $ArgumentList
        if ($entered.Root) {
            $exe = 'env'
            $command = @($FilePath) + $ArgumentList
            if ($log) { $command = Get-PrelandMeasuredCommand -Log $log -Command $command }
            $argv = @("TMPDIR=$($entered.Root)") + $command
        }
        $lines = @(& $exe @argv 2>&1 | ForEach-Object { "$_" })
        $result = [PSCustomObject]@{ Lines = $lines; ExitCode = $LASTEXITCODE }
    } finally {
        $state = Stop-PgTmpCapGuard $guard
        if ($log) { $written = Read-PrelandMeasuredBytes -Log $log }
        if ($null -ne $written) { Write-Host "[preland] the child and its children wrote $(Format-PgBytes $written) to disk$(if ($state) { "; temp root peak $(Format-PgBytes $state.Peak) in RAM" })" -ForegroundColor DarkGray }
        Remove-PgRunTempRoot -Root $entered.Root -PreviousTmpDir $entered.PreviousTmpDir
    }
    $problem = if ($state -and $state.Exceeded) { Get-PgCapMessage -Peak $state.Peak -Cap $state.Cap }
    else { Get-PrelandDriverWriteProblem -Name (Split-Path -Leaf $FilePath) -Expected ([bool]$log) -Written $written -Limit $WriteLimit }
    return [PSCustomObject]@{ Result = $result; Problem = $problem; Written = $written }
}

function Get-PrelandDriverVerdict {
    <#
      .DESCRIPTION
      The conformance step's verdict for one Invoke-PrelandInTestTempRoot result: a Problem (no RAM, or the temp cap
      passed) fails whatever the driver printed; otherwise the driver's own lines are graded. Returns { Ok; Detail }.
    #>
    param([Parameter(Mandatory)]$DriverRun, [string[]]$Known = @())
    if ($DriverRun.Problem) { return [PSCustomObject]@{ Ok = $false; Detail = $DriverRun.Problem } }
    $graded = Get-ConformanceDriverVerdict -Lines @($DriverRun.Result.Lines) -ExitCode $DriverRun.Result.ExitCode -Known $Known
    $wrote = if ($null -ne $DriverRun.Written) { "wrote $(Format-PgBytes $DriverRun.Written) to disk" } else { 'disk writes not measured here' }
    return [PSCustomObject]@{ Ok = $graded.Ok; Detail = "$($graded.Detail); $wrote" }
}

function Get-PrelandDriverFault {
    <#
      .DESCRIPTION
      Pure: why the driver run says nothing about the tree (no RAM for its temp root, or killed), or $null. A passed
      temp cap is a failure even though the guard stopped the driver by killing it.
    #>
    param([Parameter(Mandatory)]$DriverRun)
    $lines = @(if ($DriverRun.Problem) { $DriverRun.Problem }; if ($DriverRun.Result) { $DriverRun.Result.Lines })
    # A Problem with no Result means the driver never started.
    $code = if ($DriverRun.Result) { $DriverRun.Result.ExitCode } else { $script:ExitCodeTestTmpRam }
    return Get-PrelandChildFault -ExitCode $code -Lines $lines
}

# What a whole tool-test pass, or the conformance driver, may send to disk before its step fails.
$script:PrelandTestWriteLimitBytes = 2MB
# Higher for the release scripts: they push in fixture repositories, and a git guard may write state to disk on each push.
$script:PrelandReleaseTestWriteLimitBytes = 10MB

function Get-PrelandMeasuredCommand {
    <#
      .DESCRIPTION
      Pure: the bash arguments that run a command through test-write-runner.sh, which appends what it and its reaped
      children sent to disk to -Log. The log variable is taken away from the command itself.
    #>
    param([Parameter(Mandatory)][string]$Log, [Parameter(Mandatory)][string[]]$Command)
    return @("PANGLOSS_TEST_WRITE_LOG=$Log", 'bash', (Join-Path $PSScriptRoot 'test-write-runner.sh'), 'env', '-u', 'PANGLOSS_TEST_WRITE_LOG') + $Command
}

function Read-PrelandMeasuredBytes {
    <# .DESCRIPTION The bytes in one Get-PrelandMeasuredCommand log, or $null when the runner logged nothing. #>
    param([Parameter(Mandatory)][string]$Log)
    if (-not (Test-Path -LiteralPath $Log)) { return $null }
    $lines = [IO.File]::ReadAllLines($Log)
    if ($lines.Count -eq 0) { return $null }
    return (Get-PgTestWriteSummary -Lines $lines).Total
}

# The 8-way tool pass peaked at 17.5 MB of this.
$script:PrelandToolTmpCapBytes = 96MB

function Get-PrelandToolTestEnvironment {
    <#
      .DESCRIPTION
      Pure: the NAME=value entries each tool test child gets through env. With the root in RAM the cache home moves
      there too, because every pwsh start rewrites its startup profile under it; the checker store stays the real one,
      so no test builds it again in RAM. -SccacheDir is passed on only when the machine sets one.
    #>
    param(
        [AllowNull()][string]$Root, [bool]$InRam,
        [string]$CacheHome = $(if ($env:XDG_CACHE_HOME) { $env:XDG_CACHE_HOME } else { Join-Path $HOME '.cache' }),
        [string]$HygieneStore = $env:PANGLOSS_HYGIENE_STORE,
        [string]$SccacheDir = $env:SCCACHE_DIR
    )
    if (-not $Root) { return }
    "TMPDIR=$Root"
    if (-not $InRam) { return }
    "XDG_CACHE_HOME=$Root/cache"
    "PANGLOSS_HYGIENE_STORE=$(if ($HygieneStore) { $HygieneStore } else { "$CacheHome/pangloss/comment-hygiene" })"
    if ($SccacheDir) { "SCCACHE_DIR=$SccacheDir" }
}

function Get-PrelandSccacheDir {
    <# .DESCRIPTION SCCACHE_DIR as a pg.ps1 run would see it: the caller's, else stile's build env, else $null. This process's environment is left as it was. #>
    param([scriptblock]$StileRunner)
    $names = 'SCCACHE_DIR', 'SCCACHE_CACHE_SIZE', 'SCCACHE_SERVER_PORT'
    $saved = @{}
    foreach ($name in $names) { $saved[$name] = [Environment]::GetEnvironmentVariable($name) }
    try {
        if ($StileRunner) { Import-StileSccacheEnv -StileRunner $StileRunner } else { Import-StileSccacheEnv }
        return $env:SCCACHE_DIR
    } catch {
        Write-Host "[preland] tool-tests: stile gave no sccache folder: $_" -ForegroundColor Yellow
    } finally {
        foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
    }
}

function Start-PrelandToolTests {
    <#
      .DESCRIPTION
      Starts the tool tests in parallel under one capped test temp root, giving each child process its environment:
      preland's cargo steps run at the same time and keep theirs. Returns the state Complete-PrelandToolTests takes;
      Problem is set, and nothing runs, when there is no RAM for the root.
    #>
    param(
        [Parameter(Mandatory)][IO.FileInfo[]]$Files,
        [int]$Throttle = 8,
        [string]$RustRoot = '',
        [long]$Cap = $(if ($env:PANGLOSS_TEST_TMP_CAP_MB) { Get-PgTmpCapBytes } else { $script:PrelandToolTmpCapBytes }),
        [scriptblock]$ResolveChecker = { . (Join-Path $PSScriptRoot '_comment-hygiene-tool.ps1'); $null = Resolve-HygieneTool },
        [string]$CacheHome = $(if ($env:XDG_CACHE_HOME) { $env:XDG_CACHE_HOME } else { Join-Path $HOME '.cache' }),
        [scriptblock]$StileRunner
    )
    # Built here if it is missing: a tool test would otherwise build it with its temp files and stable path in RAM.
    if (-not $IsWindows -and $RustRoot -and (Test-Path -LiteralPath (Join-Path $RustRoot 'crates/pg-comment-hygiene'))) {
        try { & $ResolveChecker } catch { Write-Host "[preland] tool-tests: the comment checker could not be prepared: $_" -ForegroundColor Yellow }
    }
    $entered = Enter-PgRunTempRoot -LeaveProcessEnv -Cap $Cap
    if ($entered.Blocker) { return [PSCustomObject]@{ Job = $null; Entered = $entered; Guard = $null; Problem = $entered.Blocker.Message } }
    $guard = if ($entered.InRam) { Start-PgTmpCapGuard -Root $entered.Root -Cap $Cap }
    $sccacheDir = if ($entered.InRam) { Get-PrelandSccacheDir -StileRunner $StileRunner }
    if ($entered.InRam -and -not $sccacheDir) {
        # sccache's default folder is under the cache home: a link keeps it on the real one without setting SCCACHE_DIR, which would override its config file.
        New-Item -ItemType Directory -Force -Path (Join-Path $entered.Root 'cache'), (Join-Path $CacheHome 'sccache') | Out-Null
        New-Item -ItemType SymbolicLink -Path (Join-Path $entered.Root 'cache/sccache') -Target (Join-Path $CacheHome 'sccache') | Out-Null
    }
    $childEnvironment = @(Get-PrelandToolTestEnvironment -Root $entered.Root -InRam $entered.InRam -CacheHome $CacheHome -SccacheDir $sccacheDir)
    $measured = $entered.InRam -and (Test-Path -LiteralPath '/proc/self/io')
    $logRoot = if ($measured) { $entered.Root }
    $runner = Join-Path $PSScriptRoot 'test-write-runner.sh'
    $job = $Files | ForEach-Object -ThrottleLimit $Throttle -AsJob -Parallel {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $childEnvironment = @($using:childEnvironment)
        $command = @('pwsh', '-NoProfile', '-File', $_.FullName)
        $log = $null
        if ($using:logRoot) {
            $log = Join-Path $using:logRoot "writes-$($_.Name).tsv"
            $command = @("PANGLOSS_TEST_WRITE_LOG=$log", 'bash', $using:runner, 'env', '-u', 'PANGLOSS_TEST_WRITE_LOG') + $command
        }
        $out = if ($childEnvironment) { & env @childEnvironment @command 2>&1 | Out-String }
        else { & pwsh -NoProfile -File $_.FullName 2>&1 | Out-String }
        $code = $LASTEXITCODE
        $written = $null
        if ($log -and (Test-Path -LiteralPath $log)) {
            foreach ($line in [IO.File]::ReadAllLines($log)) { if ($line -match '^(\d+)\t') { $written = [long]$Matches[1] } }
        }
        # Exit 0 with no summary line means the script stopped early.
        if ($code -eq 0 -and $out -notmatch '(?m)^\d+ test\(s\), \d+ failed') { $out += "`n$($_.Name) exited 0 without its test summary line: it stopped early."; $code = 1 }
        [PSCustomObject]@{ File = $_.Name; ExitCode = $code; Seconds = $sw.Elapsed.TotalSeconds; Written = $written; Output = $out }
    }
    # Named so that whoever waits for the scripts can tell this job from the cap guard's, which lives as long as they do.
    $job.Name = 'preland-tool-tests'
    return [PSCustomObject]@{ Job = $job; Entered = $entered; Guard = $guard; Measured = $measured; Problem = $null }
}

function Complete-PrelandToolTests {
    <# .DESCRIPTION Waits for the scripts, removes the root, and returns { Results; CapProblem; RamProblem; Measured; Seconds }. #>
    param([Parameter(Mandatory)]$Started)
    if ($Started.Problem) { return [PSCustomObject]@{ Results = @(); CapProblem = $null; RamProblem = $Started.Problem; Measured = $false; Seconds = 0 } }
    $state = $null
    try {
        $null = Wait-Job -Job $Started.Job
        $seconds = ($Started.Job.PSEndTime - $Started.Job.PSBeginTime).TotalSeconds
        $results = @(Receive-Job -Job $Started.Job -Wait -AutoRemoveJob)
    } finally {
        $state = Stop-PgTmpCapGuard $Started.Guard
        if ($state) { Write-Host "[preland] tool-tests: temp root peak $(Format-PgBytes $state.Peak) in RAM, cap $(Format-PgBytes $state.Cap)" -ForegroundColor DarkGray }
        Remove-PgRunTempRoot -Root $Started.Entered.Root -PreviousTmpDir $Started.Entered.PreviousTmpDir
    }
    $cap = if ($state -and $state.Exceeded) { Get-PgCapMessage -Peak $state.Peak -Cap $state.Cap }
    return [PSCustomObject]@{ Results = $results; CapProblem = $cap; RamProblem = $null; Measured = $Started.Measured; Seconds = $seconds }
}

function Get-PrelandToolVerdict {
    <#
      .DESCRIPTION
      Pure: the tool-tests row. No RAM for the temp root is KILLED; a passed cap is FAIL although the guard stopped
      the scripts by killing them; so is a pass whose scripts together sent more than -WriteLimit to disk, or whose
      writes could not be measured where they should have been. Returns { Status; Detail }.
    #>
    param([Parameter(Mandatory)]$Run, [Parameter(Mandatory)][int]$Expected, [string]$PassDetail = '', [long]$WriteLimit = $script:PrelandTestWriteLimitBytes, [long]$ReleaseWriteLimit = $script:PrelandReleaseTestWriteLimitBytes)
    $row = { param($status, $detail) [PSCustomObject]@{ Status = $status; Detail = $detail } }
    if ($Run.RamProblem) { return & $row 'KILLED' $Run.RamProblem }
    $results = @($Run.Results)
    $failed = @($results | Where-Object { $_.ExitCode -ne 0 })
    $names = ($failed | ForEach-Object File) -join ', '
    if ($Run.CapProblem) { return & $row 'FAIL' "$($Run.CapProblem)$(if ($names) { " Stopped or failed: $names" })" }
    if ($results.Count -ne $Expected) { return & $row 'FAIL' "only $($results.Count) of $Expected script(s) reported" }
    if ($failed.Count -gt 0 -and @($failed | Where-Object { $_.ExitCode -ne 137 }).Count -eq 0) { return & $row 'KILLED' "killed by the memory limit (exit 137): $names" }
    $total = [long]($results | Measure-Object Written -Sum).Sum
    $over = @(if ($Run.Measured) {
            $release = @($results | Where-Object { $_.File -in $script:PrelandReleaseToolTests })
            $others = @($results | Where-Object { $_.File -notin $script:PrelandReleaseToolTests })
            foreach ($group in @(@{ Name = 'tool tests'; Rows = $others; Limit = $WriteLimit }, @{ Name = 'release tool tests'; Rows = $release; Limit = $ReleaseWriteLimit })) {
                $sum = [long]($group.Rows | Measure-Object Written -Sum).Sum
                if ($sum -le $group.Limit) { continue }
                $top = @($group.Rows | Sort-Object Written -Descending | Select-Object -First 3 | ForEach-Object { "$($_.File) $(Format-PgBytes $_.Written)" })
                "$($group.Name) sent $(Format-PgBytes $sum) to disk, over the $(Format-PgBytes $group.Limit) limit; largest: $($top -join ', ')"
            }
        })
    $writes = $over -join '; '
    if ($failed.Count -gt 0) { return & $row 'FAIL' "$($failed.Count) of $($results.Count) failed: $names$(if ($writes) { "; also $writes" })" }
    if ($writes) { return & $row 'FAIL' $writes }
    $unmeasured = @($results | Where-Object { $Run.Measured -and $null -eq $_.Written } | ForEach-Object File)
    if ($unmeasured.Count -gt 0) { return & $row 'FAIL' "disk writes were not measured for: $($unmeasured -join ', ')" }
    $slowest = $results | Sort-Object Seconds -Descending | Select-Object -First 1
    $wrote = if ($Run.Measured) { "; wrote $(Format-PgBytes $total) to disk" } else { '; disk writes not measured here' }
    return & $row 'PASS' "$($results.Count) $PassDetail$wrote; slowest $($slowest.File) $([math]::Round($slowest.Seconds, 1))s"
}

function Get-KnownConformanceDivergences {
    param([Parameter(Mandatory)][string]$Path)
    return @(Get-Content -LiteralPath $Path | ForEach-Object { $_.Trim() } | Where-Object { $_ -and -not $_.StartsWith('#') })
}

function Get-ConformanceDriverVerdict {
    param([string[]]$Lines, [int]$ExitCode, [string[]]$Known)
    if ($ExitCode -eq 2) { return [PSCustomObject]@{ Ok = $false; Detail = 'driver exit 2: harness-level error (bad args, no fixtures, malformed metadata)' } }
    $evidence = Get-ConformanceReportEvidence -Lines $Lines -ExitCode $ExitCode
    if (-not $evidence.Ok) {
        return [PSCustomObject]@{ Ok = $false; Detail = $evidence.Detail }
    }
    $failed = @($evidence.Rows | Where-Object Status -eq 'FAIL' | ForEach-Object RunId)
    $unexpected = @($failed | Where-Object { $Known -cnotcontains $_ })
    if ($unexpected.Count -gt 0) {
        $named = ($unexpected | Select-Object -First 5) -join ', '
        if ($unexpected.Count -gt 5) { $named += ", and $($unexpected.Count - 5) more (listed above)" }
        return [PSCustomObject]@{ Ok = $false; Detail = "$($unexpected.Count) unexpected failure(s) of $($evidence.Attempted) runs across $($evidence.FixtureCount) fixtures: $named" }
    }
    return [PSCustomObject]@{ Ok = $true; Detail = "$($evidence.Attempted) runs across $($evidence.FixtureCount) fixtures, $($failed.Count) known divergence(s)" }
}

function Invoke-PrelandPg {
    <#
      .DESCRIPTION
      Runs one child `pg.ps1` invocation in the foreground, streaming its output, and returns its
      exit code with the captured lines.
    #>
    param([Parameter(Mandatory)][string[]]$PgArgs)
    if ($Jobs -gt 0) { $PgArgs += @('-Jobs', "$Jobs") }
    $pg = Join-Path $PSScriptRoot 'pg.ps1'
    Write-Host "[preland] pg.ps1 $($PgArgs -join ' ')" -ForegroundColor Cyan
    $lines = [System.Collections.Generic.List[string]]::new()
    & pwsh -NoProfile -File $pg @PgArgs 2>&1 | ForEach-Object { $s = "$_"; Write-Host $s; $lines.Add($s) }
    return [PSCustomObject]@{ ExitCode = $LASTEXITCODE; Lines = $lines }
}

function Start-PrelandPg {
    <#
      .DESCRIPTION
      Starts one child `pg.ps1` invocation concurrently, its output going to a log; pair it with
      Complete-PrelandPg. It takes its own slot, so a busy machine serializes it rather than
      oversubscribing.
    #>
    param([Parameter(Mandatory)][string[]]$PgArgs)
    if ($Jobs -gt 0) { $PgArgs += @('-Jobs', "$Jobs") }
    $log = Join-Path ([System.IO.Path]::GetTempPath()) "pg-preland-$PID-$([guid]::NewGuid().ToString('N')).log"
    Write-Host "[preland] started concurrently: pg.ps1 $($PgArgs -join ' ')" -ForegroundColor Cyan
    $argList = @('-NoProfile', '-File', (Join-Path $PSScriptRoot 'pg.ps1')) + $PgArgs
    $proc = Start-Process -FilePath 'pwsh' -ArgumentList $argList -NoNewWindow -PassThru `
        -RedirectStandardOutput $log -RedirectStandardError "$log.err"
    return [PSCustomObject]@{ Process = $proc; Log = $log; Label = "pg.ps1 $($PgArgs -join ' ')" }
}

function Complete-PrelandPg {
    param([Parameter(Mandatory)]$Started)
    $Started.Process.WaitForExit()
    $lines = @(@(Get-Content -LiteralPath $Started.Log -ErrorAction SilentlyContinue) + @(Get-Content -LiteralPath "$($Started.Log).err" -ErrorAction SilentlyContinue))
    Write-Host "[preland] output of $($Started.Label):" -ForegroundColor Cyan
    $lines | ForEach-Object { Write-Host $_ }
    Remove-Item -LiteralPath $Started.Log, "$($Started.Log).err" -Force -ErrorAction SilentlyContinue
    return [PSCustomObject]@{ ExitCode = $Started.Process.ExitCode; Lines = $lines }
}

function Test-PrelandTimeoutExit {
    <#
      .DESCRIPTION
      Pure: whether a child pg.ps1 exit code means it gave up waiting (build slot, exit 15)
      rather than a check failing.
    #>
    param([int]$ExitCode)
    return ($ExitCode -eq $script:ExitCodeBuildSlotTimeout)
}

function Get-PrelandTimeoutDetail {
    <#
      .DESCRIPTION
      Pure: the summary detail for a check whose pg.ps1 timed out, naming the wait and its duration from the
      `[pg] timed out after Ns waiting for a <pool> slot` line .
    #>
    param([string[]]$Lines, [int]$ExitCode)
    foreach ($line in $Lines) {
        if ($line -match 'timed out after (\d+)s waiting for a (\w+) slot') {
            return "TIMEOUT: waited $($Matches[1])s for a $($Matches[2]) slot, then gave up (pg.ps1 exit $ExitCode); the check itself did not run to a verdict"
        }
    }
    return "TIMEOUT: timed out waiting for a build slot (pg.ps1 exit $ExitCode); the check itself did not run to a verdict"
}

function Get-PrelandFmtVerdict {
    <#
      .DESCRIPTION
      Pure: grades `cargo fmt --all -- --check` output. A non-zero exit fails and names the files rustfmt
      would change (its `Diff in <path>:<line>` lines).
    #>
    param([string[]]$Lines, [int]$ExitCode)
    if ($ExitCode -eq 0) { return [PSCustomObject]@{ Ok = $true; Detail = 'cargo fmt --all -- --check (the CI command) found nothing to change' } }
    $files = @($Lines | ForEach-Object { if ($_ -match '^Diff in (.+?):\d+') { $Matches[1] } } | Sort-Object -Unique)
    $named = if ($files.Count -gt 0) { "unformatted: $($files -join ', ')" } else { "exit $ExitCode with no diff lines: $((@($Lines) | Select-Object -First 2) -join ' | ')" }
    return [PSCustomObject]@{ Ok = $false; Detail = "cargo fmt --all -- --check would change files; run cargo fmt --all and commit ($named)" }
}

function Get-PrelandChildFault {
    <#
      .DESCRIPTION
      Pure: why a failed child says nothing about the tree (killed, or refused for memory), or $null.
    #>
    param([int]$ExitCode, [string[]]$Lines)
    if ($ExitCode -eq 0) { return $null }
    # Passing the temp cap is the tree's failure, whatever was killed to stop it; it shares exit 46 with the RAM stop.
    if (@($Lines) -match 'the test temp root reached .+ over the .+ cap') { return $null }
    if (@($Lines) -match 'not enough RAM for the test temp root, so no test ran') { return 'not started: not enough RAM for the test temp root' }
    if ($ExitCode -eq 137) { return 'killed by the memory limit (exit 137)' }
    if ($ExitCode -eq $script:ExitCodeLowMemory) { return "not started: too little free memory (pg.ps1 exit $ExitCode)" }
    foreach ($line in $Lines) {
        if ($line -match '^sccache: Compiler killed by signal (\d+)') { return "the compiler was killed by signal $($Matches[1]) (out of memory, or stopped)" }
        if ($line -match "process didn't exit successfully: .*rustc.*\(signal: 9, SIGKILL") { return 'the compiler was killed by signal 9 (out of memory, or stopped)' }
        if ($line -match 'refusing to start a build that could take the machine to zero memory') { return 'not started: too little free memory' }
    }
    return $null
}

function Resolve-PrelandDotnetRoot {
    <#
      .DESCRIPTION
      Pure given the file system: where the conformance driver's .NET runtime is. DOTNET_ROOT when set, else the folder of
      the `dotnet` on PATH (the one that publishes the driver), else ~/.dotnet. Returns Ok, Root and Detail.
    #>
    param([string]$EnvRoot, [string]$DotnetPath, [string]$HomeDir)
    $candidates = if ($EnvRoot) { @($EnvRoot) } else {
        @($(if ($DotnetPath) { Split-Path -Parent $DotnetPath }), $(if ($HomeDir) { Join-Path $HomeDir '.dotnet' })) | Where-Object { $_ }
    }
    foreach ($c in $candidates) {
        if (Test-Path -LiteralPath (Join-Path $c 'shared/Microsoft.NETCore.App')) { return [PSCustomObject]@{ Ok = $true; Root = $c; Detail = '' } }
    }
    $where = if ($EnvRoot) { "DOTNET_ROOT=$EnvRoot holds no .NET runtime" } else { 'DOTNET_ROOT is unset, and neither the `dotnet` on PATH nor ~/.dotnet holds a .NET runtime' }
    return [PSCustomObject]@{ Ok = $false; Root = $null; Detail = "$where; set DOTNET_ROOT to the .NET folder" }
}

function Get-PrelandBuildOutcome {
    <#
      .DESCRIPTION
      Pure: classifies the child pg.ps1 build the conformance check runs (PASS, TIMEOUT naming the wait, or FAIL).
    #>
    param([int]$ExitCode, [string[]]$Lines)
    if ($ExitCode -eq 0) { return [PSCustomObject]@{ Status = 'PASS'; Detail = '' } }
    if (Test-PrelandTimeoutExit $ExitCode) { return [PSCustomObject]@{ Status = 'TIMEOUT'; Detail = Get-PrelandTimeoutDetail $Lines $ExitCode } }
    $fault = Get-PrelandChildFault -ExitCode $ExitCode -Lines $Lines
    if ($fault) { return [PSCustomObject]@{ Status = 'KILLED'; Detail = $fault } }
    return [PSCustomObject]@{ Status = 'FAIL'; Detail = "pangloss build failed (pg.ps1 exit $ExitCode)" }
}

function Get-PrelandExitCode {
    <#
      .DESCRIPTION
      Pure: the preland exit code. Any FAIL is 42; otherwise a TIMEOUT is 43; otherwise a KILLED is 137; otherwise 0.
      A NOT RUN row with none of them is 42, so an incomplete run never passes.
    #>
    param([object[]]$Results)
    if (@($Results | Where-Object { $_.Status -eq 'FAIL' }).Count -gt 0) { return $script:ExitCodePrelandFailed }
    if (@($Results | Where-Object { $_.Status -eq 'TIMEOUT' }).Count -gt 0) { return $script:ExitCodePrelandTimeout }
    if (@($Results | Where-Object { $_.Status -eq 'KILLED' }).Count -gt 0) { return 137 }
    if (@($Results | Where-Object { $_.Status -eq 'NOT RUN' }).Count -gt 0) { return $script:ExitCodePrelandFailed }
    return 0
}

function Get-PrelandStopReason {
    <#
      .DESCRIPTION
      Pure: why focused-tests must not start ("fmt, wasm-size failed", "source-guards timed out"), or $null when
      no finished step has failed or timed out. A failure is named ahead of a timeout. A step left `not attempted`
      because clippy stopped the builds is not named: clippy is the cause.
    #>
    param([object[]]$Results)
    $Results = @($Results | Where-Object { $_.Detail -notlike 'not attempted:*' })
    foreach ($kind in @(@('FAIL', 'failed'), @('TIMEOUT', 'timed out'), @('KILLED', 'was killed'))) {
        $names = @($Results | Where-Object { $_.Status -eq $kind[0] } | ForEach-Object Check)
        if ($names.Count -gt 0) { return "$($names -join ', ') $($kind[1])" }
    }
    return $null
}

function Invoke-PrelandDocGate {
    <#
      .DESCRIPTION
      Runs ci-doc-gate.sh as CI does, but in the profile the other steps build in and through sccache, so it reuses
      their dependency artifacts. Restores the environment; returns the script's exit code and its output lines.
    #>
    param([string]$GateScript = (Join-Path $PSScriptRoot 'ci-doc-gate.sh'))
    $names = 'PANGLOSS_DOC_GATE_PROFILE', 'RUSTC_WRAPPER', 'SCCACHE_DIR', 'SCCACHE_CACHE_SIZE', 'SCCACHE_SERVER_PORT', 'SCCACHE_IDLE_TIMEOUT', 'SCCACHE_CLIENT_SIDE'
    $saved = @{}
    foreach ($name in $names) { $saved[$name] = [Environment]::GetEnvironmentVariable($name) }
    $lines = [System.Collections.Generic.List[string]]::new()
    try {
        $env:PANGLOSS_DOC_GATE_PROFILE = (Get-PgTestProfile -Mode 'check' -IsLinuxHost ([bool]$IsLinux) -InCi ([bool]$env:GITHUB_ACTIONS) -DebugProfile $false -Override "$env:PANGLOSS_TEST_PROFILE").Profile
        if ($env:PANGLOSS_SCCACHE -ne 'off') {
            try { $null = Use-Sccache }
            catch { throw "doc gate: sccache setup failed: $($_.Exception.Message) Set PANGLOSS_SCCACHE=off to build uncached on purpose." }
            # As in the other steps: rustc runs in this run's priority class, not the sccache server's.
            $env:SCCACHE_CLIENT_SIDE = '1'
        }
        Write-Host "[preland] bash rust/tools/ci-doc-gate.sh (profile $env:PANGLOSS_DOC_GATE_PROFILE, RUSTC_WRAPPER=$env:RUSTC_WRAPPER)" -ForegroundColor Cyan
        & bash $GateScript 2>&1 | ForEach-Object { $s = "$_"; Write-Host $s; $lines.Add($s) }
        $code = $LASTEXITCODE
    } finally {
        foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
    }
    [PSCustomObject]@{ ExitCode = $code; Lines = $lines }
}

if ($MyInvocation.InvocationName -eq '.') { return }

# A test run under preland fails, not only warns, when its test processes write too much to disk (see _test-tmp.ps1).
$env:PANGLOSS_TEST_DISK_STRICT = '1'

Assert-ScriptAndCwdAgreeOnWorktree -ScriptRoot $PSScriptRoot
$repoRoot = Get-RepoRoot
$rustRoot = Get-RustRoot
$overall = [Diagnostics.Stopwatch]::StartNew()
$results = [System.Collections.Generic.List[object]]::new()
function Add-Result {
    param([string]$Check, [string]$Status, [double]$Seconds, [string]$Detail, [double]$Queued = 0)
    $results.Add([PSCustomObject]@{ Check = $Check; Status = $Status; Seconds = [math]::Round($Seconds, 1); Queued = [math]::Round($Queued, 1); Detail = $Detail })
    if ($Status -ne 'PASS') {
        Remove-PrelandStepPass -TreeKey $treeKey -Check $Check
    } elseif ($Check -ne 'fmt' -and $Detail -notlike 'reused:*' -and $treeKey -and (Get-TreeKey) -eq $treeKey) {
        # A pass counts for this tree only while the tree, HEAD and base are still the ones the run started on.
        Save-PrelandStepPass -TreeKey $treeKey -Check $Check
    }
}

$keyEnvironment = Get-PrelandKeyEnvironment
function Get-TreeKey { Get-PrelandReceiptKey -RepoRoot $repoRoot -Base $Base -Full:$Full -All:$All -Environment $keyEnvironment }
$treeKey = Get-TreeKey

function Add-ReusedPass {
    <# .DESCRIPTION Adds the PASS row of a step that already passed on this tree and returns $true. #>
    param([string]$Check)
    if ($Force) { return $false }
    $ts = Find-PrelandStepPass -TreeKey $treeKey -Check $Check
    if (-not $ts) { return $false }
    Add-Result $Check 'PASS' 0 "reused: passed $ts on this tree"
    return $true
}

function Add-PgResult {
    param([string]$Check, $Run, [double]$Seconds, [string]$Detail)
    $queued = Get-SlotWaitSeconds $Run.Lines
    if ($Run.ExitCode -eq 0) { Add-Result $Check 'PASS' $Seconds $Detail $queued }
    elseif (Test-PrelandTimeoutExit $Run.ExitCode) { Add-Result $Check 'TIMEOUT' $Seconds (Get-PrelandTimeoutDetail $Run.Lines $Run.ExitCode) $queued }
    elseif ($fault = Get-PrelandChildFault -ExitCode $Run.ExitCode -Lines $Run.Lines) { Add-Result $Check 'KILLED' $Seconds $fault $queued }
    else { Add-Result $Check 'FAIL' $Seconds $Detail $queued }
}

$changes = Get-PrelandChangedPaths -RepoRoot $repoRoot -Base $Base
$forceAll = if ($All) { 'forced by -All' } elseif (-not $changes.Ok) { "forced: $($changes.Detail)" } else { '' }
Write-Host "[preland] $(if ($changes.Ok) { $changes.Detail } else { $changes.Detail + ' -- running every check' })" -ForegroundColor Cyan

$shared = @('machine', 'conformance', 'rust/Cargo.toml', 'rust/Cargo.lock', 'rust/rust-toolchain.toml', 'rust/tools/preland.ps1')
$pgCliRoots = $null
$pgCliLabel = ''
$pgCliForce = $forceAll
try {
    $pgCliClosure = @($script:PgCliGatePackages | ForEach-Object { Get-WorkspaceCrateClosure -RustRoot $rustRoot -RepoRoot $repoRoot -Package $_ } | Sort-Object -Unique)
    $pgCliRoots = $pgCliClosure + $script:PgCliGateInputs + $shared
    $pgCliLabel = "the $($pgCliClosure.Count)-crate closure of $($script:PgCliGatePackages -join ', '), $($script:PgCliGateInputs -join ', '), $($shared -join ', ')"
} catch {
    $pgCliRoots = @()
    if (-not $pgCliForce) { $pgCliForce = "forced: pg-cli crate closure unavailable ($($_.Exception.Message))" }
}
$conformanceFullRoots = @('rust/crates/pg-cli/', 'docs/formats/', 'rust/tools/run-conformance.sh', 'rust/tools/conformance-driver-overrides.targets',
    'rust/tools/known-conformance-divergences.txt', '.github/workflows/rust-gates.yml') + $shared
$fullRun = [bool]($Full -or $All)
$wsPackages = @(Get-WorkspacePackages -RustRoot $rustRoot -RepoRoot $repoRoot)
$selection = Get-PrelandSelection -ChangedPaths $changes.Paths -Packages $wsPackages -Full:$fullRun -ForceReason $forceAll -PgCliRoots $pgCliRoots `
    -ConformanceFullRoots $conformanceFullRoots -PgCliLabel $pgCliLabel
if ($fullRun -and $pgCliForce -and -not $forceAll) { $selection.PgCli = Get-PrelandGateDecision -ChangedPaths $changes.Paths -Roots $pgCliRoots -ForceReason $pgCliForce }
$cascadeGate = [PSCustomObject]@{ Run = $true; Reason = 'pg-cli-gates not selected' }
$pgCliGateArgs = $script:PgCliGateArgs
if ($selection.PgCli.Run) {
    $cascadeRoots = @()
    $cascadeForce = $pgCliForce
    try {
        $cascadeRoots = @($script:PgCliGateCascadePackages | ForEach-Object { Get-WorkspaceCrateClosure -RustRoot $rustRoot -RepoRoot $repoRoot -Package $_ } | Sort-Object -Unique) + $script:PgCliGateInputs + $shared
    } catch { if (-not $cascadeForce) { $cascadeForce = "forced: pg-foma closure unavailable ($($_.Exception.Message))" } }
    $cascadeGate = Get-PrelandGateDecision -ChangedPaths $changes.Paths -Roots $cascadeRoots -ForceReason $cascadeForce -RootsLabel "the closure of $($script:PgCliGateCascadePackages -join ', '), $($script:PgCliGateInputs -join ', '), $($shared -join ', ')"
    $pgCliGateArgs = Get-PgCliGateArgs -Cascade $cascadeGate.Run
    Write-Host "[preland] cascade/screen suites (pg-foma*): $(if ($cascadeGate.Run) { 'RUN' } else { 'SKIP' }) -- $($cascadeGate.Reason); pg-cli default set always runs; the merge queue runs everything" -ForegroundColor Cyan
}
$conformanceGate = $selection.Conformance
$conformanceFixturesGate = $selection.ConformanceFixtures
$pgCliGate = $selection.PgCli
$motifContractGate = Get-PrelandMotifContractGate -ChangedPaths $changes.Paths -ForceReason $forceAll -PgCliGatesRun $pgCliGate.Run
$wasmApiGate = Get-PrelandWasmApiGate -ChangedPaths $changes.Paths -ForceReason $forceAll
$wasmSizeGate = Get-PrelandWasmSizeGate -ChangedPaths $changes.Paths -ForceReason $forceAll
$focusedArgs = Get-PrelandFocusedArgs -Packages $selection.Focused -All:$selection.FocusedAll
Write-Host "[preland] $(if ($fullRun) { 'full' } else { 'light default (-Full adds the heavy gates the merge queue reruns)' })" -ForegroundColor Cyan

$toolTestAll = @(Get-ChildItem -Path (Join-Path $PSScriptRoot 'tests') -Filter '*.tests.ps1' | Sort-Object Name)
$toolGate = Get-PrelandToolTestSelection -ChangedPaths $changes.Paths -ForceReason $forceAll -ToolTestFiles $toolTestAll

if ($Plan) {
    Write-Host '[preland] plan (nothing is run):' -ForegroundColor Cyan
    Get-PrelandPlan -Gates @(
        [PSCustomObject]@{ Check = 'stats-manifest'; Run = $selection.StatsManifest; Reason = $(if ($selection.StatsManifest) { 'full run' } else { 'left to the merge queue (nextest reruns it); -Full runs it locally' }); PgArgs = @('-Mode', 'test', '-Package', 'pg-cli', '-TestTarget', 'stats_manifest_roundtrip') },
        [PSCustomObject]@{ Check = 'motif-contract'; Run = $motifContractGate.Run; Reason = $motifContractGate.Reason; PgArgs = $script:PrelandMotifContractArgs },
        [PSCustomObject]@{ Check = 'wasm-api'; Run = $wasmApiGate.Run; Reason = $wasmApiGate.Reason; PgArgs = $script:PrelandWasmApiBuildArgs },
        [PSCustomObject]@{ Check = 'wasm-size'; Run = $wasmSizeGate.Run; Reason = $wasmSizeGate.Reason; PgArgs = $script:PrelandWasmSizeBuildArgs },
        [PSCustomObject]@{ Check = 'pg-cli-gates'; Run = $pgCliGate.Run; Reason = $pgCliGate.Reason; PgArgs = $pgCliGateArgs },
        [PSCustomObject]@{ Check = 'conformance-fixtures-gate'; Run = $conformanceFixturesGate.Run; Reason = $conformanceFixturesGate.Reason; PgArgs = @('-Mode', 'test', '-Package', 'pg-parse', '-TestTarget', 'conformance_fixtures_gate') },
        [PSCustomObject]@{ Check = 'tool-tests'; Run = $toolGate.Run; Reason = "$($toolGate.Reason) ($($toolGate.Files.Count) of $($toolTestAll.Count) scripts)"; PgArgs = @() },
        [PSCustomObject]@{ Check = 'conformance'; Run = $conformanceGate.Run; Reason = $conformanceGate.Reason; PgArgs = @('-Mode', 'build', '-Package', 'pg-cli', '-TestOptBuild') },
        [PSCustomObject]@{ Check = 'focused-tests'; Run = (($selection.Focused.Count -gt 0 -or $selection.FocusedAll)); Reason = $(if (($selection.Focused.Count -gt 0 -or $selection.FocusedAll)) { "$(if ($selection.FocusedAll) { 'a global input changed: all default members' } else { 'changed crates and reverse dependencies: ' + ($selection.Focused -join ', ') })" } else { 'no non-FST crate changed' }) + $(if ($selection.QueueOwned.Count -gt 0) { "; queue-owned, not run: $($selection.QueueOwned -join ', ')" } else { '' }); PgArgs = $focusedArgs }
    ) | ForEach-Object { Write-Host "  $_" }
    exit 0
}

# The conformance driver is a .NET program that a background unit cannot find on its own; refuse before any long step (#1570).
if ($conformanceGate.Run -and -not $IsWindows) {
    $dotnetOnPath = Get-Command dotnet -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    $dotnetPath = if ($dotnetOnPath) { $item = Get-Item -LiteralPath $dotnetOnPath.Source; if ($item.LinkTarget) { $item.ResolveLinkTarget($true).FullName } else { $item.FullName } }
    $dotnet = Resolve-PrelandDotnetRoot -EnvRoot $env:DOTNET_ROOT -DotnetPath $dotnetPath -HomeDir $HOME
    if (-not $dotnet.Ok) {
        Write-Host '===== preland summary =====' -ForegroundColor Cyan
        Write-Host ("  {0,-8} {1,-12} {2,7}s  {3}" -f 'FAIL', 'conformance', 0, "$($dotnet.Detail) (nothing was run)") -ForegroundColor Red
        exit $script:ExitCodePrelandFailed
    }
    $env:DOTNET_ROOT = $dotnet.Root
    if (-not $dotnetOnPath) { $env:PATH = "$($dotnet.Root)$([IO.Path]::PathSeparator)$env:PATH" }
}

# Tool tests take no build slot and touch no cargo state, so they overlap the cargo checks.
$toolTestFiles = @($toolGate.Files)
$toolRun = $null
$toolPassedAt = if ($toolGate.Run -and -not $Force) { Find-PrelandStepPass -TreeKey $treeKey -Check 'tool-tests' }
if ($toolPassedAt) {
    Write-Host "[preland] tool-tests: reused, passed $toolPassedAt on this tree" -ForegroundColor Cyan
} elseif ($toolGate.Run) {
    $toolRun = Start-PrelandToolTests -Files $toolTestFiles -Throttle $ToolTestThrottle -RustRoot $rustRoot
    if ($toolRun.Problem) { Write-Host "[preland] tool-tests: not started: $($toolRun.Problem)" -ForegroundColor Red }
    else { Write-Host "[preland] tool-tests: $($toolTestFiles.Count) of $($toolTestAll.Count) script(s) started in parallel (throttle $ToolTestThrottle); $($toolGate.Reason)" -ForegroundColor Cyan }
} else {
    Write-Host "[preland] tool-tests: skipped; $($toolGate.Reason)" -ForegroundColor Cyan
}
$toolJob = if ($toolRun) { $toolRun.Job }

# Both gated checks read conformance/; $pinCommit is the oracle build (the `machine` gitlink), matched to a prebuilt driver.
$fixtureProblem = $null
$pinCommit = ((& git -C $repoRoot ls-files -s machine 2>$null) -split '\s+')[1]
if ($conformanceGate.Run -or $conformanceFixturesGate.Run) {
    $suite = Sync-ConformanceSuite -RepoRoot $repoRoot
    if (-not $suite.Ok) {
        $fixtureProblem = "conformance unavailable: $($suite.Detail)"
    } elseif ($suite.Mode -eq 'override') {
        $fixtureProblem = "HC_CONFORMANCE_SUITE is set, so the fixtures are not the ones conformance.commit pins and CI tests; unset it to run preland"
    }
}

# CI runs `cargo fmt --all -- --check` in rust/; pg.ps1 -Mode check applies rustfmt instead, so only this step sees an unformatted tree.
$sw = [Diagnostics.Stopwatch]::StartNew()
$fmtLines = @(& cargo fmt --all --manifest-path (Join-Path $rustRoot 'Cargo.toml') -- --check 2>&1 | ForEach-Object { "$_" })
$fmt = Get-PrelandFmtVerdict -Lines $fmtLines -ExitCode $LASTEXITCODE
if (-not $fmt.Ok) { $fmtLines | Select-Object -First 40 | ForEach-Object { Write-Host $_ } }
Add-Result 'fmt' $(if ($fmt.Ok) { 'PASS' } else { 'FAIL' }) $sw.Elapsed.TotalSeconds $fmt.Detail

$sw = [Diagnostics.Stopwatch]::StartNew()
$fmtStops = -not $fmt.Ok -and -not $KeepGoing
if ($fmtStops) {
    # Nothing that compiles starts on a tree CI's fmt job already refuses.
    Add-Result 'clippy' 'NOT RUN' 0 'NOT RUN: fmt failed'
    $compiles = $false
    $notRunStatus = 'NOT RUN'
    $notRunCause = 'fmt failed'
} elseif (Add-ReusedPass 'clippy') {
    $compiles = $true
} else {
    $check = Invoke-PrelandPg -PgArgs @('-Mode', 'check')
    Add-PgResult 'clippy' $check $sw.Elapsed.TotalSeconds "pg.ps1 -Mode check exit $($check.ExitCode)"
    # A slot timeout or a kill stops preland like a failure but is reported as its own cause, so the rest are not blamed on clippy.
    $checkTimedOut = Test-PrelandTimeoutExit $check.ExitCode
    $checkKilled = [bool](Get-PrelandChildFault -ExitCode $check.ExitCode -Lines $check.Lines)
    $compiles = ($check.ExitCode -eq 0) -or ($KeepGoing -and -not $checkTimedOut)
    $notRunStatus = if ($checkTimedOut) { 'SKIPPED' } elseif ($checkKilled) { 'NOT RUN' } else { 'FAIL' }
    $notRunCause = if ($checkTimedOut) { 'clippy timed out waiting for a build slot (a TIMEOUT, not a check failure)' } elseif ($checkKilled) { 'clippy was killed' } else { 'clippy failed' }
}

# CI's lint job also runs rust/tools/ci-doc-gate.sh (comment hygiene, rustdoc, stderr ratchet, oversized files, service types); one script, run here as CI runs it.
$sw = [Diagnostics.Stopwatch]::StartNew()
if (Add-ReusedPass 'ci-doc-gate') {
} elseif ($compiles) {
    $docGate = Invoke-PrelandDocGate
    $docGateExit = $docGate.ExitCode
    $docFault = Get-PrelandChildFault -ExitCode $docGateExit -Lines $docGate.Lines
    if ($docFault) { Add-Result 'ci-doc-gate' 'KILLED' $sw.Elapsed.TotalSeconds $docFault }
    else { Add-Result 'ci-doc-gate' $(if ($docGateExit -eq 0) { 'PASS' } else { 'FAIL' }) $sw.Elapsed.TotalSeconds "rust/tools/ci-doc-gate.sh, the script CI's lint job runs, exit $docGateExit" }
} else {
    Add-Result 'ci-doc-gate' $notRunStatus 0 "not attempted: $notRunCause"
}

$sw = [Diagnostics.Stopwatch]::StartNew()
if (Add-ReusedPass 'source-guards') {
} elseif ($compiles) {
    $guards = Invoke-PrelandPg -PgArgs @('-Mode', 'test', '-Package', 'pg-repo-guards')
    Add-PgResult 'source-guards' $guards $sw.Elapsed.TotalSeconds "CI source and dependency guards exit $($guards.ExitCode)"
} else {
    Add-Result 'source-guards' $notRunStatus 0 "not attempted: $notRunCause"
}

$sw = [Diagnostics.Stopwatch]::StartNew()
if (-not $selection.StatsManifest) {
    Add-Result 'stats-manifest' 'SKIPPED' 0 'left to the merge queue (nextest reruns it); -Full runs it locally'
} elseif (Add-ReusedPass 'stats-manifest') {
} elseif ($compiles) {
    $manifest = Invoke-PrelandPg -PgArgs @('-Mode', 'test', '-Package', 'pg-cli', '-TestTarget', 'stats_manifest_roundtrip')
    Add-PgResult 'stats-manifest' $manifest $sw.Elapsed.TotalSeconds "writer/reader compatibility and identity controls exit $($manifest.ExitCode)"
} else {
    Add-Result 'stats-manifest' $notRunStatus 0 "not attempted: $notRunCause"
}

$sw = [Diagnostics.Stopwatch]::StartNew()
if (-not $motifContractGate.Run) {
    Add-Result 'motif-contract' 'SKIPPED' 0 $motifContractGate.Reason
} elseif (Add-ReusedPass 'motif-contract') {
} elseif ($compiles) {
    $motif = Invoke-PrelandPg -PgArgs $script:PrelandMotifContractArgs
    Add-PgResult 'motif-contract' $motif $sw.Elapsed.TotalSeconds "$($motifContractGate.Reason); pg-cli motif_contract with foma-tools, as CI's FST job runs it; exit $($motif.ExitCode)"
} else {
    Add-Result 'motif-contract' $notRunStatus 0 "not attempted: $notRunCause"
}

function Invoke-PrelandWasmBuild {
    param(
        [Parameter(Mandatory)][string]$Check,
        [Parameter(Mandatory)][string]$GateReason,
        [Parameter(Mandatory)][string[]]$PgArgs,
        [Parameter(Mandatory)][string]$RustRoot,
        [Parameter(Mandatory)][Diagnostics.Stopwatch]$Stopwatch,
        [switch]$Release
    )
    $wasmBuild = Invoke-PrelandPg -PgArgs $PgArgs
    $queued = Get-SlotWaitSeconds $wasmBuild.Lines
    $buildOutcome = Get-PrelandBuildOutcome -ExitCode $wasmBuild.ExitCode -Lines $wasmBuild.Lines
    if ($buildOutcome.Status -eq 'KILLED') {
        Add-Result $Check 'KILLED' $Stopwatch.Elapsed.TotalSeconds $buildOutcome.Detail $queued
        return $null
    }
    if ($buildOutcome.Status -eq 'TIMEOUT') {
        Add-Result $Check 'TIMEOUT' $Stopwatch.Elapsed.TotalSeconds $buildOutcome.Detail $queued
        return $null
    }
    if ($buildOutcome.Status -eq 'FAIL') {
        Add-Result $Check 'FAIL' $Stopwatch.Elapsed.TotalSeconds "$GateReason; pg-wasm wasm32 build failed (pg.ps1 exit $($wasmBuild.ExitCode))" $queued
        return $null
    }
    $wasmPath = Get-PgWasmFromBuildOutput -Lines $wasmBuild.Lines -RustRoot $RustRoot -Release:$Release
    if (-not $wasmPath -or -not (Test-Path -LiteralPath $wasmPath)) {
        Add-Result $Check 'FAIL' $Stopwatch.Elapsed.TotalSeconds "$GateReason; built, but pg_wasm.wasm not found (resolved: '$wasmPath')" $queued
        return $null
    }
    return [PSCustomObject]@{ WasmPath = $wasmPath; Queued = $queued }
}

$sw = [Diagnostics.Stopwatch]::StartNew()
if (-not $wasmApiGate.Run) {
    Add-Result 'wasm-api' 'SKIPPED' 0 $wasmApiGate.Reason
} elseif (Add-ReusedPass 'wasm-api') {
} elseif (-not $compiles) {
    Add-Result 'wasm-api' $notRunStatus 0 "not attempted: $notRunCause"
} else {
    $prereq = Test-WasmApiPrereqs -RustRoot $rustRoot
    if (-not $prereq.Ok) {
        Write-Host "[preland] wasm-api prerequisites missing: $($prereq.Detail)" -ForegroundColor Red
        Add-Result 'wasm-api' 'FAIL' $sw.Elapsed.TotalSeconds "$($wasmApiGate.Reason); $($prereq.Detail)"
    } else {
        $built = Invoke-PrelandWasmBuild -Check 'wasm-api' -GateReason $wasmApiGate.Reason -PgArgs $script:PrelandWasmApiBuildArgs -RustRoot $rustRoot -Stopwatch $sw
        if ($built) {
            $tmpPkg = Join-Path ([IO.Path]::GetTempPath()) "pg-wasm-api-$PID-$([guid]::NewGuid().ToString('N'))"
            $null = New-Item -ItemType Directory -Force -Path $tmpPkg
            try {
                Write-Host "[preland] wasm-bindgen $($built.WasmPath) --target nodejs --out-dir $tmpPkg" -ForegroundColor Cyan
                $bindgenLines = @(& wasm-bindgen $built.WasmPath --target nodejs --out-dir $tmpPkg 2>&1 | ForEach-Object { "$_" })
                $bindgenExit = $LASTEXITCODE
                if ($bindgenExit -ne 0) {
                    $bindgenLines | ForEach-Object { Write-Host $_ }
                    $tail = ($bindgenLines | Where-Object { $_.Trim() } | Select-Object -Last 3) -join ' | '
                    Add-Result 'wasm-api' 'FAIL' $sw.Elapsed.TotalSeconds "$($wasmApiGate.Reason); wasm-bindgen failed (exit $bindgenExit; expected 0.2.126: cargo install wasm-bindgen-cli --version 0.2.126 --locked): $tail" $built.Queued
                } else {
                    Write-Host "[preland] node rust/tools/check-wasm-api.js $tmpPkg" -ForegroundColor Cyan
                    $apiLines = @(& node (Join-Path $PSScriptRoot 'check-wasm-api.js') $tmpPkg 2>&1 | ForEach-Object { "$_" })
                    $apiExit = $LASTEXITCODE
                    $apiLines | ForEach-Object { Write-Host $_ }
                    if ($apiExit -ne 0) {
                        $tail = ($apiLines | Where-Object { $_.Trim() } | Select-Object -First 2) -join ' | '
                        Add-Result 'wasm-api' 'FAIL' $sw.Elapsed.TotalSeconds "$($wasmApiGate.Reason); check-wasm-api.js failed (exit $apiExit): $tail" $built.Queued
                    } else {
                        Add-Result 'wasm-api' 'PASS' $sw.Elapsed.TotalSeconds "$($wasmApiGate.Reason); check-wasm-api.js passed" $built.Queued
                    }
                }
            } finally {
                Remove-Item -LiteralPath $tmpPkg -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
    }
}

$sw = [Diagnostics.Stopwatch]::StartNew()
if (-not $wasmSizeGate.Run) {
    Add-Result 'wasm-size' 'SKIPPED' 0 $wasmSizeGate.Reason
} elseif (Add-ReusedPass 'wasm-size') {
} elseif (-not $compiles) {
    Add-Result 'wasm-size' $notRunStatus 0 "not attempted: $notRunCause"
} else {
    $prereq = Test-WasmSizePrereqs -RustRoot $rustRoot
    if (-not $prereq.Ok) {
        Write-Host "[preland] wasm-size prerequisites missing: $($prereq.Detail)" -ForegroundColor Red
        Add-Result 'wasm-size' 'FAIL' $sw.Elapsed.TotalSeconds "$($wasmSizeGate.Reason); $($prereq.Detail)"
    } else {
        $built = Invoke-PrelandWasmBuild -Check 'wasm-size' -GateReason $wasmSizeGate.Reason -PgArgs $script:PrelandWasmSizeBuildArgs -RustRoot $rustRoot -Stopwatch $sw -Release
        if ($built) {
            $tmpSize = Join-Path ([IO.Path]::GetTempPath()) "pg-wasm-size-$PID-$([guid]::NewGuid().ToString('N'))"
            $savedSizeDir = $env:PANGLOSS_WASM_SIZE_DIR
            $savedWasmRaw = $env:PANGLOSS_WASM_RAW
            Push-Location $rustRoot
            try {
                $env:PANGLOSS_WASM_SIZE_DIR = $tmpSize
                $env:PANGLOSS_WASM_RAW = $built.WasmPath
                Write-Host "[preland] bash tools/wasm-size-budget.sh check (raw: $($built.WasmPath))" -ForegroundColor Cyan
                $sizeLines = @(& bash (Join-Path $PSScriptRoot 'wasm-size-budget.sh') 'check' 2>&1 | ForEach-Object { $s = "$_"; Write-Host $s; $s })
                $sizeExit = $LASTEXITCODE
                if ($sizeExit -ne 0) {
                    $tail = ($sizeLines | Where-Object { $_.Trim() } | Select-Object -Last 3) -join ' | '
                    Add-Result 'wasm-size' 'FAIL' $sw.Elapsed.TotalSeconds "$($wasmSizeGate.Reason); wasm-size-budget.sh check failed (exit $sizeExit): $tail" $built.Queued
                } else {
                    $okLine = ($sizeLines | Where-Object { $_ -match '^ok:' } | Select-Object -Last 1)
                    $summary = if ($okLine) { $okLine.Trim() } else { 'wasm-size-budget.sh check passed' }
                    Add-Result 'wasm-size' 'PASS' $sw.Elapsed.TotalSeconds "$($wasmSizeGate.Reason); $summary" $built.Queued
                }
            } finally {
                Pop-Location
                $env:PANGLOSS_WASM_SIZE_DIR = $savedSizeDir
                $env:PANGLOSS_WASM_RAW = $savedWasmRaw
                Remove-Item -LiteralPath $tmpSize -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
    }
}

$sw = [Diagnostics.Stopwatch]::StartNew()
if (-not $pgCliGate.Run) {
    Add-Result 'pg-cli-gates' 'SKIPPED' 0 $pgCliGate.Reason
} elseif (Add-ReusedPass 'pg-cli-gates') {
} elseif ($compiles) {
    $cliGates = Invoke-PrelandPg -PgArgs $pgCliGateArgs
    Add-PgResult 'pg-cli-gates' $cliGates $sw.Elapsed.TotalSeconds "$($pgCliGate.Reason); CI FST features, ci profile exit $($cliGates.ExitCode)"
} else {
    Add-Result 'pg-cli-gates' $notRunStatus 0 "not attempted: $notRunCause"
}

$sw = [Diagnostics.Stopwatch]::StartNew()
if (-not $conformanceFixturesGate.Run) {
    Add-Result 'conformance-fixtures-gate' 'SKIPPED' 0 $conformanceFixturesGate.Reason
} elseif ($fixtureProblem) {
    Add-Result 'conformance-fixtures-gate' 'FAIL' 0 $fixtureProblem
} elseif (Add-ReusedPass 'conformance-fixtures-gate') {
} elseif ($compiles) {
    $fixturesRun = Invoke-PrelandPg -PgArgs @('-Mode', 'test', '-Package', 'pg-parse', '-TestTarget', 'conformance_fixtures_gate')
    Add-PgResult 'conformance-fixtures-gate' $fixturesRun $sw.Elapsed.TotalSeconds "$($conformanceFixturesGate.Reason); exit $($fixturesRun.ExitCode)"
} else {
    Add-Result 'conformance-fixtures-gate' $notRunStatus 0 "not attempted: $notRunCause"
}

$sw = [Diagnostics.Stopwatch]::StartNew()
if (-not $selection.WordmakerParity) {
    Add-Result 'wordmaker-parity' 'SKIPPED' 0 'no analysis crate changed; the merge queue nextest runs it (pg-analyzer changes run it here via focused-tests)'
} elseif (Add-ReusedPass 'wordmaker-parity') {
} elseif ($compiles) {
    $parity = Invoke-PrelandPg -PgArgs @('-Mode', 'test', '-Package', 'pg-analyzer', '-TestTarget', 'wordmaker_parity')
    Add-PgResult 'wordmaker-parity' $parity $sw.Elapsed.TotalSeconds "pinned reference and negative controls exit $($parity.ExitCode)"
} else {
    Add-Result 'wordmaker-parity' $notRunStatus 0 "not attempted: $notRunCause"
}

if (-not $conformanceGate.Run) {
    Add-Result 'conformance' 'SKIPPED' 0 $conformanceGate.Reason
} elseif ($fixtureProblem) {
    Add-Result 'conformance' 'FAIL' 0 $fixtureProblem
} elseif (Add-ReusedPass 'conformance') {
} elseif (-not $compiles) {
    Add-Result 'conformance' $notRunStatus 0 "not attempted: $notRunCause, so pangloss cannot be built"
} else {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $verdict = $null
    $timeoutVerdict = $null
    $killedVerdict = $null
    $build = $null
    $driverJobs = if ($Jobs -gt 0) { $Jobs } else { 4 }
    $driver = Find-PinMatchedConformanceDriver -PinCommit $pinCommit -Jobs $driverJobs
    if (-not $driver.Ok) {
        $verdict = $driver.Detail
    } else {
        $previousExtra = $env:PANGLOSS_EXTRA_ARGS
        $env:PANGLOSS_EXTRA_ARGS = '--bin pangloss'
        try {
            $build = Invoke-PrelandPg -PgArgs @('-Mode', 'build', '-Package', 'pg-cli', '-TestOptBuild')
        } finally {
            $env:PANGLOSS_EXTRA_ARGS = $previousExtra
        }
        $pangloss = Get-PanglossFromBuildOutput -Lines $build.Lines -RustRoot $rustRoot
        $buildOutcome = Get-PrelandBuildOutcome -ExitCode $build.ExitCode -Lines $build.Lines
        if ($buildOutcome.Status -eq 'KILLED') {
            $killedVerdict = $buildOutcome.Detail
        } elseif ($buildOutcome.Status -eq 'TIMEOUT') {
            $timeoutVerdict = $buildOutcome.Detail
        } elseif ($buildOutcome.Status -eq 'FAIL') {
            $verdict = $buildOutcome.Detail
        } elseif (-not $pangloss -or -not (Test-Path -LiteralPath $pangloss)) {
            $verdict = "built, but the build output named no pangloss that exists (resolved: '$pangloss')"
        } else {
            Write-Host "[preland] conformance: pangloss $pangloss (written $((Get-Item -LiteralPath $pangloss).LastWriteTimeUtc.ToString('u'))); driver $($driver.ExePath)" -ForegroundColor Cyan
            $driverRun = Invoke-PrelandInTestTempRoot -FilePath $driver.ExePath -ArgumentList @('--fixtures', (Join-Path $repoRoot 'conformance'),
                '--adapter', "$pangloss batch {grammar} {words} --out {output}", '--capabilities', 'phonology')
            if ($driverRun.Result) { $driverRun.Result.Lines | Where-Object { $_ -notmatch '^\[PASS\]' } | ForEach-Object { Write-Host "  $_" } }
            $killedVerdict = Get-PrelandDriverFault -DriverRun $driverRun
            $known = Get-KnownConformanceDivergences -Path (Join-Path $PSScriptRoot 'known-conformance-divergences.txt')
            $graded = Get-PrelandDriverVerdict -DriverRun $driverRun -Known $known
            if ($killedVerdict) { }
            elseif ($graded.Ok) { Add-Result 'conformance' 'PASS' $sw.Elapsed.TotalSeconds "$($conformanceGate.Reason); $($graded.Detail)" (Get-SlotWaitSeconds $build.Lines) }
            else { $verdict = $graded.Detail }
        }
    }
    if ($killedVerdict) { Add-Result 'conformance' 'KILLED' $sw.Elapsed.TotalSeconds $killedVerdict }
    elseif ($timeoutVerdict) { Add-Result 'conformance' 'TIMEOUT' $sw.Elapsed.TotalSeconds $timeoutVerdict (Get-SlotWaitSeconds $build.Lines) }
    elseif ($verdict) { Add-Result 'conformance' 'FAIL' $sw.Elapsed.TotalSeconds "$($conformanceGate.Reason); $verdict" $(if ($build) { Get-SlotWaitSeconds $build.Lines } else { 0 }) }
}

function Add-ToolTestResult {
    if (-not $toolGate.Run) {
        Add-Result 'tool-tests' 'SKIPPED' 0 $toolGate.Reason
    } elseif ($toolPassedAt) {
        Add-Result 'tool-tests' 'PASS' 0 "reused: passed $toolPassedAt on this tree"
    } else {
        $run = Complete-PrelandToolTests -Started $toolRun
        foreach ($f in @($run.Results | Where-Object { $_.ExitCode -ne 0 })) {
            Write-Host "=== FAILED tool test: $($f.File) (exit $($f.ExitCode)) ===" -ForegroundColor Red
            Write-Host $f.Output
        }
        $verdict = Get-PrelandToolVerdict -Run $run -Expected $toolTestFiles.Count -PassDetail "of $($toolTestAll.Count) script(s); $($toolGate.Reason)"
        Add-Result 'tool-tests' $verdict.Status $run.Seconds $verdict.Detail
    }
}

# A verdict already in counts against focused-tests; tool tests still running are not waited for here.
$toolsReported = -not $toolJob -or $toolJob.State -notin 'NotStarted', 'Running'
if ($toolsReported) { Add-ToolTestResult }

# Last, because it is the longest default step and a run that has already failed must be rerun anyway.
$sw = [Diagnostics.Stopwatch]::StartNew()
$stopReason = if ($KeepGoing) { $null } elseif ($fmtStops) { 'fmt failed' } else { Get-PrelandStopReason -Results $results }
if (-not ($selection.Focused.Count -gt 0 -or $selection.FocusedAll)) {
    Add-Result 'focused-tests' 'SKIPPED' 0 $(if ($selection.QueueOwned.Count -gt 0) { "only queue-owned FST crates changed ($($selection.QueueOwned -join ', ')); the merge queue's FST job tests them, -Full runs them here" } else { 'no workspace crate changed' })
} elseif (Add-ReusedPass 'focused-tests') {
} elseif ($stopReason) {
    Add-Result 'focused-tests' 'NOT RUN' 0 "NOT RUN: $stopReason"
} elseif ($compiles) {
    $focused = Invoke-PrelandPg -PgArgs $focusedArgs
    $queueNote = if ($selection.QueueOwned.Count -gt 0) { "; queue-owned, not run: $($selection.QueueOwned -join ', ')" } else { '' }
    Add-PgResult 'focused-tests' $focused $sw.Elapsed.TotalSeconds "$(if ($selection.FocusedAll) { 'a global input changed: all default members' } else { 'changed crates and reverse dependencies: ' + ($selection.Focused -join ', ') })$queueNote; exit $($focused.ExitCode)"
} else {
    Add-Result 'focused-tests' $notRunStatus 0 "not attempted: $notRunCause"
}

if (-not $toolsReported) { Add-ToolTestResult }

Write-Host ''
Write-Host '===== preland summary =====' -ForegroundColor Cyan
foreach ($r in $results) {
    $color = switch ($r.Status) { 'PASS' { 'Green' } 'SKIPPED' { 'Yellow' } default { 'Red' } }
    $queued = if ($r.Queued -gt 0) { " ($($r.Queued)s of it queued for a build slot)" } else { '' }
    Write-Host ("  {0,-8} {1,-12} {2,7}s  {3}{4}" -f $r.Status, $r.Check, $r.Seconds, $r.Detail, $queued) -ForegroundColor $color
}
$failures = @($results | Where-Object { $_.Status -eq 'FAIL' })
$timeouts = @($results | Where-Object { $_.Status -eq 'TIMEOUT' })
$notRun = @($results | Where-Object { $_.Status -eq 'NOT RUN' })
$killed = @($results | Where-Object { $_.Status -eq 'KILLED' })
Write-Host ("preland: {0} check(s), {1} failed, {2} timed out, {3} skipped, {4} not run, {5}s wall" -f $results.Count, $failures.Count, $timeouts.Count, @($results | Where-Object { $_.Status -eq 'SKIPPED' }).Count, $notRun.Count, [math]::Round($overall.Elapsed.TotalSeconds, 1)) -ForegroundColor $(if ($failures.Count) { 'Red' } elseif ($timeouts.Count) { 'Magenta' } else { 'Green' })
if ($notRun.Count -gt 0) { Write-Host "preland: INCOMPLETE, not run: $(($notRun | ForEach-Object Check) -join ', '). Fix the failure and rerun, or use -KeepGoing to run everything." -ForegroundColor Red }
if ($killed.Count -gt 0) { Write-Host "preland: killed, not failed: $(($killed | ForEach-Object Check) -join ', '). Free memory, or run it under stile run or in its own unit, and rerun." -ForegroundColor Magenta }
if ($timeouts.Count -gt 0) { Write-Host 'preland: stopped by a wait timeout, not a check failure; rerun when build slots free up.' -ForegroundColor Magenta }
exit (Get-PrelandExitCode -Results $results)
