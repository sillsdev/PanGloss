<#
  .DESCRIPTION
  Canaries for the pass-reuse key (rust/tools/_pass-key.ps1) on a throwaway repository with fake tool facts, so nothing
  compiles: what must change the key, what must give none, and when a passed run is voided.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"
. "$PSScriptRoot\..\_timings.ps1"

$script:Tools = [ordered]@{ rustc = 'rustc 1.0.0'; 'tool:cc' = '/usr/bin/cc|1|1'; 'tool:node' = '/usr/bin/node|1|1' }
$script:Utf8NoBom = [Text.UTF8Encoding]::new($false)

function Write-LfText([string]$Path, [string]$Text) {
    [IO.File]::WriteAllText($Path, $Text, $script:Utf8NoBom)
}

function Add-LfText([string]$Path, [string]$Text) {
    [IO.File]::AppendAllText($Path, $Text, $script:Utf8NoBom)
}

function Invoke-Git([string]$Dir) {
    $out = & git -C $Dir -c user.name=t -c user.email=t@example.invalid -c commit.gpgsign=false -c core.hooksPath=/dev/null -c core.autocrlf=false -c protocol.file.allow=always @args 2>&1
    if ($LASTEXITCODE -ne 0) { throw "git $args failed: $out" }
    $out
}

function New-Repo([string]$Dir, [hashtable]$Files) {
    New-Item -ItemType Directory -Force -Path $Dir | Out-Null
    Invoke-Git $Dir init --quiet --initial-branch=main | Out-Null
    Invoke-Git $Dir config core.autocrlf false | Out-Null
    foreach ($name in $Files.Keys) {
        $path = Join-Path $Dir $name
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $path) | Out-Null
        Write-LfText $path $Files[$name]
    }
    Invoke-Git $Dir add -A | Out-Null
    Invoke-Git $Dir commit --quiet -m one | Out-Null
}

# A worktree with a pinned conformance/ clone, a machine/ submodule and an ignored rust/.cargo/config.toml slot.
function New-Fixture {
    $root = New-TestTempDir 'key'
    New-Repo "$root/suite" @{ 'fixtures/a.yaml' = "word: a`n" }
    New-Repo "$root/engine" @{ 'e.cs' = "class E;`n" }
    $repo = "$root/parent/repo"
    New-Repo $repo @{
        '.gitattributes' = "* text=auto eol=lf`n"
        '.gitignore' = "/conformance/`n/.tmp/`n/rust/target/`n/samples/`n"
        'rust/.gitignore' = "/.cargo/config.toml`n"
        'rust/crates/a/src/lib.rs' = "pub fn a() {}`n"
    }
    Invoke-Git $repo clone --quiet "$root/suite" conformance | Out-Null
    Invoke-Git "$repo/conformance" config core.autocrlf false | Out-Null
    Write-LfText "$repo/conformance.commit" "$(Invoke-Git "$root/suite" rev-parse HEAD)`n"
    Invoke-Git $repo submodule add --quiet "$root/engine" machine | Out-Null
    Invoke-Git "$repo/machine" config core.autocrlf false | Out-Null
    Invoke-Git $repo add -A | Out-Null
    Invoke-Git $repo commit --quiet -m two | Out-Null
    Invoke-Git $repo update-ref refs/remotes/origin/main HEAD | Out-Null
    New-Item -ItemType Directory -Force -Path "$root/home" | Out-Null
    [PSCustomObject]@{ Root = $root; Repo = $repo; Env = @{ HOME = "$root/home"; PATH = '/usr/bin' } }
}

function Get-Key($F, [hashtable]$Bound = @{ Mode = 'test' }, [hashtable]$Extra = @{}, $Tools = $script:Tools) {
    $environment = $F.Env.Clone()
    foreach ($k in $Extra.Keys) { $environment[$k] = $Extra[$k] }
    Get-PgPassKey -Mode $Bound.Mode -RepoRoot $F.Repo -Bound $Bound -Environment $environment -ToolFacts $Tools
}

function Assert-Keyed($Made) { Assert-True ($Made.Key -cmatch '^PanGloss:(check|test):[0-9a-f]{64}$') "no key: $($Made.Reason)" }
function Assert-NoKey($Made, [string]$Why) { Assert-True ($null -eq $Made.Key) 'a key was made'; Assert-True ($Made.Reason -match $Why) "reason: $($Made.Reason)" }

$f = New-Fixture
$base = (Get-Key $f).Key

Test-Case 'canary 1: the same state gives the same key, in the stile key charset' {
    Assert-Keyed (Get-Key $f)
    Assert-Equal $base (Get-Key $f).Key
    Assert-True ($base.Length -le 200)
}

