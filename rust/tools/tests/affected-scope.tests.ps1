. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

function New-Pkg([string]$Name, [string[]]$Deps = @(), [bool]$Lib = $true) {
    [PSCustomObject]@{ Name = $Name; Dir = "rust/crates/$Name"; HasDoctests = $Lib; Deps = $Deps }
}
$pkgs = @(
    (New-Pkg 'leaf'),
    (New-Pkg 'mid' @('leaf')),
    (New-Pkg 'top' @('mid') $false),
    (New-Pkg 'other')
)

Test-Case 'a source change maps to its crate and the crates depending on it' {
    $s = Get-AffectedScope -ChangedPaths @('rust/crates/mid/src/lib.rs') -Packages $pkgs
    Assert-False $s.Global 'not global'
    Assert-Equal 'mid' ($s.Changed -join ',') 'changed'
    Assert-Equal 'mid,top' ($s.Closure -join ',') 'closure includes dependents only'
}

Test-Case 'a longer crate directory wins over a shorter prefix' {
    $nested = @($pkgs) + @([PSCustomObject]@{ Name = 'leaf-sub'; Dir = 'rust/crates/leaf/sub'; HasDoctests = $true; Deps = @('leaf') })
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
    Assert-Equal 'pg-cli' ((Get-AffectedScope -ChangedPaths @('docs/formats/a.md') -Packages $real).Changed -join ',') 'docs/formats readers'
    Assert-Equal 0 @((Get-AffectedScope -ChangedPaths @('rust/tools/pg.ps1') -Packages $real).Changed).Count 'other tooling stays inert'
}

Test-Case 'shared paths fall back to the full suite' {
    foreach ($path in @('rust/Cargo.toml', 'rust/Cargo.lock', 'rust/.config/nextest.toml', 'rust/rust-toolchain.toml',
            'conformance-staging/a/words.yaml', 'conformance.commit', 'rust/stray.rs')) {
        $s = Get-AffectedScope -ChangedPaths @('rust/crates/leaf/src/lib.rs', $path) -Packages $pkgs
        Assert-True $s.Global "$path must be global"
    }
}

Test-Case 'two changed crates union their dependents' {
    $s = Get-AffectedScope -ChangedPaths @('rust/crates/other/src/a.rs', 'rust/crates/leaf/Cargo.toml') -Packages $pkgs
    Assert-Equal 'leaf,other' ($s.Changed -join ',') 'changed'
    Assert-Equal 'leaf,mid,other,top' ($s.Closure -join ',') 'closure'
}

Test-Case 'doctest scope takes the package list' {
    $doc = Get-DoctestInvocation -DebugProfile:$false -TestThreads 2 -Packages @('a', 'b') -ExtraArgs @('-E', 'rdeps(a)')
    Assert-Equal 'test|--doc|--locked|--profile|pg-test-opt|-p|a|-p|b|--no-fail-fast|--|--test-threads|2' ($doc -join '|') 'args'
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
