<#
  .DESCRIPTION
  Covers the decisions inside rust/tools/preland.ps1 that decide whether a check runs and whether a
  conformance driver run passes: path gating and driver grading.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\preland.ps1"

Test-Case 'a directory root matches a path under it and an exact root matches only itself' {
    Assert-Equal 'conformance-staging/edge-cases/x/words.yaml' (Test-PrelandPathTrigger -ChangedPaths @('README.md', 'conformance-staging/edge-cases/x/words.yaml') -Roots @('conformance-staging/'))
    Assert-Equal 'machine' (Test-PrelandPathTrigger -ChangedPaths @('machine') -Roots @('machine'))
    Assert-True ($null -eq (Test-PrelandPathTrigger -ChangedPaths @('machine-notes.md') -Roots @('machine'))) 'an exact root must not prefix-match'
    Assert-True ($null -eq (Test-PrelandPathTrigger -ChangedPaths @('rust/crates/pg-cli-extra/a.rs') -Roots @('rust/crates/pg-cli/'))) 'a directory root must not match a sibling with the same prefix'
}

Test-Case 'a gated check skips with the roots it watched, runs naming its trigger, and runs when forced' {
    $skip = Get-PrelandGateDecision -ChangedPaths @('docs/notes.md') -Roots @('conformance-staging/')
    Assert-False $skip.Run 'unrelated change must skip'
    Assert-True ($skip.Reason -match 'conformance-staging/') 'skip reason must name what was watched'
    $run = Get-PrelandGateDecision -ChangedPaths @('conformance-staging/a/words.yaml') -Roots @('conformance-staging/')
    Assert-True $run.Run
    Assert-True ($run.Reason -match 'words.yaml') 'run reason must name the triggering path'
    $forced = Get-PrelandGateDecision -ChangedPaths @() -Roots @('conformance-staging/') -ForceReason 'forced by -All'
    Assert-True $forced.Run 'a force reason must run the check with no changed path'
}

function Get-FakeToolTests { param([string[]]$Names = @('pg-a.tests.ps1', 'release-prepare.tests.ps1', 'release-tag.tests.ps1')) @($Names | ForEach-Object { [PSCustomObject]@{ Name = $_ } }) }

Test-Case 'a source change doctest-off reads selects that script alone; with another hit the whole pass runs' {
    $files = Get-FakeToolTests -Names 'pg-a.tests.ps1', 'doctest-off.tests.ps1'
    $alone = Get-PrelandToolTestSelection -ChangedPaths @('rust/crates/pg-ffi/src/lib.rs') -ToolTestFiles $files
    Assert-Equal 'doctest-off.tests.ps1' (@($alone.Files).Name -join ',')
    $both = Get-PrelandToolTestSelection -ChangedPaths @('rust/crates/pg-ffi/src/lib.rs', 'rust/tools/pg.ps1') -ToolTestFiles $files
    Assert-Equal 2 @($both.Files).Count
}

Test-Case 'a Rust-only diff skips tool-tests; CI still runs them all' {
    $d = Get-PrelandToolTestSelection -ChangedPaths @('rust/crates/pg-parse/src/lib.rs', 'docs/notes.md', 'CHANGELOG.md') -ToolTestFiles (Get-FakeToolTests)
    Assert-False $d.Run 'a crate source change cannot break a tool script'
    Assert-Equal 0 @($d.Files).Count
    Assert-True ($d.Reason -match 'Windows job') 'the skip reason names the CI job that still runs them'
}

Test-Case 'a change to what a tool test reads runs tool-tests without the slow release scripts' {
    foreach ($path in 'rust/tools/pg.ps1', '.github/workflows/rust-ci.yml', 'AGENTS.md', 'rust/Cargo.lock', 'rust/crates/pg-foma/tests/a.rs', 'rust/crates/pg-cli/Cargo.toml') {
        $d = Get-PrelandToolTestSelection -ChangedPaths @($path) -ToolTestFiles (Get-FakeToolTests)
        Assert-True $d.Run "$path must run tool-tests"
        Assert-Equal 'pg-a.tests.ps1' (@($d.Files).Name -join ',') "$path must not pull the slow release scripts"
        Assert-True ($d.Reason -match [regex]::Escape($path)) 'reason names the trigger'
    }
    Assert-False (Get-PrelandToolTestSelection -ChangedPaths @('rust/crates/pg-foma/src/lib.rs') -ToolTestFiles (Get-FakeToolTests)).Run 'crate src is not read by a tool test'
}

Test-Case 'release tooling and the shared harness bring the slow release scripts back; a force runs every script' {
    foreach ($path in 'rust/tools/release.ps1', 'rust/tools/tests/release-tag.tests.ps1', 'rust/tools/tests/_release-fixture.ps1', 'rust/tools/tests/_test-harness.ps1') {
        $d = Get-PrelandToolTestSelection -ChangedPaths @($path) -ToolTestFiles (Get-FakeToolTests)
        Assert-Equal 3 @($d.Files).Count "$path must run every script"
    }
    $f = Get-PrelandToolTestSelection -ChangedPaths @() -ForceReason 'forced by -All' -ToolTestFiles (Get-FakeToolTests)
    Assert-True ($f.Run -and @($f.Files).Count -eq 3) 'a force runs everything'
}

# Repo-relative paths the tool-test scripts name in repo-rooted Join-Path calls, plus the calls it cannot resolve.
function Get-PathExprRel($e, $real) {
    # returns @{ Real; Rel; Known }
    if ($e -is [System.Management.Automation.Language.ParenExpressionAst]) {
        $c = $e.Pipeline.PipelineElements | Select-Object -First 1
        if ($c -is [System.Management.Automation.Language.CommandAst] -and $c.GetCommandName() -in 'Join-Path','Resolve-Path') { return Get-PathJoinRel $c $real }
        return @{ Real = $false; Rel = ''; Known = $true }
    }
    if ($e -is [System.Management.Automation.Language.VariableExpressionAst]) {
        return @{ Real = ($real -contains $e.VariablePath.UserPath.Split(':')[-1]); Rel = ''; Known = $true }
    }
    if ($e -is [System.Management.Automation.Language.StringConstantExpressionAst] -or $e -is [System.Management.Automation.Language.ExpandableStringExpressionAst]) {
        $v = $e.Value.Replace('\', '/')
        $m = [regex]::Match($v, '^\$\{?([\w:]+)\}?(.*)$')
        if ($m.Success) { $isReal = $real -contains $m.Groups[1].Value.Split(':')[-1]; $rest = $m.Groups[2].Value }
        else { $isReal = $false; $rest = $v }
        if ($rest -match '\$') { return @{ Real = $isReal; Rel = ''; Known = $false } }
        $rest = ($rest.TrimStart('/') -replace '^(\.\./)+', '' ).Trim('/')
        return @{ Real = $isReal; Rel = $rest; Known = $true; Literal = (-not $m.Success) }
    }
    return @{ Real = $false; Rel = ''; Known = $false; Unknown = $true }
}
function Get-PathJoinRel($cmd, $real) {
    $els = @($cmd.CommandElements | Select-Object -Skip 1 | Where-Object { $_ -isnot [System.Management.Automation.Language.CommandParameterAst] })
    if ($els.Count -eq 0) { return @{ Real = $false; Rel = ''; Known = $true } }
    $base = Get-PathExprRel $els[0] $real
    if ($cmd.GetCommandName() -eq 'Resolve-Path') { return $base }
    $rel = $base.Rel; $known = $base.Known
    foreach ($e in $els | Select-Object -Skip 1) {
        $r = Get-PathExprRel $e $real
        if (-not $r.Known -or $r.Real -or ($e -isnot [System.Management.Automation.Language.StringConstantExpressionAst] -and $e -isnot [System.Management.Automation.Language.ExpandableStringExpressionAst])) { $known = $false; continue }
        $rel = if ($rel) { "$rel/$($r.Rel)" } else { $r.Rel }
    }
    return @{ Real = $base.Real; Rel = $rel; Known = $known }
}
function Get-ToolTestRepoReads {
    param([string]$TestsDir, [string]$RepoRoot)
    $bases = @($RepoRoot, (Join-Path $RepoRoot 'rust'), (Join-Path (Join-Path $RepoRoot 'rust') 'tools'), $TestsDir)
    $reads = [System.Collections.Generic.List[object]]::new()
    foreach ($f in Get-ChildItem $TestsDir -Filter *.ps1) {
        $ast = [System.Management.Automation.Language.Parser]::ParseFile($f.FullName, [ref]$null, [ref]$null)
        $real = @('PSScriptRoot', 'repoRoot')
        do {
            $n = $real.Count
            foreach ($a in $ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.AssignmentStatementAst] -and $x.Left -is [System.Management.Automation.Language.VariableExpressionAst] }, $true)) {
                $name = $a.Left.VariablePath.UserPath.Split(':')[-1]
                if ($real -contains $name) { continue }
                $rt = $a.Right.Extent.Text
                if (($real | Where-Object { $rt -match ('\$\{?(\w+:)?' + $_ + '\b') }) -or $rt -match 'Get-RepoRoot') { $real += $name }
            }
        } while ($real.Count -gt $n)
        $nested = @{}
        $joins = $ast.FindAll({ param($x) $x -is [System.Management.Automation.Language.CommandAst] -and $x.GetCommandName() -eq 'Join-Path' }, $true)
        foreach ($c in $joins) {
            $first = @($c.CommandElements | Select-Object -Skip 1)[0]
            if ($first -is [System.Management.Automation.Language.ParenExpressionAst]) { $inner = $first.Pipeline.PipelineElements[0]; if ($inner -is [System.Management.Automation.Language.CommandAst]) { $nested[$inner.Extent.StartOffset] = 1 } }
        }
        foreach ($c in $joins) {
            if ($nested.ContainsKey($c.Extent.StartOffset)) { continue }
            $r = Get-PathJoinRel $c $real
            if (-not $r.Real) { continue }
            if (-not $r.Known) { $reads.Add([PSCustomObject]@{ Script = $f.Name; Unresolved = $c.Extent.Text; Paths = @() }); continue }
            $hits = @()
            foreach ($b in $bases) {
                $full = [IO.Path]::GetFullPath((Join-Path $b $r.Rel))
                $fullN = $full.Replace('\', '/'); $rootN = $RepoRoot.Replace('\', '/').TrimEnd('/')
                if ($fullN.StartsWith($rootN + '/') -and (Test-Path -LiteralPath $full)) { $hits += $fullN.Substring($rootN.Length + 1) }
            }
            $reads.Add([PSCustomObject]@{ Script = $f.Name; Unresolved = ''; Paths = @($hits | Sort-Object -Unique) })
        }
    }
    return @($reads)
}