Test-Case 'canary 2: a tracked edit and a new untracked file each change the key, and leave the real index alone' {
    $index = (Invoke-Git $f.Repo diff --cached --name-only) -join ','
    Add-LfText "$($f.Repo)/rust/crates/a/src/lib.rs" "// x`n"
    $edited = (Get-Key $f).Key
    Assert-True ($edited -and $edited -ne $base) 'edit'
    Invoke-Git $f.Repo checkout --quiet -- rust | Out-Null
    Write-LfText "$($f.Repo)/rust/crates/a/src/new.rs" 'x'
    $added = (Get-Key $f).Key
    Assert-True ($added -and $added -ne $base -and $added -ne $edited) 'new file'
    Assert-Equal $index ((Invoke-Git $f.Repo diff --cached --name-only) -join ',')
    Remove-Item "$($f.Repo)/rust/crates/a/src/new.rs"
    Assert-Equal $base (Get-Key $f).Key
}

Test-Case 'canary 3: an edited or added fixture in conformance/ at the pin gives no key' {
    Write-LfText "$($f.Repo)/conformance/fixtures/a.yaml" "word: b`n"
    Assert-NoKey (Get-Key $f) 'conformance/ has local changes'
    $sync = Sync-ConformanceSuite -RepoRoot $f.Repo
    Assert-False $sync.Ok
    Assert-Equal 'dirty' $sync.Mode
    Invoke-Git "$($f.Repo)/conformance" checkout --quiet -- . | Out-Null
    Write-LfText "$($f.Repo)/conformance/fixtures/b.yaml" "word: b`n"
    Assert-Equal 'dirty' (Sync-ConformanceSuite -RepoRoot $f.Repo).Mode
    Assert-NoKey (Get-Key $f) 'conformance/ has local changes'
    Remove-Item "$($f.Repo)/conformance/fixtures/b.yaml"
    Assert-True (Sync-ConformanceSuite -RepoRoot $f.Repo).Ok
    Assert-Equal $base (Get-Key $f).Key
}

Test-Case 'canary 4: a dirty machine/ is named, and conformance-test is never keyed' {
    Assert-Equal '' (Get-PgMachineProblem -RepoRoot $f.Repo)
    Write-LfText "$($f.Repo)/machine/e.cs" "class F;`n"
    Assert-True ((Get-PgMachineProblem -RepoRoot $f.Repo) -match 'local changes')
    Assert-NoKey (Get-Key $f @{ Mode = 'conformance-test'; Scope = 'all' }) 'never keyed'
    Invoke-Git "$($f.Repo)/machine" checkout --quiet -- . | Out-Null
}

Test-Case 'an edit or another commit in machine/ gives check and test no key, and an unchecked-out machine/ is keyed' {
    foreach ($mode in 'check', 'test') {
        Write-LfText "$($f.Repo)/machine/e.cs" "class F;`n"
        Assert-NoKey (Get-Key $f @{ Mode = $mode }) 'machine/ has local changes'
        Invoke-Git "$($f.Repo)/machine" checkout --quiet -- . | Out-Null
        Write-LfText "$($f.Repo)/machine/new.cs" "class G;`n"
        Assert-NoKey (Get-Key $f @{ Mode = $mode }) 'machine/ has local changes'
        Remove-Item "$($f.Repo)/machine/new.cs"
    }
    Invoke-Git "$($f.Repo)/machine" commit --quiet --allow-empty -m other | Out-Null
    Assert-NoKey (Get-Key $f) 'not at its pinned commit'
    Invoke-Git "$($f.Repo)/machine" reset --quiet --hard HEAD~1 | Out-Null
    $g = New-Fixture
    Invoke-Git $g.Repo submodule deinit --quiet -f machine | Out-Null
    Assert-Keyed (Get-Key $g)
    Write-LfText "$($g.Repo)/machine/stray.cs" "x`n"
    Assert-NoKey (Get-Key $g) 'not a checkout'
}

Test-Case 'an ignored edit in machine/ gives no key, build output under bin/ and obj/ is let through, and a skip-worktree bit there gives none' {
    $exclude = "$(Invoke-Git "$($f.Repo)/machine" rev-parse --path-format=absolute --git-path info/exclude)"
    $saved = if (Test-Path -LiteralPath $exclude) { [IO.File]::ReadAllText($exclude) } else { '' }
    try {
        Add-LfText $exclude "ignored.cs`nbin/`nobj/`n"
        Write-LfText "$($f.Repo)/machine/ignored.cs" "class H;`n"
        Assert-NoKey (Get-Key $f) 'machine/ has local changes: !! ignored.cs'
        Remove-Item "$($f.Repo)/machine/ignored.cs"
        New-Item -ItemType Directory -Force "$($f.Repo)/machine/bin", "$($f.Repo)/machine/src/obj/Debug" | Out-Null
        Write-LfText "$($f.Repo)/machine/bin/x.dll" 'x'
        Write-LfText "$($f.Repo)/machine/src/obj/Debug/y.dll" 'y'
        Assert-Equal $base (Get-Key $f).Key
        Invoke-Git "$($f.Repo)/machine" update-index --skip-worktree e.cs | Out-Null
        Assert-NoKey (Get-Key $f) 'assume-unchanged or skip-worktree'
        Invoke-Git "$($f.Repo)/machine" update-index --no-skip-worktree e.cs | Out-Null
    } finally {
        Remove-Item -Recurse -Force "$($f.Repo)/machine/bin", "$($f.Repo)/machine/src" -ErrorAction SilentlyContinue
        [IO.File]::WriteAllText($exclude, $saved, $script:Utf8NoBom)
    }
    Assert-Equal $base (Get-Key $f).Key
}

