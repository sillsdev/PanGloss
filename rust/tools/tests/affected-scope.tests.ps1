. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

function New-Pkg([string]$Name, [string[]]$Deps = @(), [string[]]$DevDeps = @()) {
    [PSCustomObject]@{ Name = $Name; Dir = "rust/crates/$Name"; HasDoctests = $true; Deps = $Deps; DevDeps = $DevDeps }
}
$pkgs = @(
    (New-Pkg 'leaf'),
    (New-Pkg 'mid' @('leaf')),
    (New-Pkg 'top' @('mid')),
    (New-Pkg 'other'),
    (New-Pkg 'helper' @() @('other')),
    (New-Pkg 'pg-conformance-fixtures' @('mid') @('helper'))
)

Test-Case 'a change selects its crate and the conformance package built from it, not the crates depending on it' {
    $s = Get-AffectedScope -ChangedPaths @('rust/crates/leaf/src/lib.rs') -Packages $pkgs
    Assert-False $s.Global 'not global'
    Assert-Equal 'leaf' ($s.Changed -join ',') 'changed'
    Assert-Equal 'leaf,pg-conformance-fixtures' ($s.Test -join ',') 'mid and top are left to the merge queue'
}

Test-Case 'a crate the conformance package is not built from selects only itself' {
    Assert-Equal 'top' ((Get-AffectedScope -ChangedPaths @('rust/crates/top/src/a.rs') -Packages $pkgs).Test -join ',')
    Assert-Equal 'other' ((Get-AffectedScope -ChangedPaths @('rust/crates/other/src/a.rs') -Packages $pkgs).Test -join ',') 'a dev-dependency of a dependency is not built into it'
}

Test-Case 'the conformance package is built from its dev-dependencies too' {
    Assert-Equal 'helper,pg-conformance-fixtures' ((Get-AffectedScope -ChangedPaths @('rust/crates/helper/src/a.rs') -Packages $pkgs).Test -join ',')
}

Test-Case 'in this workspace a parser crate reaches conformance and a crate above the parser does not' {
    $rust = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
    $real = @(Get-WorkspacePackages -RustRoot $rust -RepoRoot (Split-Path -Parent $rust))
    $built = @(Get-ConformanceCrates -Packages $real)
    Assert-Contains $built 'pg-rules'
    Assert-Contains $built 'pg-parse'
    Assert-False ($built -contains 'pg-service') 'pg-service depends on the parser; the conformance package does not use it'
}

Test-Case 'a longer crate directory wins over a shorter prefix' {
    $nested = @($pkgs) + @([PSCustomObject]@{ Name = 'leaf-sub'; Dir = 'rust/crates/leaf/sub'; HasDoctests = $true; Deps = @('leaf'); DevDeps = @() })
    $s = Get-AffectedScope -ChangedPaths @('rust/crates/leaf/sub/src/x.rs') -Packages $nested
    Assert-Equal 'leaf-sub' ($s.Changed -join ',') 'nested owner'
}

Test-Case 'docs, CI and tooling changes map to no crate' {
    $s = Get-AffectedScope -ChangedPaths @('docs/a.md', '.github/workflows/x.yml', 'rust/tools/pg.ps1', 'rust/README.md') -Packages $pkgs
    Assert-False $s.Global 'inert paths are not global'
    Assert-Equal 0 $s.Changed.Count 'nothing to run'
}

Test-Case 'a fixture input maps to the crates that read it, from the one map' {
    $real = @('pg-cli', 'pg-ffi', 'pg-lexicon', 'pg-rules', 'pg-other') | ForEach-Object { New-Pkg $_ }
    $s = Get-AffectedScope -ChangedPaths @('rust/tools/fixtures/supplied-lexicon-host-smoke.xml') -Packages $real
    Assert-False $s.Global 'a fixture is not global'
    Assert-Equal 'pg-cli,pg-ffi,pg-lexicon,pg-rules,pg-service,pg-wasm' ($s.Changed -join ',') 'readers of rust/tools/fixtures'
    Assert-Equal 'pg-conformance-fixtures,pg-parse' ((Get-AffectedScope -ChangedPaths @('rust/tools/corpus-manifest.json') -Packages $real).Changed -join ',') 'readers of the corpus manifest'
    Assert-Equal 'pg-cli' ((Get-AffectedScope -ChangedPaths @('docs/formats/a.md') -Packages $real).Changed -join ',') 'docs/formats readers'
    Assert-Equal 0 @((Get-AffectedScope -ChangedPaths @('rust/tools/pg.ps1') -Packages $real).Changed).Count 'other tooling stays inert'
}

Test-Case 'shared paths fall back to the full suite' {
    foreach ($path in @('rust/Cargo.toml', 'rust/Cargo.lock', 'rust/.config/nextest.toml', 'rust/rust-toolchain.toml',
            '.cargo/config.toml', './.cargo/config.toml',
            'conformance-staging/a/words.yaml', 'conformance.commit', 'rust/stray.rs')) {
        $s = Get-AffectedScope -ChangedPaths @('rust/crates/leaf/src/lib.rs', $path) -Packages $pkgs
        Assert-True $s.Global "$path must be global"
    }
}

Test-Case 'the selected packages reach both runners as -p arguments' {
    foreach ($useNextest in @($true, $false)) {
        $run = Get-CargoTestInvocation -Mode test -UseNextest $useNextest -DebugProfile $false -TestThreads 2 -ExtraArgs @('-p', 'a', '-p', 'b')
        Assert-True (($run.CargoArgs -join '|') -match '\|-p\|a\|-p\|b') ($run.CargoArgs -join ' ')
    }
    $doc = Get-DoctestInvocation -DebugProfile:$false -TestThreads 2 -ExtraArgs @('-p', 'a', '-p', 'b', '--no-tests=warn')
    Assert-Equal 'test|--doc|--locked|--profile|pg-test-opt|-p|a|-p|b|--no-fail-fast|--|--test-threads|2' ($doc -join '|') 'doctests take the same packages'
}

Test-Case 'a moved file counts where it left as well as where it arrived' {
    $repo = New-TestTempDir
    & git -C $repo init -q
    New-Item -ItemType Directory -Force -Path "$repo/a", "$repo/b" | Out-Null
    [IO.File]::WriteAllText("$repo/a/x.rs", "pub fn x() {}`n")
    & git -C $repo add -A
    & git -C $repo -c user.name=t -c user.email=t@t commit -q -m init
    & git -C $repo mv a/x.rs b/x.rs
    Assert-Equal 'a/x.rs,b/x.rs' ((Get-ChangedPaths -RepoRoot $repo -Base HEAD) -join ',')
}

Write-TestSummary