# Scripts whose Join-Path calls build part of the path at run time; each needs the reason it is safe.
$script:ToolTestUnresolvedReads = @{
    'calibration-pmc.tests.ps1'              = 'names files inside its own temp directory'
    'calibration-set.tests.ps1'              = 'names files inside its own temp directory'
    'doctest-off.tests.ps1'                  = 'reads crates/*/Cargo.toml (crate pattern) and the src of doctest = false libraries, which it asserts are in PrelandDoctestOffRoots'
    'preland-guards.tests.ps1'               = 'reads rust/crates/pg-cli/tests/*, covered by the crate tests/ pattern'
    'preland-tool-temp.tests.ps1'            = 'makes and removes its own scratch folder under rust/target'
    'preland.tests.ps1'                      = 'machine/<project> and conformance driver paths: machine is a conformance input, not a tool-test input'
    'test-harness-consolidation.tests.ps1'   = 'reads rust/crates/<crate>/tests/harnesses/*, covered by the crate tests/ pattern'
}

Test-Case 'every repo path a tool test script reads is covered by the tool-tests trigger list, whatever its quoting or build' {
    $repo = (Resolve-Path "$PSScriptRoot\..\..\..").Path.TrimEnd('/')
    $reads = @(Get-ToolTestRepoReads -TestsDir $PSScriptRoot -RepoRoot $repo)
    Assert-True (@($reads | Where-Object { $_.Paths.Count -gt 0 }).Count -ge 20) "the scan found too few repo reads ($(@($reads).Count)); the AST walk no longer sees the scripts' idiom"
    $uncovered = @()
    foreach ($r in ($reads | Where-Object { $_.Paths.Count -gt 0 })) {
        foreach ($p in ($r.Paths | Where-Object { $_ })) {
            $probe = if (Test-Path -LiteralPath (Join-Path $repo $p) -PathType Container) { $p.TrimEnd('/') + '/Cargo.toml' } else { $p }
            $covered = (Test-PrelandPathTrigger -ChangedPaths @($probe) -Roots $script:PrelandToolTestRoots) -or ($probe -match $script:PrelandToolTestCratePattern) -or (Test-PrelandPathTrigger -ChangedPaths @($p.TrimEnd('/') + '/x') -Roots $script:PrelandToolTestRoots)
            if (-not $covered) { $uncovered += "$($r.Script) -> $p" }
        }
    }
    Assert-Equal 0 $uncovered.Count "tool tests read repo paths PrelandToolTestRoots does not cover; add them so a change runs tool-tests: $(($uncovered | Sort-Object -Unique) -join '; ')"
    foreach ($u in ($reads | Where-Object { $_.Unresolved })) {
        Assert-True ($script:ToolTestUnresolvedReads.ContainsKey($u.Script)) "$($u.Script) builds a repo path at run time ($($u.Unresolved)) that this guard cannot resolve; cover it in PrelandToolTestRoots and list the script in ToolTestUnresolvedReads with the reason"
    }
    foreach ($k in $script:ToolTestUnresolvedReads.Keys) {
        Assert-True (@($reads | Where-Object { $_.Script -eq $k -and $_.Unresolved }).Count -gt 0) "ToolTestUnresolvedReads lists $k but it has no unresolved read any more; remove the entry"
    }
}

Test-Case 'the drift scan resolves single-quoted, double-quoted, forward-slash and nested Join-Path forms' {
    $dir = New-TestTempDir 'pg-drift'
    try {
        Set-Content -LiteralPath (Join-Path $dir 'x.tests.ps1') -Value @'
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$a = Join-Path $repoRoot "docs\development\agent-build-loop.md"
$b = Join-Path $PSScriptRoot "../../../AGENTS.md"
$c = Join-Path (Join-Path $repoRoot 'rust') 'Cargo.lock'
$d = Join-Path $repoRoot "rust/tools/$name"
'@
        $fake = Join-Path $dir 'rust\tools\tests'
        $repo = $dir.TrimEnd('/')
        foreach ($rel in 'docs/development', 'rust/tools/tests') { New-Item -ItemType Directory -Force -Path (Join-Path $repo $rel) | Out-Null }
        Set-Content -LiteralPath (Join-Path $repo 'docs/development/agent-build-loop.md') -Value x
        Set-Content -LiteralPath (Join-Path $repo 'AGENTS.md') -Value x
        Set-Content -LiteralPath (Join-Path $repo 'rust/Cargo.lock') -Value x
        Move-Item -LiteralPath (Join-Path $dir 'x.tests.ps1') -Destination (Join-Path $repo 'rust/tools/tests/x.tests.ps1')
        $reads = @(Get-ToolTestRepoReads -TestsDir (Join-Path $repo 'rust/tools/tests') -RepoRoot $repo)
        $paths = @($reads.Paths | Sort-Object -Unique)
        foreach ($want in 'docs/development/agent-build-loop.md', 'AGENTS.md', 'rust/Cargo.lock') { Assert-True ($paths -contains $want) "the scan must resolve $want (got: $($paths -join ', '))" }
        Assert-True (@($reads | Where-Object { $_.Unresolved }).Count -eq 1) 'the variable-built path must be reported unresolved, not ignored'
    } finally { Remove-Item -Recurse -Force -LiteralPath $dir -ErrorAction SilentlyContinue }
}

Test-Case 'a change to any crate pg-cli depends on runs the pg-cli gates; an unrelated change does not (#351)' {
    $rust = (Resolve-Path "$PSScriptRoot\..\..").Path
    $repo = (Resolve-Path "$rust\..").Path
    $closure = @($script:PgCliGatePackages | ForEach-Object { Get-WorkspaceCrateClosure -RustRoot $rust -RepoRoot $repo -Package $_ } | Sort-Object -Unique)
    foreach ($crate in 'pg-cli', 'pg-foma', 'pg-cascade-gates', 'pg-cascade', 'pg-rules', 'pg-parse') {
        Assert-Contains $closure "rust/crates/$crate/" "pg-cli closure must contain $crate"
    }
    Assert-False ($closure -contains 'rust/crates/pg-comment-hygiene/') 'a crate pg-cli does not depend on must not trigger the gates'
    $dep = Get-PrelandGateDecision -ChangedPaths @('rust/crates/pg-foma/src/lib.rs') -Roots $closure
    Assert-True $dep.Run 'a pg-foma-only diff must run the pg-cli gates'
    foreach ($input in $script:PgCliGateInputs) {
        $probe = if ($input.EndsWith('/')) { "${input}x" } else { $input }
        Assert-True (Get-PrelandGateDecision -ChangedPaths @($probe) -Roots ($closure + $script:PgCliGateInputs)).Run "pg-cli reads $input, so changing it must run the gates"
        $onDisk = Join-Path $repo $input.TrimEnd('/')
        if ($input -ne 'samples/data/') { Assert-True (Test-Path $onDisk) "trigger input $input no longer exists; update PgCliGateInputs" }
    }
    $docs = Get-PrelandGateDecision -ChangedPaths @('docs/notes.md', 'CHANGELOG.md') -Roots $closure
    Assert-False $docs.Run 'a docs-only diff must stay cheap'
}