Test-Case 'a symbolic link in a stamped data folder, to a file or a folder, gives no key' -LinuxOnly 'makes symbolic links' {
    $corpus = "$($f.Root)/corpus"
    New-Item -ItemType Directory -Force "$corpus/sub", "$($f.Root)/outside" | Out-Null
    Write-LfText "$($f.Root)/outside/w.txt" "w`n"
    $with = @{ PANGLOSS_CORPUS_ROOT = $corpus }
    Assert-Keyed (Get-Key $f -Extra $with)
    foreach ($link in @{ Path = "$corpus/sub/w.txt"; Target = "$($f.Root)/outside/w.txt" }, @{ Path = "$corpus/dir"; Target = "$($f.Root)/outside" }) {
        New-Item -ItemType SymbolicLink -Path $link.Path -Target $link.Target | Out-Null
        Assert-NoKey (Get-Key $f -Extra $with) 'symbolic link'
        (Get-Item -LiteralPath $link.Path -Force).Delete()
    }
}

Test-Case 'a symbolic link as the stamped data folder itself gives no key, before anything is walked' -LinuxOnly 'makes symbolic links' {
    New-Item -ItemType Directory -Force "$($f.Root)/outside" | Out-Null
    Write-LfText "$($f.Root)/outside/w.txt" "w`n"
    $linked = "$($f.Root)/corpus-link"
    New-Item -ItemType SymbolicLink -Path $linked -Target "$($f.Root)/outside" | Out-Null
    Assert-NoKey (Get-Key $f -Extra @{ PANGLOSS_CORPUS_ROOT = $linked }) 'symbolic link'
    (Get-Item -LiteralPath $linked -Force).Delete()
}

Test-Case 'compiler, script and git variables change the key, and an empty refused one still refuses' {
    foreach ($name in 'LIBRARY_PATH', 'CPATH', 'C_INCLUDE_PATH', 'PKG_CONFIG_PATH', 'PYTHONPATH', 'NODE_OPTIONS', 'BASH_ENV', 'GIT_CONFIG_GLOBAL') {
        $made = (Get-Key $f -Extra @{ $name = 'z' }).Key
        Assert-True ($made -and $made -ne $base) $name
    }
    Assert-NoKey (Get-Key $f -Extra @{ UPDATE_GOLDEN = '' }) 'UPDATE_GOLDEN'
}

Test-Case 'canary 5: -Filter, RUSTFLAGS and the mode each change the key; a per-run job count does not' {
    $filtered = (Get-Key $f @{ Mode = 'test'; Filter = 'x' }).Key
    Assert-True ($filtered -and $filtered -ne $base) 'filter'
    $flags = (Get-Key $f -Extra @{ RUSTFLAGS = '-Cdebuginfo=0' }).Key
    Assert-True ($flags -and $flags -ne $base) 'RUSTFLAGS'
    Assert-True ((Get-Key $f @{ Mode = 'check' }).Key -notlike '*:test:*') 'mode'
    Assert-Equal $base (Get-Key $f -Extra @{ CARGO_BUILD_JOBS = '3'; UNRELATED = 'y' }).Key
}

Test-Case 'canary 6: variables that rewrite expectations or swap the runner, and never-keyed runs, give no key' {
    foreach ($name in 'MOTIF_CONTRACT_REGENERATE', 'UPDATE_GOLDEN', 'PANGLOSS_WRITE_SCHEMA', 'CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER',
        'PANGLOSS_EXTRA_ARGS', 'RUSTC', 'RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER', 'LD_PRELOAD', 'NEXTEST_RETRIES', 'NEXTEST_PROFILE',
        'HC_CONFORMANCE_SUITE', 'PANGLOSS_FW_PROJECTS_DIR', 'CI', 'GITHUB_ACTIONS') {
        Assert-NoKey (Get-Key $f -Extra @{ $name = '1' }) $name
    }
    Assert-NoKey (Get-Key $f -Extra @{ PANGLOSS_SKIP_ADMIT = '1' }) 'PANGLOSS_SKIP_ADMIT'
    foreach ($switch in 'NoSccache', 'HygieneBootstrap', 'CompileOnly') { Assert-NoKey (Get-Key $f @{ Mode = 'test'; $switch = [switch]$true }) $switch }
    foreach ($mode in 'build', 'release', 'corpus-test', 'run', 'gc', 'doctor', 'lock-refresh', 'doc', 'wasm-check') {
        Assert-NoKey (Get-Key $f @{ Mode = $mode }) 'never keyed'
    }
    Assert-NoKey (Get-Key $f @{ Mode = 'test'; ExtraArgs = @('--config', '/x.toml') }) 'outside the key'
}

Test-Case 'canary 7: a .cargo config above the repository changes the key; an ignored one inside gives none' {
    New-Item -ItemType Directory -Force "$($f.Root)/parent/.cargo" | Out-Null
    Write-LfText "$($f.Root)/parent/.cargo/config.toml" "[build]`n"
    $with = (Get-Key $f).Key
    Assert-True ($with -and $with -ne $base) 'ancestor config'
    Remove-Item -Recurse -Force "$($f.Root)/parent/.cargo"
    New-Item -ItemType Directory -Force "$($f.Repo)/rust/.cargo" | Out-Null
    Write-LfText "$($f.Repo)/rust/.cargo/config.toml" "[build]`n"
    Assert-NoKey (Get-Key $f) 'ignored path'
    Remove-Item -Recurse -Force "$($f.Repo)/rust/.cargo"
    Assert-Equal $base (Get-Key $f).Key
}

Test-Case 'canary 8: another rustc, or a tool gone from the probe, changes the key' {
    foreach ($change in @{ rustc = 'rustc 1.0.1' }, @{ 'tool:cc' = 'absent' }, @{ 'tool:node' = 'absent' }) {
        $tools = [ordered]@{}
        foreach ($k in $script:Tools.Keys) { $tools[$k] = $script:Tools[$k] }
        foreach ($k in $change.Keys) { $tools[$k] = $change[$k] }
        $made = (Get-Key $f -Tools $tools).Key
        Assert-True ($made -and $made -ne $base) "$($change.Keys)"
    }
}

Test-Case 'the real toolchain, system and tool facts can be read' -LinuxOnly 'reads dpkg and /proc' {
    $facts = Get-PgToolFacts -RustRoot "$PSScriptRoot\..\.."
    foreach ($name in 'rustc', 'cargo', 'clippy', 'git', 'nextest', 'sccache', 'dpkg', 'kernel', 'cpu', 'tool:cc') { Assert-True ([bool]$facts[$name]) $name }
}

Test-Case 'canary 9: a CRLF copy of an LF file, and a skip-worktree or assume-unchanged bit, give no key' {
    $lib = "$($f.Repo)/rust/crates/a/src/lib.rs"
    [IO.File]::WriteAllText($lib, "pub fn a() {}`r`n", $script:Utf8NoBom)
    Assert-NoKey (Get-Key $f) 'CRLF'
    Invoke-Git $f.Repo checkout --quiet -- rust | Out-Null
    Write-LfText $lib "pub fn a() {}`n"
    foreach ($bit in 'skip-worktree', 'assume-unchanged') {
        Invoke-Git $f.Repo update-index "--$bit" rust/crates/a/src/lib.rs | Out-Null
        Assert-NoKey (Get-Key $f) 'assume-unchanged or skip-worktree'
        Invoke-Git $f.Repo update-index "--no-$bit" rust/crates/a/src/lib.rs | Out-Null
    }
    Assert-Equal $base (Get-Key $f).Key
}

function Invoke-Void($F, [scriptblock]$During, [string[]]$Skipped = @()) {
    $made = Get-Key $F
    $times = Get-PgWriteTimes -RepoRoot $F.Repo
    & $During
    $reason = Get-PgVoidReason -Skipped $Skipped -RepoRoot $F.Repo -Environment $F.Env -State $made.State -StartTimes $times -ToolFacts $script:Tools
    $file = Join-Path $F.Root "void-$([guid]::NewGuid().ToString('N'))"
    if ($reason) { Set-PgRunVoid -Path $file }
    [PSCustomObject]@{ Reason = $reason; Voided = (Test-Path -LiteralPath $file) }
}

Test-Case 'canary 10: an untouched run is not voided' {
    $r = Invoke-Void $f { }
    Assert-False $r.Voided $r.Reason
}

Test-Case 'canary 11: a tracked file swapped for other content with an older write time still changes the key and voids a run' {
    $lib = "$($f.Repo)/rust/crates/a/src/lib.rs"
    $old = [IO.File]::GetLastWriteTimeUtc($lib)
    # Same length as the committed text, so size and every other stat field but the write time match the index entry.
    Write-LfText $lib "pub fn b() {}`n"
    [IO.File]::SetLastWriteTimeUtc($lib, $old.AddDays(-30))
    $swapped = (Get-Key $f).Key
    Assert-True ($swapped -and $swapped -ne $base) 'content swap with an older write time'
    Invoke-Git $f.Repo checkout --quiet -- rust | Out-Null
    Assert-Equal $base (Get-Key $f).Key
    $r = Invoke-Void $f {
        Write-LfText $lib "pub fn b() {}`n"
        [IO.File]::SetLastWriteTimeUtc($lib, $old.AddDays(-30))
    }
    Assert-True $r.Voided 'the older-dated swap voids a run'
    Assert-True ($r.Reason -match 'inputs changed|written during the run') $r.Reason
    Invoke-Git $f.Repo checkout --quiet -- rust | Out-Null
    Assert-Equal $base (Get-Key $f).Key
}