function Get-TestSelection {
    param([string[]]$Paths, [switch]$Full, [string]$Force = '')
    $rust = (Resolve-Path "$PSScriptRoot\..\..").Path
    $repo = (Resolve-Path "$rust\..").Path
    $closure = @($script:PgCliGatePackages | ForEach-Object { Get-WorkspaceCrateClosure -RustRoot $rust -RepoRoot $repo -Package $_ } | Sort-Object -Unique)
    $shared = @('machine', 'conformance', 'rust/Cargo.toml', 'rust/Cargo.lock')
    Get-PrelandSelection -ChangedPaths $Paths -Packages @(Get-WorkspacePackages -RustRoot $rust -RepoRoot $repo) -Full:$Full -ForceReason $Force -PgCliRoots ($closure + $script:PgCliGateInputs + $shared) `
        -ConformanceFullRoots (@('rust/crates/pg-cli/', 'docs/formats/') + $shared)
}

Test-Case 'the focused set is the changed crates plus reverse dependencies, with the FST crates left to the queue' {
    $sel = Get-TestSelection -Paths @('rust/crates/pg-shape/src/lib.rs', 'rust/crates/pg-foma/src/lib.rs')
    Assert-Contains $sel.Focused 'pg-shape' 'the changed crate'
    Assert-Contains $sel.Focused 'pg-cli' 'pg-cli depends on pg-shape through the grammar crates, so its tests are affected'
    Assert-False ($sel.Focused -contains 'pg-foma') 'FST crates are not in the focused set'
    Assert-Contains $sel.QueueOwned 'pg-foma' 'the FST crate is reported as queue-owned'
    Assert-False $sel.FocusedAll 'a crate change is not global'
    $leaf = Get-TestSelection -Paths @('rust/crates/pg-comment-hygiene/src/lib.rs')
    Assert-Equal 'pg-comment-hygiene' ($leaf.Focused -join ',') 'a crate nothing depends on tests only itself'
    $rdep = Get-TestSelection -Paths @('rust/crates/pg-grammar/src/lib.rs')
    foreach ($c in 'pg-grammar', 'pg-analyzer', 'pg-cli') { Assert-Contains $rdep.Focused $c "a pg-grammar change must test $c" }
    Assert-Equal '-Mode test --package=pg-shape --package=pg-cli' ((Get-PrelandFocusedArgs -Packages @('pg-shape', 'pg-cli')) -join ' ')
    Assert-Equal '-Mode test' ((Get-PrelandFocusedArgs -Packages @() -All) -join ' ') 'a global change runs every default member'
    $none = Get-TestSelection -Paths @('docs/a.md', 'rust/tools/pg.ps1')
    Assert-Equal 0 @($none.Focused).Count 'a docs and tools diff has no focused crates'
    Assert-False $none.FocusedAll
}

Test-Case 'a workspace manifest, lock or nextest change affects every crate' {
    foreach ($path in 'rust/Cargo.lock', 'rust/Cargo.toml', 'rust/rust-toolchain.toml', 'rust/.config/nextest.toml') {
        Assert-True (Get-TestSelection -Paths @($path)).FocusedAll "$path must select all crates"
    }
}

Test-Case 'a fixture or data change adds conformance and the crates that read it' {
    foreach ($path in 'samples/data/x.txt', 'conformance-staging/a/words.yaml', 'docs/divergences/a.md', 'docs/formats/a.md', 'rust/tools/fixtures/a.json') {
        $sel = Get-TestSelection -Paths @($path)
        Assert-Contains $sel.Focused 'pg-cli' "$path is read by pg-cli tests"
        Assert-True $sel.Conformance.Run "$path must include conformance by default"
    }
    Assert-Contains (Get-TestSelection -Paths @('conformance-staging/a/words.yaml')).Focused 'pg-conformance-fixtures'
}

Test-Case 'a rust/tools/fixtures change selects every crate whose tests read it' {
    $sel = Get-TestSelection -Paths @('rust/tools/fixtures/supplied-lexicon-host-smoke.xml')
    foreach ($c in 'pg-cli', 'pg-ffi', 'pg-lexicon', 'pg-rules', 'pg-service') { Assert-Contains $sel.Focused $c "$c reads rust/tools/fixtures" }
}

Test-Case 'a conformance pin or fixture diff runs conformance_fixtures_gate even in the light default (#796)' {
    foreach ($path in $script:PrelandConformanceCargoGateInputs) {
        $probe = if ($path.EndsWith('/')) { "${path}x" } else { $path }
        $sel = Get-TestSelection -Paths @($probe)
        Assert-True $sel.ConformanceFixtures.Run "$probe must run conformance_fixtures_gate"
    }
    $pin = Get-TestSelection -Paths @('conformance.commit')
    Assert-False ($pin.Focused -contains 'pg-parse') 'focused-tests alone does not select pg-parse for a pin bump, which is why the explicit gate exists'
    $other = Get-TestSelection -Paths @('rust/crates/pg-wasm/src/lib.rs', 'docs/notes.md')
    Assert-False $other.ConformanceFixtures.Run 'an unrelated diff must not run conformance_fixtures_gate'
    Assert-True (Get-TestSelection -Paths @('docs/notes.md') -Force 'forced by -All').ConformanceFixtures.Run '-All runs it'
}

Test-Case 'a rename out of a trigger directory still lists the old path (#796)' {
    $tmp = Join-Path ([IO.Path]::GetTempPath()) "preland-rename-$([guid]::NewGuid().ToString('N'))"
    try {
        $null = New-Item -ItemType Directory -Path "$tmp/docs/divergences" -Force
        $body = (1..40 | ForEach-Object { "line $_ of a divergence record" }) -join "`n"
        Set-Content -LiteralPath "$tmp/docs/divergences/a.md" -Value $body
        & git -C $tmp init -q 2>&1 | Out-Null
        & git -C $tmp -c user.name=t -c user.email=t@t add -A
        & git -C $tmp -c user.name=t -c user.email=t@t commit -qm base
        & git -C $tmp branch -M main
        $null = New-Item -ItemType Directory -Path "$tmp/docs/elsewhere" -Force
        & git -C $tmp mv docs/divergences/a.md docs/elsewhere/a.md
        & git -C $tmp -c user.name=t -c user.email=t@t commit -qm move
        $changes = Get-PrelandChangedPaths -RepoRoot $tmp -Base 'HEAD~1'
        Assert-Contains $changes.Paths 'docs/divergences/a.md' 'the rename source must be a changed path'
        Assert-True (Get-PrelandGateDecision -ChangedPaths $changes.Paths -Roots $script:PrelandConformanceCargoGateInputs).Run 'moving a file out of docs/divergences/ must trigger the cargo-side gates'
    } finally { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
}

Test-Case 'the default skips the queue-owned gates and runs conformance only for analysis changes' {
    $small = Get-TestSelection -Paths @('rust/crates/pg-cli/src/main.rs')
    Assert-Equal 'pg-cli' ($small.Focused -join ',')
    Assert-False $small.PgCli.Run 'pg-cli-gates is the queue FST job'
    Assert-False $small.StatsManifest 'stats-manifest is in CI nextest'
    Assert-False $small.WordmakerParity 'wordmaker-parity is in CI nextest and only analysis diffs need it here'
    Assert-False $small.Conformance.Run 'a pg-cli-only change leaves conformance to the queue'
    Assert-True ($small.PgCli.Reason -match 'merge queue' -and $small.PgCli.Reason -match '-Full') 'the skip reason names the queue and -Full'
    foreach ($crate in 'pg-parse', 'pg-rules', 'pg-grammar', 'pg-grammar-model', 'pg-featstruct', 'pg-shape', 'pg-fst', 'pg-analyzer', 'pg-cost') {
        $analysis = Get-TestSelection -Paths @("rust/crates/$crate/src/lib.rs")
        Assert-True $analysis.Conformance.Run "a $crate change must include conformance by default"
        Assert-True $analysis.WordmakerParity "a $crate change must include wordmaker-parity by default"
        Assert-False $analysis.PgCli.Run "a $crate change still leaves pg-cli-gates to the queue"
    }
    Assert-True (Get-TestSelection -Paths @('machine')).Conformance.Run 'a Machine pin change includes conformance'
    Assert-False (Get-TestSelection -Paths @('docs/a.md')).Conformance.Run 'a docs change stays light'
}

Test-Case '-Full and a forced run keep the path-gated behaviour from before the light default' {
    $full = Get-TestSelection -Paths @('rust/crates/pg-foma/src/lib.rs') -Full
    Assert-True $full.PgCli.Run 'full runs the pg-cli gates for a closure change'
    Assert-True $full.StatsManifest 'full runs stats-manifest'
    Assert-False $full.Conformance.Run 'pg-foma is not a conformance trigger'
    Assert-True (Get-TestSelection -Paths @('rust/crates/pg-cli/src/main.rs') -Full).Conformance.Run 'full keeps pg-cli as a conformance trigger'
    Assert-False (Get-TestSelection -Paths @('docs/a.md') -Full).PgCli.Run 'full is still path-gated for a docs change'
    $all = Get-TestSelection -Paths @() -Full -Force 'forced by -All'
    Assert-True ($all.PgCli.Run -and $all.Conformance.Run -and $all.StatsManifest) '-All runs every heavy gate'
    $unknown = Get-TestSelection -Paths @() -Force 'forced: cannot resolve merge-base'
    Assert-True ($unknown.PgCli.Run -and $unknown.Conformance.Run) 'an unresolvable base runs every gate even without -Full'
}

Test-Case 'the light default maps to CI jobs that rerun the skipped gates' {
    $workflow = Get-Content -Raw (Join-Path $PSScriptRoot '..\..\..\.github\workflows\rust-gates.yml')
    Assert-True ($workflow -match 'name: FST build \+ test \(required\)') 'the queue FST job the default relies on was renamed'
    Assert-True ($workflow -match 'name: conformance suite \(default engine\)') 'the queue conformance step the default relies on was renamed'
    $ci = Get-Content -Raw (Join-Path $PSScriptRoot '..\..\..\.github\workflows\rust-ci.yml')
    # The queue runs FST for any diff a named preflight rule does not skip.
    Assert-True ($ci -match "run_fst: \$\{\{ [^}]*needs\.changes\.outputs\.fst == 'true'") 'the FST job must follow the changes job fst output'
    Assert-True ($ci -match '\[\[ "\$EVENT" == merge_group \]\] && fst=true') 'the merge queue must run the FST job for any diff that is not skipped by a preflight rule'
    Assert-True (Test-Path (Join-Path $PSScriptRoot '..\..\crates\pg-analyzer\tests\wordmaker_parity.rs')) 'wordmaker_parity is an ordinary pg-analyzer test, which CI nextest runs'
}

Test-Case 'PR CI defers test, FST, and conformance unless opted in with [full-ci] or full-ci label, without labeled trigger' {
    $ci = Get-Content -Raw (Join-Path $PSScriptRoot '..\..\..\.github\workflows\rust-ci.yml')
    Assert-False ($ci -match '(?ms)on:\s*\r?\n\s*pull_request:.*?types:\s*\[[^\]]*\blabeled\b') 'pull_request.types must not include labeled so triage labels never cancel in-flight runs'
    Assert-True ($ci -match "contains\(github\.event\.pull_request\.title,\s*'\[full-ci\]'\)") 'rust-ci.yml must support [full-ci] in PR title'
    Assert-True ($ci -match "contains\(github\.event\.pull_request\.labels\.\*\.name,\s*'full-ci'\)") 'rust-ci.yml must support full-ci PR label'
    Assert-True ($ci -match '(?ms)if \[\[ "\$EVENT" == pull_request && "\$code" == true && "\$full_ci" != true \]\]; then.*?test=false\s+fst=false\s+conformance=false') 'default pull_request runs must defer test, fst, and conformance when full_ci != true'
    Assert-True ($ci -match 'full_ci: \$\{\{ steps\.filter\.outputs\.full_ci \}\}') 'changes job must expose full_ci output'
    Assert-True ($ci -match 'defer_reason: \$\{\{ steps\.filter\.outputs\.defer_reason \}\}') 'changes job must expose defer_reason output'
}

Test-Case 'the pg-cli gate runs with the features and nextest profile of CI FST job' {
    $workflow = Get-Content -Raw (Join-Path $PSScriptRoot '..\..\..\.github\workflows\rust-gates.yml')
    # The FST job is an archive build plus shards: the build step carries the cargo flags, the shard step the nextest profile.
    $fst = [regex]::Match($workflow, '(?s)name: FST test archive.*?run: >-\s*(.*?)\s*-\s+name:').Groups[1].Value
    $shard = [regex]::Match($workflow, '(?s)name: FST nextest \(ci-fst profile.*?run: >-\s*(.*?)\s*-\s+name:').Groups[1].Value
    Assert-True ($shard -match '--profile ci-fst') 'CI FST shard profile changed; update the preland pg-cli gate'
    Assert-True ($fst -match '--cargo-profile pg-test-opt' -and $fst -match '--locked' -and $fst -match '-p pg-foma -p pg-cascade-gates -p pg-cli -p pg-service -p pg-ffi -p pg-wasm') 'CI FST job shape changed; update the preland pg-cli gate'
    Assert-True ($fst -match '--features pg-cli/foma-tools,pg-ffi/screen,pg-wasm/screen') 'CI FST job features changed; update the preland pg-cli gate'
    $a = $script:PgCliGateArgs -join ' '
    Assert-Equal '-Mode test --package=pg-foma --package=pg-cascade-gates --package=pg-cli --package=pg-service --package=pg-ffi --package=pg-wasm --features pg-cli/foma-tools,pg-ffi/screen,pg-wasm/screen --profile ci' $a
    Assert-True ($workflow -match '(?s)name: FST doctests.*?--locked.*?-p pg-foma -p pg-cascade-gates -p pg-cli -p pg-service -p pg-ffi -p pg-wasm --features pg-cli/foma-tools,pg-ffi/screen,pg-wasm/screen') 'CI FST doctest step changed; update the preland pg-cli gate'
    $pg = Get-Content -Raw (Join-Path $PSScriptRoot '..\pg.ps1')
    Assert-True ($pg.Contains("PANGLOSS_CONFORMANCE_SCOPE = $claimedScope") -and $pg.Contains("'--locked'") -or (Get-Content -Raw (Join-Path $PSScriptRoot '..\_common.ps1')).Contains("'--locked'")) 'pg.ps1 must still supply --locked and the conformance scope'
    $plan = @(Get-PrelandPlan -Gates @([PSCustomObject]@{ Check = 'pg-cli-gates'; Run = $true; Reason = 'changed: rust/crates/pg-foma/src/lib.rs'; PgArgs = $script:PgCliGateArgs }))
    Assert-True ($plan[0] -match 'RUN' -and $plan[0] -match '--features pg-cli/foma-tools') 'the plan must list the foma-tools gate'
}