Test-Case 'a tree edited during the run creates the void file' {
    $r = Invoke-Void $f { Add-LfText "$($f.Repo)/rust/crates/a/src/lib.rs" "// x`n" }
    Assert-True $r.Voided
    Assert-True ($r.Reason -match 'inputs changed') $r.Reason
    Invoke-Git $f.Repo checkout --quiet -- rust | Out-Null
}

Test-Case 'a file edited and put back during the run creates the void file, in the tree or in conformance/' {
    foreach ($path in "$($f.Repo)/rust/crates/a/src/lib.rs", "$($f.Repo)/conformance/fixtures/a.yaml", "$($f.Repo)/machine/e.cs") {
        $r = Invoke-Void $f {
            $old = [IO.File]::ReadAllText($path, $script:Utf8NoBom)
            Start-Sleep -Milliseconds 20
            Write-LfText $path 'changed'
            Write-LfText $path $old
        }
        Assert-True $r.Voided $path
        Assert-True ($r.Reason -match 'written during the run') $r.Reason
    }
    Assert-Equal $base (Get-Key $f).Key
}

Test-Case 'a skipped part creates the void file, and so does a state that cannot be recomputed' {
    Assert-True (Invoke-Void $f { } -Skipped 'service-types check').Voided
    $r = Invoke-Void $f { Write-LfText "$($f.Repo)/conformance/fixtures/a.yaml" "word: z`n" }
    Assert-True ($r.Reason -match 'cannot recompute') $r.Reason
    Invoke-Git "$($f.Repo)/conformance" checkout --quiet -- . | Out-Null
}

Test-Case 'another directory with the same content has another key' {
    $copy = "$($f.Root)/parent/copy"
    Copy-Item -Recurse -Force $f.Repo $copy
    $other = Get-PgPassKey -Mode test -RepoRoot $copy -Bound @{ Mode = 'test' } -Environment $f.Env -ToolFacts $script:Tools
    Assert-True ($other.Key -and $other.Key -ne $base) $other.Reason
}

Test-Case 'the target marker: a new folder is trusted; an unmarked own one loses workspace fingerprints; another owner''s is refused' {
    $target = "$($f.Repo)/rust/target"
    $mine = "$target/debug/.fingerprint/pg-a-0123456789abcdef"
    $dep = "$target/debug/.fingerprint/serde-0123456789abcdef"
    New-Item -ItemType Directory -Force $mine, $dep | Out-Null
    Assert-True (Confirm-PgTargetTrust -TargetDir $target -RepoRoot $f.Repo -CrateNames @('pg-a'))
    Assert-False (Test-Path $mine) 'workspace fingerprint removed'
    Assert-True (Test-Path $dep) 'dependency fingerprint kept'
    New-Item -ItemType Directory -Force $mine | Out-Null
    Assert-True (Confirm-PgTargetTrust -TargetDir $target -RepoRoot $f.Repo -CrateNames @('pg-a'))
    Assert-True (Test-Path $mine) 'a marked folder is left alone'
    $shared = "$($f.Root)/shared"
    New-Item -ItemType Directory -Force "$shared/debug/.fingerprint" | Out-Null
    Write-LfText "$shared/.pg-built-here" "/elsewhere`n"
    Assert-False (Confirm-PgTargetTrust -TargetDir $shared -RepoRoot $f.Repo -CrateNames @('pg-a'))
    New-Item -ItemType Directory -Force $mine | Out-Null
    Write-LfText "$target/.pg-built-here" "/elsewhere`n"
    Assert-True (Confirm-PgTargetTrust -TargetDir $target -RepoRoot $f.Repo -CrateNames @('pg-a')) 'a copied marker resets and is replaced'
    Assert-False (Test-Path $mine)
    # The copied marker makes the relative form reset rust/target, not the current folder.
    New-Item -ItemType Directory -Force $mine | Out-Null
    Write-LfText "$target/.pg-built-here" "/elsewhere`n"
    Assert-True (Confirm-PgTargetTrust -TargetDir 'target/' -RepoRoot $f.Repo -CrateNames @('pg-a')) 'a relative folder starts in rust/'
    Assert-False (Test-Path $mine) 'the relative folder is rust/target: its copied marker reset it'
    Assert-Equal ([IO.Path]::GetFullPath($f.Repo)) "$(Get-Content -LiteralPath "$target/.pg-built-here" -TotalCount 1)"
    Remove-Item -Recurse -Force $target
}