Test-Case 'the pg-cli gate drops the pg-foma packages unless the cascade suites are selected' {
    Assert-Equal ($script:PgCliGateArgs -join ' ') ((Get-PgCliGateArgs -Cascade $true) -join ' ')
    Assert-Equal '-Mode test --package=pg-cli --features pg-cli/foma-tools --profile ci' ((Get-PgCliGateArgs -Cascade $false) -join ' ')
}

$known = @('edge-cases/simultaneous-epenthesis-cascade')
$passing = @("discovered 2 fixture(s) under 'test'", "[PASS] edge-cases/a (1ms)", "[FAIL] edge-cases/simultaneous-epenthesis-cascade (3ms) expected crash", 'totals: 1 passed, 1 failed, 0 skipped (of 2 attempted)')

Test-Case 'a driver run whose only failures are known divergences passes' {
    Assert-True (Get-ConformanceDriverVerdict -Lines $passing -ExitCode 1 -Known $known).Ok
}

Test-Case 'run totals preserve complete variant IDs and do not inherit a base fixture waiver' {
    $lines = @(
        "discovered 2 fixture(s) under 'test'",
        '[PASS] edge-cases/a (1ms)',
        '[FAIL] edge-cases/a [variant strict] (2ms) signature mismatch',
        '[PASS] edge-cases/b (3ms)',
        'totals: 2 runs passed, 1 failed, 0 skipped (of 3 runs attempted across 2 fixtures)'
    )
    $result = Get-ConformanceDriverVerdict -Lines $lines -ExitCode 1 -Known @('edge-cases/a')
    Assert-False $result.Ok 'a named variant failure must not inherit the base fixture waiver'
    Assert-True ($result.Detail -match 'edge-cases/a \[variant strict\]') 'failure detail must retain the full run ID'
}

Test-Case 'run totals pass when every discovered fixture has a complete run row' {
    $lines = @(
        "discovered 2 fixture(s) under 'test'",
        '[PASS] edge-cases/a (1ms)',
        '[PASS] edge-cases/a [variant strict] (2ms)',
        '[PASS] edge-cases/b (3ms)',
        'totals: 3 runs passed, 0 failed, 0 skipped (of 3 runs attempted across 2 fixtures)'
    )
    Assert-True (Get-ConformanceDriverVerdict -Lines $lines -ExitCode 0 -Known @()).Ok
}

Test-Case 'run totals reconcile default-only pathological exclusions' {
    $lines = @(
        "discovered 3 fixture(s) under 'test'",
        '1 pathological run(s) (budget_ms) excluded by default (--include-pathological to run)',
        '[PASS] edge-cases/a (1ms)',
        '[PASS] edge-cases/a [variant strict] (2ms)',
        '[PASS] edge-cases/b (3ms)',
        'totals: 3 runs passed, 0 failed, 0 skipped (of 3 runs attempted across 3 fixtures)'
    )
    Assert-True (Get-ConformanceDriverVerdict -Lines $lines -ExitCode 0 -Known @()).Ok
}

Test-Case 'run totals refuse exclusions that cannot reconcile to absent base fixtures' {
    $lines = @(
        "discovered 2 fixture(s) under 'test'",
        '2 pathological run(s) (budget_ms) excluded by default (--include-pathological to run)',
        '[PASS] edge-cases/a (1ms)',
        '[PASS] edge-cases/a [variant strict] (2ms)',
        'totals: 2 runs passed, 0 failed, 0 skipped (of 2 runs attempted across 2 fixtures)'
    )
    $result = Get-ConformanceDriverVerdict -Lines $lines -ExitCode 0 -Known @()
    Assert-False $result.Ok 'excluded runs must map one-for-one to absent default fixture IDs'
    Assert-True ($result.Detail -match 'observed 1 base fixture IDs and 2 excluded runs') 'the ambiguous exclusion must be named'
}

Test-Case 'an unknown driver failure fails and is named' {
    $lines = @("discovered 2 fixture(s) under 'test'", '[FAIL] edge-cases/a (1ms) adapter output malformed', "[FAIL] edge-cases/simultaneous-epenthesis-cascade (3ms) x", 'totals: 0 passed, 2 failed, 0 skipped (of 2 attempted)')
    $v = Get-ConformanceDriverVerdict -Lines $lines -ExitCode 1 -Known $known
    Assert-False $v.Ok
    Assert-True ($v.Detail -match 'edge-cases/a') 'the unexpected fixture must be named'
}

Test-Case 'a driver run that cannot be graded fails instead of passing' {
    Assert-False (Get-ConformanceDriverVerdict -Lines $passing -ExitCode 2 -Known $known).Ok 'exit 2 is a harness error'
    Assert-False (Get-ConformanceDriverVerdict -Lines @('[PASS] edge-cases/a (1ms)') -ExitCode 0 -Known $known).Ok 'no totals line'
    Assert-False (Get-ConformanceDriverVerdict -Lines @('totals: 0 passed, 0 failed, 0 skipped (of 0 attempted)') -ExitCode 0 -Known $known).Ok 'zero attempted'
    Assert-False (Get-ConformanceDriverVerdict -Lines @('totals: 1 passed, 0 failed, 0 skipped (of 1 attempted)') -ExitCode 1 -Known $known).Ok 'exit 1 without a FAIL row'
}

Test-Case 'pangloss is located from the target dir the build child named, or not at all' {
    $exe = if ($IsWindows) { 'pangloss.exe' } else { 'pangloss' }
    $lines = @('[pg] lint gate: cargo clippy', '[pg] cargo build --profile pg-test-opt -p pg-cli --bin pangloss  (target-dir: D:\t\wt, runner: cargo build)')
    Assert-Equal ([IO.Path]::Combine('D:\t\wt', 'pg-test-opt', $exe)) (Get-PanglossFromBuildOutput -Lines $lines -RustRoot 'R:\rust')
    $default = @('[pg] cargo build --profile pg-test-opt -p pg-cli  (target-dir: <default>, runner: cargo build)')
    Assert-Equal ([IO.Path]::Combine('R:\rust', 'target', 'pg-test-opt', $exe)) (Get-PanglossFromBuildOutput -Lines $default -RustRoot 'R:\rust')
    Assert-True ($null -eq (Get-PanglossFromBuildOutput -Lines @('[pg] lint gate: cargo clippy') -RustRoot 'R:\rust')) 'no build line means no binary'
}

Test-Case 'default Machine checkouts carry no drive letters off Windows and the miss names platform paths' {
    $previousCheckouts = $env:PANGLOSS_MACHINE_CHECKOUTS
    try {
        $env:PANGLOSS_MACHINE_CHECKOUTS = $null
        $defaults = @(Get-DefaultMachineCheckouts)
        Assert-True ($defaults.Count -ge 1) 'at least one default checkout'
        if (-not $IsWindows) {
            Assert-True (-not ($defaults -match '^[A-Za-z]:\\')) "no drive-letter default on this platform: $defaults"
            $miss = Find-PinMatchedConformanceDriver -PinCommit ('0' * 40)
            Assert-False $miss.Ok 'no driver for an unknown pin'
            Assert-True ($miss.Detail -notmatch '\\') "the miss detail uses no backslashes: $($miss.Detail)"
        }
    } finally { $env:PANGLOSS_MACHINE_CHECKOUTS = $previousCheckouts }
}

Test-Case 'default Machine checkout is the main clone sibling from a worktree, including a nested branch dir' {
    if ($IsWindows) { return }  # the Windows list is fixed paths
    $temp = New-TestTempDir -Prefix 'pg-machine-default'
    try {
        $clone = Join-Path $temp 'PanGloss'
        New-Item -ItemType Directory -Force -Path $clone | Out-Null
        & git -C $clone init --quiet
        & git -C $clone -c user.name=t -c user.email=t@t commit --quiet --allow-empty -m x
        $expected = Join-Path $temp 'machine'
        Assert-Equal $expected @(Get-DefaultMachineCheckouts -RepoRoot $clone)[0] 'main clone'
        $flat = Join-Path (Join-Path $temp 'PanGloss.worktrees') 'wt'
        $nested = Join-Path (Join-Path (Join-Path $temp 'PanGloss.worktrees') 'fix') 'foo'
        & git -C $clone worktree add --quiet -b wt1 $flat
        & git -C $clone worktree add --quiet -b fix/foo $nested
        Assert-Equal $expected @(Get-DefaultMachineCheckouts -RepoRoot $flat)[0] 'flat worktree'
        Assert-Equal $expected @(Get-DefaultMachineCheckouts -RepoRoot $nested)[0] 'nested worktree'
    } finally { Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue }
}