Test-Case 'the key reaches stile with --reuse-pass, the child gets it, and a reused pass is noticed' {
    $seen = @{}
    $runner = { param($a) $seen.args = $a; $seen.key = $env:PANGLOSS_PASS_KEY; $seen.state = $env:PANGLOSS_PASS_STATE; 'stile run: reused pass key=K at=now log=x'; 0 }.GetNewClosure()
    $saved = $env:PANGLOSS_ADMITTED; $skip = $env:PANGLOSS_SKIP_ADMIT
    $env:PANGLOSS_ADMITTED = $null; $env:PANGLOSS_SKIP_ADMIT = $null
    try { $code = Invoke-PgUnderStileRun -Bound @{ Mode = 'check' } -Mode check -Key 'PanGloss:check:ab' -State 'cd' -Runner $runner 6>$null }
    finally { $env:PANGLOSS_ADMITTED = $saved; $env:PANGLOSS_SKIP_ADMIT = $skip }
    Assert-Equal 0 $code
    $line = $seen.args -join ' '
    if ($IsWindows) {
        Assert-True ($line -match '--key PanGloss:check:ab --reuse-pass 24h -- pwsh -NoProfile -File') $line
    } else {
        Assert-True ($line -match '--key PanGloss:check:ab --reuse-pass 24h -- sh .*pg-complete-run\.sh pwsh -NoProfile -File') $line
    }
    Assert-Equal 'PanGloss:check:ab' $seen.key
    Assert-Equal 'cd' $seen.state
    Assert-True $script:PgStileReused
}

Test-Case 'an older stile gets no key, and only a reusable zero exit routes a fresh run through stile' {
    Assert-True (Get-PgStileReuse -Help { '  --key KEY  --reuse-pass TTL' })
    Assert-False (Get-PgStileReuse -Help { '  --class {urgent,normal}' })
    Assert-True (Test-PgRecordedPass -Key k -Result { '{"reusable": true, "command_exit_code": 0}' })
    Assert-False (Test-PgRecordedPass -Key k -Result { '{"reusable": false, "command_exit_code": 0}' })
    Assert-False (Test-PgRecordedPass -Key k -Result { '{"ok": false, "error": {}}' })
}

Test-Case 'pg.ps1 computes the key after rustfmt, voids inside the keyed run, and every skip warning is counted' {
    $pg = Get-Content -Raw "$PSScriptRoot\..\pg.ps1"
    Assert-True ($pg.IndexOf('Invoke-RustFmt -RustRoot $rustRoot') -lt $pg.IndexOf('Get-PgPassKey -Mode')) 'after rustfmt'
    Assert-True ($pg.IndexOf('Get-PgPassKey -Mode') -lt $pg.IndexOf('$freshTree = Test-FreshBuildTree')) 'before the fresh probe'
    foreach ($skip in 'C# conformance driver check', 'service-types check of committed changes', "Add('service-types check')") { Assert-True $pg.Contains($skip) $skip }
    Assert-True ($pg -match 'Get-PgVoidReason') 'voids'
    $finallyIdx = $pg.IndexOf("`n} finally {`n")
    $finallyEnd = $pg.IndexOf("`n}`n", $finallyIdx + 1)
    $receiptIdx = $pg.LastIndexOf('Save-PgRunReceipt -ExitCode $code')
    $completeIdx = $pg.LastIndexOf('Set-PgPassComplete -Path $passCompleteFile')
    Assert-True ($finallyIdx -gt 0 -and $finallyEnd -gt $finallyIdx) 'top-level finally located'
    Assert-False ($pg.Substring($finallyIdx, $finallyEnd - $finallyIdx).Contains('Set-PgPassComplete')) 'never in finally'
    Assert-True ($receiptIdx -gt $finallyEnd -and $completeIdx -gt $receiptIdx) 'completion marker written after finally and receipt'
    Assert-True ($pg.Contains('Remove-Item Env:PANGLOSS_PASS_KEY, Env:PANGLOSS_PASS_STATE, Env:PANGLOSS_PASS_COMPLETE_FILE')) 'clears inherited marker path'
}

Test-Case 'key parts record full HEAD, tree, base, machine, conformance, path and tool values without truncation' {
    $expectedHead = "$(Invoke-Git $f.Repo rev-parse HEAD)"
    $expectedBase = "$(Invoke-Git $f.Repo merge-base origin/main HEAD)"
    $expectedMachine = "$(Invoke-Git "$($f.Repo)/machine" rev-parse HEAD)"
    $expectedCommon = "$(Invoke-Git $f.Repo rev-parse --path-format=absolute --git-common-dir)"
    $expectedPin = "$(Get-Content -LiteralPath "$($f.Repo)/conformance.commit")".Trim()
    $expectedTree = "$(Get-PgTreeHash -RepoRoot $f.Repo)"
    foreach ($sha in $expectedHead, $expectedBase, $expectedMachine, $expectedPin, $expectedTree) {
        Assert-True ($sha -cmatch '^[0-9a-f]{40}$') "expected full 40-hex git id, got [$sha]"
    }
    $parts = @(Get-PgStateParts -RepoRoot $f.Repo -Environment $f.Env -ToolFacts $script:Tools)
    Assert-Contains $parts "repo=$expectedCommon" 'full repo git-common-dir'
    Assert-Contains $parts "directory=$([IO.Path]::GetFullPath($f.Repo))" 'full repo directory'
    Assert-Contains $parts "tree=$expectedTree" 'full tree hash'
    Assert-Contains $parts "head=$expectedHead" 'full HEAD hash'
    Assert-Contains $parts "base:origin/main=$expectedBase" 'full merge-base hash'
    Assert-Contains $parts "machine=$expectedMachine" 'full machine HEAD hash'
    Assert-Contains $parts "conformance=$expectedPin" 'full conformance pin hash'
    Assert-Contains $parts "rustc=$($script:Tools.rustc)" 'full tool fact'
    $expectedState = Get-PgTextHash ($parts -join "`n")
    $made = Get-Key $f
    Assert-Equal $expectedState $made.State 'state equals hash of exact parts'
    Assert-True ($made.Key -cmatch '^PanGloss:test:[0-9a-f]{64}$') "full key format: $($made.Key)"
    Assert-Equal $base (Get-Key $f -Extra @{ PANGLOSS_PASS_COMPLETE_FILE = "$($f.Root)/other-marker" }).Key 'marker path excluded from key'
}