Test-Case 'pin-matched driver is found through Join-Path paths in a pin-named worktree' {
    $temp = New-TestTempDir -Prefix 'pg-pin-driver-neutral'
    $previousCheckouts = $env:PANGLOSS_MACHINE_CHECKOUTS
    try {
        $checkout = Join-Path $temp 'machine'
        New-Item -ItemType Directory -Force -Path $checkout | Out-Null
        & git -C $checkout init --quiet
        & git -C $checkout -c user.name=t -c user.email=t@t commit --quiet --allow-empty -m pin
        $pin = (& git -C $checkout rev-parse HEAD).Trim()
        $wt = Join-Path (Join-Path $checkout '.worktrees') "pin-$pin"
        & git -C $checkout worktree add --quiet --detach $wt $pin
        $exe = [IO.Path]::Combine($wt, 'src', 'SIL.Machine.Morphology.HermitCrab.Conformance', 'bin', 'Release', 'net10.0', $(if ($IsWindows) { 'hc-conformance.exe' } else { 'hc-conformance' }))
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $exe) | Out-Null
        Set-Content -LiteralPath $exe -Value 'driver'
        [IO.File]::SetLastWriteTimeUtc($exe, [DateTime]::UtcNow.AddMinutes(1))
        $env:PANGLOSS_MACHINE_CHECKOUTS = $checkout
        $found = Find-PinMatchedConformanceDriver -PinCommit $pin
        Assert-True $found.Ok $found.Detail
        Assert-Equal ([IO.Path]::GetFullPath($exe)) $found.ExePath
    } finally {
        $env:PANGLOSS_MACHINE_CHECKOUTS = $previousCheckouts
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'pin-matched driver rejects a canonical wrong-HEAD candidate and accepts a matching worktree' {
    $temp = New-TestTempDir -Prefix 'pg-pin-driver-test'
    $previousCheckouts = $env:PANGLOSS_MACHINE_CHECKOUTS
    try {
        $checkout = Join-Path $temp 'machine'
        New-Item -ItemType Directory -Force -Path $checkout | Out-Null
        & git init --quiet $checkout
        Assert-Equal 0 $LASTEXITCODE 'initialize the temporary Machine checkout'
        & git -C $checkout config user.name 'PanGloss Test'
        Assert-Equal 0 $LASTEXITCODE 'configure the temporary Git identity'
        & git -C $checkout config user.email 'pangloss-test@example.invalid'
        Assert-Equal 0 $LASTEXITCODE 'configure the temporary Git identity'
        New-Item -ItemType Directory -Force -Path (Join-Path $checkout 'src') | Out-Null
        Set-Content -LiteralPath (Join-Path $checkout 'src\source.cs') -Value 'class Source { }'
        & git -C $checkout add src/source.cs
        Assert-Equal 0 $LASTEXITCODE 'stage the temporary source'
        & git -C $checkout commit --quiet -m 'pin commit'
        Assert-Equal 0 $LASTEXITCODE 'commit the requested pin'
        $pinCommit = (& git -C $checkout rev-parse HEAD).Trim()
        Assert-Equal 0 $LASTEXITCODE 'read the requested pin'

        Set-Content -LiteralPath (Join-Path $checkout 'src\source.cs') -Value 'class Source { int Changed; }'
        & git -C $checkout commit --all --quiet -m 'different driver commit'
        Assert-Equal 0 $LASTEXITCODE 'commit a different driver revision'
        $wrongCommit = (& git -C $checkout rev-parse HEAD).Trim()
        Assert-Equal 0 $LASTEXITCODE 'read the different revision'

        $canonical = Join-Path $checkout ".worktrees\pin-$pinCommit"
        & git -C $checkout worktree add --quiet --detach $canonical $wrongCommit
        Assert-Equal 0 $LASTEXITCODE 'create the misleading canonical candidate'
        $canonicalExe = Join-Path $canonical 'src\SIL.Machine.Morphology.HermitCrab.Conformance\bin\Release\net10.0\hc-conformance.exe'
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $canonicalExe) | Out-Null
        Set-Content -LiteralPath $canonicalExe -Value 'wrong-head driver'
        [IO.File]::SetLastWriteTimeUtc($canonicalExe, [DateTime]::UtcNow.AddMinutes(1))

        $env:PANGLOSS_MACHINE_CHECKOUTS = $checkout
        $wrongOnly = Find-PinMatchedConformanceDriver -PinCommit $pinCommit
        Assert-False $wrongOnly.Ok 'the pin-named directory must not admit a binary from another HEAD'

        $matching = Join-Path $temp 'matching-worktree'
        & git -C $checkout worktree add --quiet --detach $matching $pinCommit
        Assert-Equal 0 $LASTEXITCODE 'create a matching registered worktree'
        $matchingExe = Join-Path $matching 'src\SIL.Machine.Morphology.HermitCrab.Conformance\bin\Release\net10.0\hc-conformance.exe'
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $matchingExe) | Out-Null
        Set-Content -LiteralPath $matchingExe -Value 'matching driver'
        [IO.File]::SetLastWriteTimeUtc($matchingExe, [DateTime]::UtcNow.AddMinutes(1))

        $withMatching = Find-PinMatchedConformanceDriver -PinCommit $pinCommit
        Assert-True $withMatching.Ok 'a registered worktree at the requested pin must remain usable'
        Assert-Equal ([IO.Path]::GetFullPath($matchingExe)) $withMatching.ExePath 'the wrong-HEAD candidate must be skipped'

        & git -C $checkout worktree remove --force $canonical
        Assert-Equal 0 $LASTEXITCODE 'remove the mismatched worktree'
        & git -C $checkout worktree remove --force $matching
        Assert-Equal 0 $LASTEXITCODE 'remove the matching worktree'
        & git -C $checkout checkout --quiet --detach $pinCommit
        Assert-Equal 0 $LASTEXITCODE 'move the checkout itself to the requested pin'
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $canonicalExe) | Out-Null
        Set-Content -LiteralPath $canonicalExe -Value 'not a worktree driver'
        [IO.File]::SetLastWriteTimeUtc($canonicalExe, [DateTime]::UtcNow.AddMinutes(1))
        $notWorktree = Find-PinMatchedConformanceDriver -PinCommit $pinCommit
        Assert-False $notWorktree.Ok 'a plain pin-named directory must not inherit its parent checkout HEAD'
    } finally {
        $env:PANGLOSS_MACHINE_CHECKOUTS = $previousCheckouts
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'pin-matched driver accepts the platform binary name and a miss names every name it searched' {
    $temp = New-TestTempDir -Prefix 'pg-pin-driver-name-test'
    $previousCheckouts = $env:PANGLOSS_MACHINE_CHECKOUTS
    try {
        $checkout = Join-Path $temp 'machine'
        New-Item -ItemType Directory -Force -Path (Join-Path $checkout 'src') | Out-Null
        & git init --quiet $checkout
        Assert-Equal 0 $LASTEXITCODE 'initialize the temporary Machine checkout'
        & git -C $checkout config user.name 'PanGloss Test'
        & git -C $checkout config user.email 'pangloss-test@example.invalid'
        Set-Content -LiteralPath (Join-Path $checkout 'src\source.cs') -Value 'class Source { }'
        & git -C $checkout add src/source.cs
        & git -C $checkout commit --quiet -m 'pin commit'
        Assert-Equal 0 $LASTEXITCODE 'commit the requested pin'
        $pinCommit = (& git -C $checkout rev-parse HEAD).Trim()
        $env:PANGLOSS_MACHINE_CHECKOUTS = $checkout
        $binDir = Join-Path $checkout 'src\SIL.Machine.Morphology.HermitCrab.Conformance\bin\Release\net10.0'

        $missing = Find-PinMatchedConformanceDriver -PinCommit $pinCommit
        Assert-False $missing.Ok 'no stub exists yet'
        Assert-True ($missing.Detail -match [regex]::Escape('hc-conformance.exe')) 'the miss names the .exe it searched for'
        Assert-True ($missing.Detail -match [regex]::Escape($checkout)) 'the build failure names the whole single checkout, not its first character'
        if ($IsLinux -or $IsMacOS) {
            Assert-True ($missing.Detail -match 'hc-conformance or hc-conformance\.exe') 'the miss names the native name it searched for'
            Assert-True ($missing.Detail -match [regex]::Escape((Join-Path $binDir 'hc-conformance'))) 'the miss lists the native-name path it probed'
        }

        New-Item -ItemType Directory -Force -Path $binDir | Out-Null
        $nativeName = if ($IsLinux -or $IsMacOS) { 'hc-conformance' } else { 'hc-conformance.exe' }
        $stub = Join-Path $binDir $nativeName
        Set-Content -LiteralPath $stub -Value 'platform-named driver'
        [IO.File]::SetLastWriteTimeUtc($stub, [DateTime]::UtcNow.AddMinutes(1))
        $found = Find-PinMatchedConformanceDriver -PinCommit $pinCommit
        Assert-True $found.Ok "a driver named $nativeName at the pin must be found"
        Assert-Equal ([IO.Path]::GetFullPath($stub)) $found.ExePath 'the platform-named stub is the one returned'
    } finally {
        $env:PANGLOSS_MACHINE_CHECKOUTS = $previousCheckouts
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'pin-matched driver is found after an earlier candidate directory failed its git probe' {
    $temp = New-TestTempDir -Prefix 'pg-pin-driver-stale-exit-test'
    $previousCheckouts = $env:PANGLOSS_MACHINE_CHECKOUTS
    try {
        $checkout = Join-Path $temp 'machine'
        New-Item -ItemType Directory -Force -Path (Join-Path $checkout 'src') | Out-Null
        & git init --quiet $checkout
        & git -C $checkout config user.name 'PanGloss Test'
        & git -C $checkout config user.email 'pangloss-test@example.invalid'
        Set-Content -LiteralPath (Join-Path $checkout 'src\source.cs') -Value 'class Source { }'
        & git -C $checkout add src/source.cs
        & git -C $checkout commit --quiet -m 'pin commit'
        Assert-Equal 0 $LASTEXITCODE 'commit the requested pin'
        $pinCommit = (& git -C $checkout rev-parse HEAD).Trim()
        $nativeName = if ($IsLinux -or $IsMacOS) { 'hc-conformance' } else { 'hc-conformance.exe' }
        $relative = 'src\SIL.Machine.Morphology.HermitCrab.Conformance\bin\Release\net10.0'

        # The first checkout is not a git repository, so git exits non-zero for its pin-named stub before the real one is probed.
        $plain = Join-Path $temp 'plain'
        $plainBin = Join-Path (Join-Path $plain ".worktrees\pin-$pinCommit") $relative
        New-Item -ItemType Directory -Force -Path $plainBin | Out-Null
        $realBin = Join-Path $checkout $relative
        New-Item -ItemType Directory -Force -Path $realBin | Out-Null
        foreach ($stub in (Join-Path $plainBin $nativeName), (Join-Path $realBin $nativeName)) {
            Set-Content -LiteralPath $stub -Value 'driver'
            [IO.File]::SetLastWriteTimeUtc($stub, [DateTime]::UtcNow.AddMinutes(1))
        }

        $env:PANGLOSS_MACHINE_CHECKOUTS = "$plain;$checkout"
        $found = Find-PinMatchedConformanceDriver -PinCommit $pinCommit
        Assert-True $found.Ok 'a failed git probe of an earlier candidate must not reject the matching worktree'
        Assert-Equal ([IO.Path]::GetFullPath((Join-Path $realBin $nativeName))) $found.ExePath 'the registered checkout at the pin is the one returned'
    } finally {
        $env:PANGLOSS_MACHINE_CHECKOUTS = $previousCheckouts
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'slot queue time is summed from every slot line and nothing else' {
    $lines = @('[build-env] took build slot 1 after 12.5s', 'noise after 99s', '[build-env] took run slot 0 after 0.5s')
    Assert-Equal 13 (Get-SlotWaitSeconds -Lines $lines)
    Assert-Equal 0 (Get-SlotWaitSeconds -Lines @('[pg] cargo build'))
}

Test-Case 'driver cache builds from a submodule export, survives bin cleanup, and rebuilds stale metadata' {
    $temp = New-TestTempDir -Prefix 'pg-driver-cache'
    $previousCheckouts = $env:PANGLOSS_MACHINE_CHECKOUTS
    $previousCache = $env:PANGLOSS_CONFORMANCE_DRIVER_CACHE
    $publisher = ${function:Invoke-ConformanceDriverPublish}
    try {
        $upstream = Join-Path $temp 'upstream'
        $repo = Join-Path $temp 'super'
        $project = 'src/SIL.Machine.Morphology.HermitCrab.Conformance/driver.csproj'
        New-Item -ItemType Directory -Force -Path (Split-Path (Join-Path $upstream $project)), $repo | Out-Null
        Set-Content (Join-Path $upstream $project) '<Project />'
        & git -C $upstream init --quiet
        & git -C $upstream add .
        & git -C $upstream -c user.name=t -c user.email=t@t commit --quiet -m pin
        $pin = (& git -C $upstream rev-parse HEAD).Trim()
        & git -C $repo init --quiet
        & git -C $repo -c protocol.file.allow=always submodule add --quiet $upstream machine
        Assert-Equal 0 $LASTEXITCODE 'create a real submodule source'
        $env:PANGLOSS_MACHINE_CHECKOUTS = Join-Path $temp 'absent'
        $env:PANGLOSS_CONFORMANCE_DRIVER_CACHE = Join-Path $temp 'cache'
        $script:publishCount = 0
        function Invoke-ConformanceDriverPublish {
            param($Project, $Output, $Jobs)
            Assert-Equal 4 $Jobs
            Assert-True (Test-Path $Project) 'export includes the project'
            Assert-False ($Project.StartsWith($repo)) 'never build inside a registered source'
            $script:publishCount++
            Set-Content (Join-Path $Output @(Get-ConformanceDriverFileNames)[0]) 'published driver'
            Set-Content (Join-Path $Output 'dependency.dll') 'dependency'
        }
        $first = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-True $first.Ok $first.Detail
        Assert-Equal 1 $script:publishCount 'cache miss publishes once'
        Assert-True (Test-Path (Join-Path (Split-Path $first.ExePath) 'dependency.dll')) 'whole publish output retained'
        Assert-False (Test-Path (Join-Path $repo 'machine/src/SIL.Machine.Morphology.HermitCrab.Conformance/bin')) 'no source bin created'
        $second = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-True $second.Ok $second.Detail
        Assert-Equal 1 $script:publishCount 'cache hit does not publish'
        foreach ($field in 'Pin', 'SourceTree', 'Platform', 'Overrides') {
            $manifestPath = Join-Path (Split-Path $first.ExePath) 'source.json'
            $manifest = Get-Content $manifestPath -Raw | ConvertFrom-Json
            $manifest.$field = 'stale'
            $manifest | ConvertTo-Json | Set-Content $manifestPath
            $rebuilt = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
            Assert-True $rebuilt.Ok $rebuilt.Detail
        }
        Assert-Equal 5 $script:publishCount 'wrong pin, source hash, platform and overrides each rebuild'
        Remove-Item $first.ExePath
        Assert-True (Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo).Ok 'missing apphost rebuilds'
        Assert-Equal 6 $script:publishCount
        Remove-Item $env:PANGLOSS_CONFORMANCE_DRIVER_CACHE -Recurse -Force
        Set-Content (Join-Path $repo "machine/$project") 'dirty'
        $dirty = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-False $dirty.Ok 'dirty submodule cannot supply a build'
        Assert-Equal 6 $script:publishCount 'dirty source never invokes publisher'
        & git -C (Join-Path $repo 'machine') checkout -- $project
        function Invoke-ConformanceDriverPublish { param($Project, $Output, $Jobs) throw 'synthetic build error' }
        $failed = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-False $failed.Ok 'failed publish is never admitted'
        Assert-True ($failed.Detail -match 'synthetic build error') 'failure explains the publish error'
        Assert-False (Test-Path (Join-Path $env:PANGLOSS_CONFORMANCE_DRIVER_CACHE "$pin/source.json")) 'failure publishes no manifest'
        function Invoke-ConformanceDriverPublish { param($Project, $Output, $Jobs) }
        $empty = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-False $empty.Ok 'zero-exit publish without an apphost cannot succeed'
        Assert-True ($empty.Detail -match 'no conformance apphost') 'missing output is named'
        $bin = Join-Path $repo 'machine/src/SIL.Machine.Morphology.HermitCrab.Conformance/bin/Release/net10.0'
        New-Item -ItemType Directory -Force -Path $bin | Out-Null
        $exe = Join-Path $bin @(Get-ConformanceDriverFileNames)[0]
        Set-Content $exe 'prebuilt submodule driver'
        [IO.File]::SetLastWriteTimeUtc($exe, [DateTime]::UtcNow.AddMinutes(1))
        $prebuilt = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-True $prebuilt.Ok $prebuilt.Detail
        Assert-Equal ([IO.Path]::GetFullPath($exe)) $prebuilt.ExePath 'a prebuilt submodule driver is discoverable'
        [IO.File]::SetLastWriteTimeUtc($exe, [DateTime]::UnixEpoch)
        $stale = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-False $stale.Ok 'an older-than-HEAD submodule binary is refused'
        Assert-True ($stale.Detail -match 'older than its HEAD') 'stale binary is identified'
        [IO.File]::SetLastWriteTimeUtc($exe, [DateTime]::UtcNow.AddMinutes(1))
        Set-Content (Join-Path $repo "machine/$project") 'dirty'
        $dirtyBinary = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-False $dirtyBinary.Ok 'a dirty submodule binary is refused'
    } finally {
        ${function:Invoke-ConformanceDriverPublish} = $publisher
        $env:PANGLOSS_MACHINE_CHECKOUTS = $previousCheckouts
        $env:PANGLOSS_CONFORMANCE_DRIVER_CACHE = $previousCache
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'driver publish limits jobs, suppresses build-time suite fetch, and restores its environment on failure' {
    $savedEnter = ${function:Enter-ResourceSlot}
    $savedExit = ${function:Exit-ResourceSlot}
    $savedMemory = ${function:Test-MemoryReserve}
    $savedSuite = $env:HC_CONFORMANCE_SUITE
    try {
        function Enter-ResourceSlot { param($Pool, $MaxConcurrent, $TimeoutSeconds) return 'test-slot' }
        function Exit-ResourceSlot { param($Slot) $script:releasedDriverSlot = $Slot }
        function Test-MemoryReserve { param($AvailableGB) return @{ Ok = $true } }
        function dotnet {
            Assert-Contains $args '-maxcpucount:4' 'dotnet receives the job limit'
            Assert-True ([bool]($args -match '^-p:CustomAfterMicrosoftCommonTargets=.+conformance-driver-overrides\.targets$')) 'dotnet receives the package override'
            Assert-True ([bool]$env:HC_CONFORMANCE_SUITE) 'build never tries to clone the fixture suite'
            $global:LASTEXITCODE = 1
            'synthetic publish failure'
        }
        $env:HC_CONFORMANCE_SUITE = $null
        $script:releasedDriverSlot = $null
        $message = ''
        try { Invoke-ConformanceDriverPublish -Project 'driver.csproj' -Output 'unused' -Jobs 4 }
        catch { $message = $_.Exception.Message }
        Assert-True ($message -match 'synthetic publish failure') 'failed dotnet invocation is reported'
        Assert-Equal 'test-slot' $script:releasedDriverSlot 'failed publish releases its build slot'
        Assert-False ([bool]$env:HC_CONFORMANCE_SUITE) 'temporary suite override is removed'
    } finally {
        ${function:Enter-ResourceSlot} = $savedEnter
        ${function:Exit-ResourceSlot} = $savedExit
        ${function:Test-MemoryReserve} = $savedMemory
        $env:HC_CONFORMANCE_SUITE = $savedSuite
        Remove-Item function:dotnet -ErrorAction SilentlyContinue
    }
}


Test-Case 'a build-slot timeout is a TIMEOUT that names the wait, and real failures are not' {
    Assert-True (Test-PrelandTimeoutExit 15) 'exit 15 is the build-slot timeout'
    foreach ($code in 0, 1, 30, 40, 42) { Assert-False (Test-PrelandTimeoutExit $code) "exit $code is not a timeout" }
    $detail = Get-PrelandTimeoutDetail -Lines @('[pg] timed out after 1800s waiting for a build slot (max 2 concurrent across all worktrees) -- x') -ExitCode 15
    Assert-True ($detail -match '^TIMEOUT: waited 1800s for a build slot') "detail must name the duration and the slot: $detail"
    Assert-False ($detail -match 'clippy') 'a timeout must not blame the check'
}

Test-Case 'motif_contract runs with foma-tools when pg-cli, pg-keyboard or pg-service changed, once, and not otherwise (#1346)' {
    $cli = Get-PrelandMotifContractGate -ChangedPaths @('rust/crates/pg-cli/src/main.rs')
    Assert-True $cli.Run 'pg-cli change'
    Assert-True (Get-PrelandMotifContractGate -ChangedPaths @('rust/crates/pg-keyboard/data/layouts.json')).Run 'pg-keyboard change'
    Assert-True (Get-PrelandMotifContractGate -ChangedPaths @('rust/crates/pg-service/src/lib.rs')).Run 'pg-service change'
    Assert-False (Get-PrelandMotifContractGate -ChangedPaths @('rust/crates/pg-parse/src/lib.rs', 'docs/a.md')).Run 'unrelated change'
    Assert-True (Get-PrelandMotifContractGate -ChangedPaths @() -ForceReason 'forced by -All').Run 'forced'
    Assert-False (Get-PrelandMotifContractGate -ChangedPaths @('rust/crates/pg-cli/src/main.rs') -PgCliGatesRun $true).Run 'pg-cli-gates already runs it'
    Assert-True (($script:PrelandMotifContractArgs -join ' ') -match '-TestTarget motif_contract --features pg-cli/foma-tools') 'feature on'
}

Test-Case 'preland exits 42 for any failure, 43 for a timeout alone, 0 otherwise' {
    $pass = [PSCustomObject]@{ Status = 'PASS' }
    $fail = [PSCustomObject]@{ Status = 'FAIL' }
    $timeout = [PSCustomObject]@{ Status = 'TIMEOUT' }
    $skipped = [PSCustomObject]@{ Status = 'SKIPPED' }
    Assert-Equal 0 (Get-PrelandExitCode @($pass, $skipped))
    Assert-Equal 43 (Get-PrelandExitCode @($pass, $timeout, $skipped))
    Assert-Equal 42 (Get-PrelandExitCode @($pass, $fail))
    Assert-Equal 42 (Get-PrelandExitCode @($timeout, $fail)) 'a real failure keeps the failure exit code'
    Assert-Equal 42 $script:ExitCodePrelandFailed
    Assert-Equal 43 $script:ExitCodePrelandTimeout
}

Test-Case 'the fmt step passes on a clean check and names every file rustfmt would change' {
    Assert-True (Get-PrelandFmtVerdict -Lines @() -ExitCode 0).Ok
    $lines = @('Diff in /r/crates/a/src/lib.rs:3:', '-x', '+y', 'Diff in /r/crates/a/src/lib.rs:9:', 'Diff in /r/crates/b/src/main.rs:1:')
    $v = Get-PrelandFmtVerdict -Lines $lines -ExitCode 1
    Assert-False $v.Ok
    Assert-True ($v.Detail -match 'crates/a/src/lib.rs' -and $v.Detail -match 'crates/b/src/main.rs') "must name both files: $($v.Detail)"
    Assert-False (Get-PrelandFmtVerdict -Lines @('error: couldn''t read') -ExitCode 1).Ok 'a rustfmt error with no diff still fails'
}

Test-Case 'a conformance pangloss build that times out for a slot is a TIMEOUT, not a build failure' {
    $lines = @('[pg] timed out after 1800s waiting for a build slot (max 2 concurrent across all worktrees) -- x')
    $o = Get-PrelandBuildOutcome -ExitCode 15 -Lines $lines
    Assert-Equal 'TIMEOUT' $o.Status
    Assert-True ($o.Detail -match 'waited 1800s for a build slot') "detail names the wait: $($o.Detail)"
    Assert-False ($o.Detail -match 'build failed') 'must not read as a build failure'
    $f = Get-PrelandBuildOutcome -ExitCode 101 -Lines @()
    Assert-Equal 'FAIL' $f.Status
    Assert-True ($f.Detail -match 'pangloss build failed \(pg.ps1 exit 101\)') $f.Detail
    Assert-Equal 'PASS' (Get-PrelandBuildOutcome -ExitCode 0 -Lines @()).Status
}

Test-Case 'wasm-api runs when pg-wasm or check-wasm-api.js changes, and skips otherwise (#1353)' {
    Assert-True (Get-PrelandWasmApiGate -ChangedPaths @('rust/crates/pg-wasm/src/lib.rs')).Run 'pg-wasm source change'
    Assert-True (Get-PrelandWasmApiGate -ChangedPaths @('rust/crates/pg-wasm/Cargo.toml')).Run 'pg-wasm manifest change'
    Assert-True (Get-PrelandWasmApiGate -ChangedPaths @('rust/tools/check-wasm-api.js')).Run 'check-wasm-api.js change'
    Assert-False (Get-PrelandWasmApiGate -ChangedPaths @('rust/crates/pg-parse/src/lib.rs', 'docs/a.md')).Run 'unrelated change'
    Assert-False (Get-PrelandWasmApiGate -ChangedPaths @('rust/crates/pg-wasm-other/src/lib.rs')).Run 'prefix-similar crate must not match'
    Assert-True (Get-PrelandWasmApiGate -ChangedPaths @() -ForceReason 'forced by -All').Run 'forced'
    Assert-Equal '-Mode build -Package pg-wasm -DebugProfile --target wasm32-unknown-unknown' ($script:PrelandWasmApiBuildArgs -join ' ')
}

Test-Case 'pg_wasm.wasm is located from the build child target dir and missing WASM tools give install hints (#1353)' {
    $lines = @('[pg] cargo build -p pg-wasm --target wasm32-unknown-unknown  (target-dir: D:\t\wt, runner: cargo build)')
    Assert-Equal ([IO.Path]::Combine('D:\t\wt', 'wasm32-unknown-unknown', 'debug', 'pg_wasm.wasm')) (Get-PgWasmFromBuildOutput -Lines $lines -RustRoot 'R:\rust')
    $default = @('[pg] cargo build -p pg-wasm --target wasm32-unknown-unknown  (target-dir: <default>, runner: cargo build)')
    Assert-Equal ([IO.Path]::Combine('R:\rust', 'target', 'wasm32-unknown-unknown', 'debug', 'pg_wasm.wasm')) (Get-PgWasmFromBuildOutput -Lines $default -RustRoot 'R:\rust')
    Assert-True ($null -eq (Get-PgWasmFromBuildOutput -Lines @('[pg] lint gate: cargo clippy') -RustRoot 'R:\rust')) 'no build line means no wasm'

    Assert-True ($null -eq (Get-WasmApiPrereqError -HasWasmTarget $true -HasWasmBindgen $true -HasNode $true)) 'all tools present'
    $noTarget = Get-WasmApiPrereqError -HasWasmTarget $false -HasWasmBindgen $true -HasNode $true
    Assert-True ($noTarget -match 'rustup target add wasm32-unknown-unknown') "missing target names install hint: $noTarget"
    $noBindgen = Get-WasmApiPrereqError -HasWasmTarget $true -HasWasmBindgen $false -HasNode $true
    Assert-True ($noBindgen -match 'cargo install wasm-bindgen-cli --version 0\.2\.126 --locked') "missing wasm-bindgen names install hint: $noBindgen"
    $noNode = Get-WasmApiPrereqError -HasWasmTarget $true -HasWasmBindgen $true -HasNode $false
    Assert-True ($noNode -match 'node') "missing node is named: $noNode"
}

Test-Case 'check-wasm-api.js accepts an explicit package dir and fails on a changed signature (#1353)' {
    $temp = New-TestTempDir -Prefix 'pg-wasm-api-check'
    try {
        $checkScript = Join-Path $PSScriptRoot '..\check-wasm-api.js'
        Assert-True (Test-Path -LiteralPath $checkScript) 'check-wasm-api.js exists'
        $methods = @(
            'allUsefulForms(): any;',
            'answer(form_id: string, judgment: any): any;',
            'finalSelection(): any;',
            'matrix(): any;',
            'nextForm(): any;',
            'remainingSignatures(): any;',
            'undo(): boolean;'
        )
        $pgMethods = @(
            'addSuppliedEntry(request: any): any;',
            'call(request_json: string, on_partial?: Function | null): string;',
            'callWithCancel(request_json: string, cancel_view?: Int32Array | null, on_partial?: Function | null): string;',
            'classCatalog(): any;',
            'classificationMatrix(request: any): any;',
            'clearSuppliedEntries(request: any): any;',
            'exportSuppliedLexicon(): any;',
            'getSuppliedEntry(id: string): any;',
            'importSuppliedLexicon(request: any): any;',
            'listSuppliedEntries(): any;',
            'ready(): string;',
            'removeSuppliedEntry(request: any): any;',
            'searchSuppliedEntries(request: any): any;',
            'setEntryAuthority(request: any): any;',
            'setGlossLanguage(request: any): any;',
            'updateSuppliedEntry(request: any): any;',
            'withDocumentStatsLimits(max_bytes: number, max_docs: number): PanGlossGrammar;',
            'withSources(sources_json: string): PanGlossGrammar;'
        )
        $sessionMethods = @(
            'call(request_json: string, on_partial?: Function | null): string;',
            'callWithCancel(request_json: string, cancel_view?: Int32Array | null, on_partial?: Function | null): string;',
            'ready(): string;'
        )
        $builderMethods = @(
            'addDictionary(language: string, aff: string, dic: string, pgdict_json: string, word_list?: string | null): PanGlossSessionBuilder;',
            'addGrammarXml(xml: string, language_override?: string | null): PanGlossSessionBuilder;',
            'addPack(bytes: Uint8Array, language_override?: string | null): PanGlossSessionBuilder;',
            'build(): PanGlossSession;',
            'withDocumentStatsLimits(max_bytes: number, max_docs: number): PanGlossSessionBuilder;',
            'withSources(sources_json: string): PanGlossSessionBuilder;',
            'withTextPolicy(text_policy_toml: string): PanGlossSessionBuilder;',
            'withWordMemCapMib(mib: number): PanGlossSessionBuilder;',
            'withoutWorkLimits(): PanGlossSessionBuilder;'
        )
        $dts = "export class ClassificationGuide {`n" + ($methods -join "`n") + "`n}`nexport class PanGlossGrammar {`n" + ($pgMethods -join "`n") + "`n}`nexport class PanGlossSession {`n" + ($sessionMethods -join "`n") + "`n}`nexport class PanGlossSessionBuilder {`n" + ($builderMethods -join "`n") + "`n}`n"
        $jsNames = @('allUsefulForms', 'answer', 'finalSelection', 'matrix', 'nextForm', 'remainingSignatures', 'undo')
        $pgJsNames = @('addSuppliedEntry', 'call', 'callWithCancel', 'classCatalog', 'classificationMatrix', 'clearSuppliedEntries', 'exportSuppliedLexicon', 'getSuppliedEntry', 'importSuppliedLexicon', 'listSuppliedEntries', 'ready', 'removeSuppliedEntry', 'searchSuppliedEntries', 'setEntryAuthority', 'setGlossLanguage', 'updateSuppliedEntry', 'withDocumentStatsLimits', 'withSources')
        $js = "class ClassificationGuide {`n" + (($jsNames | ForEach-Object { "    $_() {}" }) -join "`n") + "`n}`nclass PanGlossGrammar {`n" + (($pgJsNames | ForEach-Object { "    $_() {}" }) -join "`n") + "`n}`nclass PanGlossSession {`n" + ((@('call', 'callWithCancel', 'ready') | ForEach-Object { "    $_() {}" }) -join "`n") + "`n}`nclass PanGlossSessionBuilder {`n" + ((@('addDictionary', 'addGrammarXml', 'addPack', 'build', 'withDocumentStatsLimits', 'withSources', 'withTextPolicy', 'withWordMemCapMib', 'withoutWorkLimits') | ForEach-Object { "    $_() {}" }) -join "`n") + "`n}`n"
        $future = [DateTime]::UtcNow.AddMinutes(5)
        foreach ($pair in @(@('pg_wasm.d.ts', $dts), @('pg_wasm.js', $js), @('pg_wasm_bg.wasm', 'wasm'))) {
            $p = Join-Path $temp $pair[0]
            Set-Content -LiteralPath $p -Value $pair[1]
            [IO.File]::SetLastWriteTimeUtc($p, $future)
        }
        $okOut = & node $checkScript $temp 2>&1 | Out-String
        Assert-Equal 0 $LASTEXITCODE "valid generated API must pass: $okOut"

        $brokenDts = $dts -replace 'ready\(\): string;', 'ready(extra: number): string;'
        Set-Content -LiteralPath (Join-Path $temp 'pg_wasm.d.ts') -Value $brokenDts
        [IO.File]::SetLastWriteTimeUtc((Join-Path $temp 'pg_wasm.d.ts'), $future)
        $badOut = & node $checkScript $temp 2>&1 | Out-String
        Assert-True ($LASTEXITCODE -ne 0) 'changed signature must fail check-wasm-api.js'
        Assert-True ($badOut -match 'PanGlossGrammar\.ready') "failure must name the changed method: $badOut"
    } finally {
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'preland.ps1 wires wasm-api with wasm32 target, wasm-bindgen and check-wasm-api.js (#1353)' {
    $preland = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\preland.ps1')
    Assert-True ($preland -match 'Get-PrelandWasmApiGate') 'preland gates wasm-api'
    Assert-True ($preland -match '--target wasm32-unknown-unknown') 'preland passes wasm32 target'
    Assert-True ($preland -match 'wasm-bindgen') 'preland runs wasm-bindgen'
    Assert-True ($preland -match 'check-wasm-api\.js') 'preland runs check-wasm-api.js'
    Assert-True ($preland -match "Add-Result 'wasm-api'") 'preland records wasm-api result'
}

Test-Case 'wasm-size runs on pg-wasm dependency closure or wasm size/package scripts, and skips otherwise (#1421)' {
    foreach ($p in @(
        'rust/crates/pg-wasm/src/lib.rs',
        'rust/crates/pg-service/src/lib.rs',
        'rust/crates/pg-grammar/src/lib.rs',
        'rust/crates/pg-lexicon/src/lib.rs',
        'rust/tools/wasm-package.sh',
        'rust/tools/wasm-size-budget.sh',
        'rust/tools/wasm-size-budget.js',
        'rust/tools/wasm-size-budget.json',
        'rust/tools/f4-wasm-smoke.js',
        'rust/Cargo.lock'
    )) {
        Assert-True (Get-PrelandWasmSizeGate -ChangedPaths @($p)).Run "$p must trigger wasm-size"
    }
    foreach ($p in @('rust/crates/pg-cli/src/main.rs', 'rust/crates/pg-foma/src/lib.rs', 'rust/crates/pg-keyboard/src/lib.rs', 'docs/notes.md')) {
        Assert-False (Get-PrelandWasmSizeGate -ChangedPaths @($p)).Run "$p must not trigger wasm-size"
    }
    Assert-True (Get-PrelandWasmSizeGate -ChangedPaths @() -ForceReason 'forced by -All').Run 'forced'
    Assert-Equal '-Mode build -Package pg-wasm --target wasm32-unknown-unknown' ($script:PrelandWasmSizeBuildArgs -join ' ')
}

Test-Case 'PrelandWasmSizeRoots covers every non-optional normal workspace dependency of pg-wasm (#1421)' {
    $manifest = Join-Path $PSScriptRoot '..\..\Cargo.toml'
    $json = & cargo metadata --no-deps --offline --format-version 1 --manifest-path $manifest 2>$null
    Assert-Equal 0 $LASTEXITCODE 'cargo metadata must succeed'
    $meta = ($json -join "`n") | ConvertFrom-Json
    $byName = @{}
    foreach ($pkg in $meta.packages) { $byName[$pkg.name] = $pkg }
    $seen = [System.Collections.Generic.HashSet[string]]::new()
    $queue = [System.Collections.Generic.Queue[string]]::new()
    $queue.Enqueue('pg-wasm')
    while ($queue.Count -gt 0) {
        $name = $queue.Dequeue()
        if (-not $seen.Add($name)) { continue }
        foreach ($dep in $byName[$name].dependencies) {
            if ($dep.path -and -not $dep.optional -and $dep.kind -ne 'dev') {
                $queue.Enqueue($dep.name)
            }
        }
    }
    foreach ($crate in $seen) {
        Assert-True ($script:PrelandWasmSizeRoots -contains "rust/crates/$crate/") "PrelandWasmSizeRoots is missing pg-wasm closure crate: $crate"
    }
}

Test-Case 'wasm-size locates release pg_wasm.wasm, resolves ~/.local/binaryen wasm-opt, and gives install hints (#1421)' {
    $lines = @('[pg] cargo build --release -p pg-wasm --target wasm32-unknown-unknown  (target-dir: D:\t\wt, runner: cargo build)')
    Assert-Equal ([IO.Path]::Combine('D:\t\wt', 'wasm32-unknown-unknown', 'release', 'pg_wasm.wasm')) (Get-PgWasmFromBuildOutput -Lines $lines -RustRoot 'R:\rust' -Release)
    $default = @('[pg] cargo build --release -p pg-wasm --target wasm32-unknown-unknown  (target-dir: <default>, runner: cargo build)')
    Assert-Equal ([IO.Path]::Combine('R:\rust', 'target', 'wasm32-unknown-unknown', 'release', 'pg_wasm.wasm')) (Get-PgWasmFromBuildOutput -Lines $default -RustRoot 'R:\rust' -Release)

    $temp = New-TestTempDir -Prefix 'pg-wasm-opt-resolve'
    try {
        $noOpt = Resolve-WasmOptPath -HomeDir $temp -CommandResolver { param($n) $null }
        Assert-True ($null -eq $noOpt) 'absent wasm-opt returns null'
        $binDir = Join-Path (Join-Path (Join-Path (Join-Path $temp '.local') 'binaryen') 'node_modules') 'binaryen/bin'
        $null = New-Item -ItemType Directory -Force -Path $binDir
        $fallback = Join-Path $binDir 'wasm-opt'
        Set-Content -LiteralPath $fallback -Value 'stub'
        $found = Resolve-WasmOptPath -HomeDir $temp -CommandResolver { param($n) $null }
        Assert-Equal $fallback $found 'fallback ~/.local/binaryen wasm-opt must be resolved when absent from PATH'
    } finally {
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }

    Assert-True ($null -eq (Get-WasmSizePrereqError -HasWasmTarget $true -HasWasmBindgen $true -HasNode $true -HasWasmOpt $true -HasBash $true)) 'all tools present'
    $noWasmOpt = Get-WasmSizePrereqError -HasWasmTarget $true -HasWasmBindgen $true -HasNode $true -HasWasmOpt $false -HasBash $true
    Assert-True ($noWasmOpt -match 'binaryen@132\.0\.0') "missing wasm-opt names install hint: $noWasmOpt"
    $noBash = Get-WasmSizePrereqError -HasWasmTarget $true -HasWasmBindgen $true -HasNode $true -HasWasmOpt $true -HasBash $false
    Assert-True ($noBash -match 'bash') "missing bash is named: $noBash"
}

Test-Case 'preland.ps1 wires wasm-size with wasm-size-budget.sh and isolated temp dir (#1421)' {
    $preland = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\preland.ps1')
    Assert-True ($preland -match 'Get-PrelandWasmSizeGate') 'preland gates wasm-size'
    Assert-True ($preland -match 'wasm-size-budget\.sh') 'preland runs wasm-size-budget.sh'
    Assert-True ($preland -match 'PANGLOSS_WASM_SIZE_DIR') 'preland isolates wasm-size temp dir'
    Assert-True ($preland -match "Add-Result 'wasm-size'") 'preland records wasm-size result'
}

Test-Case 'no RAM for the test temp root is an environment stop, in a child build and in the driver run' -LinuxOnly 'the temp root is Linux only' {
    $old = $env:PANGLOSS_TEST_TMP_WAIT_SECONDS
    try {
        $env:PANGLOSS_TEST_TMP_WAIT_SECONDS = '0'
        $blocker = (Enter-PgRunTempRoot -LeaveProcessEnv -TmpfsDir '/no/such/dir').Blocker
    } finally { $env:PANGLOSS_TEST_TMP_WAIT_SECONDS = $old }
    Assert-Equal $script:ExitCodeTestTmpRam $blocker.Code $blocker.Message
    $child = Get-PrelandBuildOutcome -ExitCode $blocker.Code -Lines @("[pg] $($blocker.Message)")
    Assert-Equal 'KILLED' $child.Status $child.Detail
    Assert-True ($child.Detail -match 'not enough RAM') $child.Detail
    $driver = Get-PrelandDriverFault -DriverRun ([PSCustomObject]@{ Problem = $blocker.Message; Result = $null })
    Assert-True ($driver -match 'not enough RAM') "driver: $driver"
}

Test-Case 'passing the temp root cap is a failure, though it shares exit 46 and kills the processes' {
    $cap = Get-PgCapMessage -Peak 200MB -Cap 96MB
    foreach ($code in $script:ExitCodeTestTmpRam, 137) {
        $child = Get-PrelandBuildOutcome -ExitCode $code -Lines @("[pg] $cap")
        Assert-Equal 'FAIL' $child.Status "exit $code`: $($child.Detail)"
        $run = [PSCustomObject]@{ Problem = $cap; Result = [PSCustomObject]@{ Lines = @(); ExitCode = $code } }
        Assert-True ($null -eq (Get-PrelandDriverFault -DriverRun $run)) "driver exit $code"
        Assert-False (Get-PrelandDriverVerdict -DriverRun $run).Ok "driver exit $code"
    }
}

Write-TestSummary