Test-Case 'pg-complete-run.sh requires the completion marker, preserves STILE_RUN_VOID, and fails closed on SIGINT to inner pwsh' -LinuxOnly 'uses POSIX /bin/sh wrapper and kill -INT' {
    $wrapper = Join-Path $PSScriptRoot '..\pg-complete-run.sh'
    $runWrapped = {
        param([string]$Exe, [string[]]$CmdArgs, [string]$VoidPath = '', [hashtable]$ExtraEnv = @{})
        $psi = [Diagnostics.ProcessStartInfo]::new('sh')
        $psi.ArgumentList.Add($wrapper)
        $psi.ArgumentList.Add($Exe)
        foreach ($a in $CmdArgs) { $psi.ArgumentList.Add($a) }
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.UseShellExecute = $false
        if ($VoidPath) { $psi.Environment['STILE_RUN_VOID'] = $VoidPath } else { $null = $psi.Environment.Remove('STILE_RUN_VOID') }
        foreach ($k in $ExtraEnv.Keys) { $psi.Environment[$k] = $ExtraEnv[$k] }
        $proc = [Diagnostics.Process]::Start($psi)
        $errTask = $proc.StandardError.ReadToEndAsync()
        $out = $proc.StandardOutput.ReadToEnd() + $errTask.GetAwaiter().GetResult()
        $proc.WaitForExit()
        [PSCustomObject]@{ ExitCode = $proc.ExitCode; Output = $out }
    }

    $innerVoid = Join-Path $f.Root 'void-existing'
    Write-LfText $innerVoid "inner-void`n"
    $ok = & $runWrapped 'sh' @('-c', 'printf "complete\n" > "$PANGLOSS_PASS_COMPLETE_FILE"') $innerVoid
    Assert-Equal 0 $ok.ExitCode $ok.Output
    Assert-Equal "inner-void`n" ([IO.File]::ReadAllText($innerVoid)) 'must not erase or delete an existing STILE_RUN_VOID'

    $freshVoid = Join-Path $f.Root 'void-missing-marker'
    $noMarker = & $runWrapped 'sh' @('-c', 'exit 0') $freshVoid
    Assert-Equal 130 $noMarker.ExitCode $noMarker.Output
    Assert-True (Test-Path -LiteralPath $freshVoid) 'missing marker marks STILE_RUN_VOID when set'

    $emptyMarker = & $runWrapped 'sh' @('-c', ': > "$PANGLOSS_PASS_COMPLETE_FILE"')
    Assert-Equal 130 $emptyMarker.ExitCode $emptyMarker.Output

    $staleMarker = Join-Path $f.Root 'stale-marker'
    Write-LfText $staleMarker "stale`n"
    $stale = & $runWrapped 'sh' @('-c', 'exit 0') '' @{ PANGLOSS_PASS_COMPLETE_FILE = $staleMarker }
    Assert-Equal 130 $stale.ExitCode $stale.Output
    Assert-Equal "stale`n" ([IO.File]::ReadAllText($staleMarker)) 'must ignore pre-existing env marker'

    $nonzeroVoid = Join-Path $f.Root 'void-nonzero'
    $nonzero = & $runWrapped 'sh' @('-c', 'exit 7') $nonzeroVoid
    Assert-Equal 7 $nonzero.ExitCode $nonzero.Output
    Assert-True (Test-Path -LiteralPath $nonzeroVoid) 'nonzero without marker marks STILE_RUN_VOID'

    $pwshExe = (Get-Process -Id $PID).Path
    # Child writes $PPID before exec sleep 2 so pwsh is already waiting on it when SIGINT arrives, and finishes in 2s.
    $sigCmd = '& /bin/sh -c ''printf "%s" "$PPID" > "$PG_TEST_PID_FILE"; exec /bin/sleep 2''; if ($env:PANGLOSS_PASS_COMPLETE_FILE) { [IO.File]::WriteAllText($env:PANGLOSS_PASS_COMPLETE_FILE, "complete`n") }'
    $sendSigintAndWait = {
        param([string]$Exe, [string[]]$ProcArgs, [string]$PidFile)
        if (Test-Path -LiteralPath $PidFile) { Remove-Item -LiteralPath $PidFile -Force }
        $psi = [Diagnostics.ProcessStartInfo]::new($Exe)
        foreach ($a in $ProcArgs) { $psi.ArgumentList.Add($a) }
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.UseShellExecute = $false
        $psi.Environment['PG_TEST_PID_FILE'] = $PidFile
        $proc = [Diagnostics.Process]::Start($psi)
        $outTask = $proc.StandardOutput.ReadToEndAsync()
        $errTask = $proc.StandardError.ReadToEndAsync()
        $deadline = [DateTime]::UtcNow.AddSeconds(45)
        while (-not (Test-Path -LiteralPath $PidFile) -and -not $proc.HasExited -and [DateTime]::UtcNow -lt $deadline) {
            Start-Sleep -Milliseconds 50
        }
        $innerPid = if (Test-Path -LiteralPath $PidFile) { (Get-Content -Raw -LiteralPath $PidFile).Trim() } else { '' }
        if (-not $innerPid) {
            if (-not $proc.HasExited) { $proc.Kill($true) }
            $proc.WaitForExit()
            $out = if ($outTask.Wait(2000)) { $outTask.Result } else { '' }
            $err = if ($errTask.Wait(2000)) { $errTask.Result } else { '' }
            throw "inner pwsh did not write pidfile (exit $($proc.ExitCode)): $out$err"
        }
        & kill -INT $innerPid
        if (-not $proc.WaitForExit(15000)) {
            $proc.Kill($true)
            $proc.WaitForExit()
            throw "wrapped process did not exit after SIGINT to pwsh pid $innerPid"
        }
        $out = if ($outTask.Wait(2000)) { $outTask.Result } else { '' }
        $err = if ($errTask.Wait(2000)) { $errTask.Result } else { '' }
        [PSCustomObject]@{ ExitCode = $proc.ExitCode; Output = $out + $err }
    }

    $sigintRes = & $sendSigintAndWait 'sh' @($wrapper, $pwshExe, '-NoProfile', '-Command', $sigCmd) (Join-Path $f.Root 'sigint-inner.pid')
    Assert-True ($sigintRes.ExitCode -ne 0) "SIGINT to inner pwsh must not exit 0 (got $($sigintRes.ExitCode)): $($sigintRes.Output)"

    if (Get-PgStileReuse) {
        $sigKey = "PanGloss:test:sigint-$([guid]::NewGuid().ToString('N'))"
        $stileRes = & $sendSigintAndWait 'stile' @('run', '--class', 'urgent', '--name', 'pg-pass-key-sigint-test', '--key', $sigKey, '--reuse-pass', '24h', '--', 'sh', $wrapper, $pwshExe, '-NoProfile', '-Command', $sigCmd) (Join-Path $f.Root 'sigint-stile.pid')
        Assert-True ($stileRes.ExitCode -ne 0) "stile run must not exit 0 after SIGINT to inner pwsh (got $($stileRes.ExitCode)): $($stileRes.Output)"
        $json = (& stile result $sigKey --json 2>$null | Out-String)
        Assert-False (Test-PgRecordedPass -Key $sigKey -Result { $json }) "interrupted run must not be reusable: $json"
        if ($json.Trim()) {
            $record = $json | ConvertFrom-Json
            Assert-True ($record.command_exit_code -ne 0) "stile result command_exit_code must be non-zero: $json"
            Assert-False ([bool]$record.reusable) "stile result reported reusable=true: $json"
        }
    }
}

Test-Case 'a timing record carries tree, compiled, filter, key and void' {
    $r = New-PgTimingRecord -Mode test -RepoRoot $f.Repo -ExitCode 0 -SlotSeconds 0 -BuildSeconds 1 -TestSeconds 1 -TotalSeconds 2 -Filter 'x' -Key 'k' -Void 'v' -Output ([PSCustomObject]@{ units = 3; programs = 1; new_mb = 1 })
    Assert-True ($r.tree -match '^[0-9a-f]{40}$') 'tree'
    Assert-Equal 3 $r.compiled
    Assert-Equal 'x,k,v' "$($r.filter),$($r.key),$($r.void)"
}

# A new worktree has no target/ of its own; what makes its first build cheap is that compiler paths do not name the worktree.
Test-Case 'two worktrees build under one stable path, so the shared compiler cache serves both' -LinuxOnly 'bwrap stable path' {
    $inner = foreach ($wt in '/w/one', '/w/two') {
        $ns = New-StableNamespaceCommand -Exe cargo -CmdArgs @('build') -WorkingDirectory "$wt/rust" -RepoRoot $wt -StableRoot '/stable' -CargoTargetDir "$wt/rust/target"
        ($ns.CmdArgs -join ' ').Replace($wt, '<worktree>')
    }
    Assert-Equal $inner[0] $inner[1]
    Assert-True ($inner[0] -match 'CARGO_TARGET_DIR /stable/rust/target|/stable/rust') $inner[0]
}

Write-TestSummary
