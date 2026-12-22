<#
.DESCRIPTION
Checks content-based freshness of the native hygiene tool cache.
#>
. "$PSScriptRoot/_test-harness.ps1"
$helper = Join-Path $PSScriptRoot '../_comment-hygiene-tool.ps1'
if (Test-Path $helper) { . $helper }

function Use-TempStore {
    param([scriptblock]$Body)
    $old = $env:PANGLOSS_HYGIENE_STORE
    $store = New-TestTempDir -Prefix 'pg-hygiene-store'
    $env:PANGLOSS_HYGIENE_STORE = $store
    try { & $Body $store } finally { $env:PANGLOSS_HYGIENE_STORE = $old; Remove-Item -LiteralPath $store -Recurse -Force -ErrorAction SilentlyContinue }
}

function Test-CaseIsolated {
    param([string]$Name, [scriptblock]$Body)
    $inner = $Body
    Test-Case $Name { Use-TempStore $inner }.GetNewClosure()
}

Test-Case 'source content, not timestamps, determines the tool cache key' {
    $root = New-TestTempDir -Prefix 'pg-hygiene-cache'
    try {
        $src = Join-Path $root 'rust/crates/pg-comment-hygiene/src'
        New-Item -ItemType Directory -Force $src | Out-Null
        Set-Content (Join-Path $root 'rust/Cargo.toml') '[workspace]'
        Set-Content (Join-Path $root 'rust/Cargo.lock') 'version = 4'
        $file = Join-Path $src 'lib.rs'
        Set-Content $file 'pub fn first() {}'
        $before = Get-HygieneInputFingerprint -RepoRoot $root
        $stamp = (Get-Item $file).LastWriteTimeUtc
        Set-Content $file 'pub fn other() {}'
        (Get-Item $file).LastWriteTimeUtc = $stamp
        $after = Get-HygieneInputFingerprint -RepoRoot $root
        Assert-True ($before -ne $after) 'same-size edit with restored timestamp must invalidate the cache'
        Set-Content (Join-Path $src 'extra.rs') 'pub fn extra() {}'
        Assert-True ($after -ne (Get-HygieneInputFingerprint -RepoRoot $root)) 'new inputs must invalidate cache'
    } finally {
        Remove-Item -LiteralPath $root -Recurse -Force
    }
}

Test-Case 'unchanged inputs use the same cache key' {
    $repo = (Resolve-Path "$PSScriptRoot/../../..").Path
    Assert-Equal (Get-HygieneInputFingerprint -RepoRoot $repo) (Get-HygieneInputFingerprint -RepoRoot $repo)
}

Test-Case 'artifact discovery honors Cargo executable paths, including configured target triples' {
    $lines = @('managed launcher banner', '{"reason":"compiler-artifact","target":{"name":"pg-comment-hygiene","kind":["lib"]},"executable":null}', '{"reason":"compiler-artifact","target":{"name":"pg-comment-hygiene","kind":["bin"]},"executable":"D:/configured/triple/debug/pg-comment-hygiene.exe"}')
    Assert-Equal 'D:/configured/triple/debug/pg-comment-hygiene.exe' (Get-HygieneArtifactPath -Lines $lines)
}

Test-CaseIsolated 'successful Cargo without a checker executable cannot publish a tool' {
    $refused = $false
    try { Get-HygieneArtifactPath -Lines @('{"reason":"build-finished","success":true}') } catch { $refused = $true }
    Assert-True $refused
}

Test-CaseIsolated 'bootstrap refuses test selectors before compiling' {
    $pg = Join-Path $PSScriptRoot '../pg.ps1'
    foreach ($selector in @('-TestTarget', '-Filter')) {
        $out = & pwsh -NoProfile -File $pg -Mode build -Package pg-comment-hygiene -DebugProfile -HygieneBootstrap $selector unwanted 2>&1 | Out-String
        Assert-Equal 2 $LASTEXITCODE "bootstrap must refuse $selector before Cargo: $out"
    }
}

# Resolved in the real store first, so the isolated case does not bootstrap a build into its temp store.
$script:RealChecker = Resolve-HygieneTool
$script:RepoKey = Get-HygieneInputFingerprint -RepoRoot (Resolve-Path "$PSScriptRoot/../../..").Path
Test-Case 'the built checker answers with the stamp of the sources it was built from' {
    Assert-True (Test-HygieneCurrent -Path $script:RealChecker -Fingerprint $script:RepoKey) $script:RealChecker
}
# Publishing only copies the file and asks it for its stamp, so on Linux a script stands in for the 14 MB program.
$script:StampTestBinary = $script:RealChecker
if ($IsLinux) {
    $script:StampTestBinary = Join-Path (New-TestTempDir) 'pg-comment-hygiene'
    [IO.File]::WriteAllText($script:StampTestBinary, "#!/bin/sh`necho $script:RepoKey`n")
    & chmod +x $script:StampTestBinary
}
Test-CaseIsolated 'an executable with another source stamp is never published' {
    $binary = $script:StampTestBinary
    $root = New-TestTempDir -Prefix 'pg-hygiene-wrong-stamp'
    try {
        $src = Join-Path $root 'rust/crates/pg-comment-hygiene/src'
        New-Item -ItemType Directory -Force $src | Out-Null
        Set-Content (Join-Path $src 'lib.rs') 'fixture source distinct from the real checker'
        $key = Get-HygieneInputFingerprint -RepoRoot $root
        $refused = $false
        try { Publish-HygieneTool -RepoRoot $root -SourcePath $binary -Fingerprint $key } catch {
            $refused = $_ -match 'does not match the requested source fingerprint'
        }
        Assert-True $refused 'wrong executable stamp must refuse publication explicitly'
        Assert-False (Test-Path (Get-HygieneCachedPath -Fingerprint $key))
        Assert-Equal 0 @(Get-ChildItem $root -Recurse -File | Where-Object Name -Like '*pg-comment-hygiene*').Count
    } finally {
        Remove-Item -LiteralPath $root -Recurse -Force
    }
}

Test-CaseIsolated 'publishing over an already current checker attempts no move' {
    $repo = (Resolve-Path "$PSScriptRoot/../../..").Path
    $key = Get-HygieneInputFingerprint -RepoRoot $repo
    Publish-HygieneTool -RepoRoot $repo -SourcePath $script:StampTestBinary -Fingerprint $key
    $script:moves = 0
    function Move-HygieneFile { param($From, $To) $script:moves++ }
    Publish-HygieneTool -RepoRoot $repo -SourcePath $script:StampTestBinary -Fingerprint $key
    Assert-Equal 0 $script:moves 'a current published checker must not be overwritten'
    Assert-Equal 1 @(Get-ChildItem -LiteralPath (Split-Path (Get-HygieneCachedPath -Fingerprint $key)) -File).Count
}

Test-CaseIsolated 'a failed move is tolerated when a concurrent publish made the destination current' {
    $repo = (Resolve-Path "$PSScriptRoot/../../..").Path
    $key = Get-HygieneInputFingerprint -RepoRoot $repo
    $destination = Get-HygieneCachedPath -Fingerprint $key
    $script:racedBinary = $script:StampTestBinary
    function Move-HygieneFile {
        param($From, $To)
        New-Item -ItemType Directory -Force (Split-Path $To) | Out-Null
        Copy-Item -LiteralPath $script:racedBinary -Destination $To
        throw 'Access to the path is denied.'
    }
    Publish-HygieneTool -RepoRoot $repo -SourcePath $script:StampTestBinary -Fingerprint $key 2>$null
    Assert-True (Test-Path -LiteralPath $destination -PathType Leaf)
}

Test-CaseIsolated 'a failed move with no current destination still fails' {
    $repo = (Resolve-Path "$PSScriptRoot/../../..").Path
    $key = Get-HygieneInputFingerprint -RepoRoot $repo
    function Move-HygieneFile { param($From, $To) throw 'Access to the path is denied.' }
    $failed = $false
    try { Publish-HygieneTool -RepoRoot $repo -SourcePath $script:StampTestBinary -Fingerprint $key } catch { $failed = $true }
    Assert-True $failed
}

Test-Case 'a locked bootstrap capture cannot overturn a successful build' {
    $pgText = Get-Content -Raw (Join-Path $PSScriptRoot '../pg.ps1')
    Assert-True ($pgText -match 'Remove-Item -LiteralPath \$capturePath -Force -ErrorAction SilentlyContinue') `
        'temporary capture cleanup must tolerate the Start-Process redirect-handle race'
}

Test-CaseIsolated 'native bootstrap isolates outer Cargo arguments and restores caller state' {
    $fixture = New-TestTempDir -Prefix 'pg-hygiene-env'
    $fixtureBinary = Join-Path $fixture 'isolated-checker.exe'
    $observations = [Collections.Generic.List[object]]::new()
    $hadPrevious = Test-Path Env:PANGLOSS_EXTRA_ARGS
    $previous = $env:PANGLOSS_EXTRA_ARGS
    $callerLocation = (Get-Location).Path
    function Get-HygieneInputFingerprint { param($RepoRoot) return 'isolated-fixture' }
    function Get-HygieneCachedPath { param($RepoRoot, $Fingerprint) return $fixtureBinary }
    function pwsh {
        $observations.Add([pscustomobject]@{ Present = (Test-Path Env:PANGLOSS_EXTRA_ARGS); Value = $env:PANGLOSS_EXTRA_ARGS })
        if ($childBehavior -eq 'throw') { throw 'fixture child threw' }
        if ($childBehavior -eq 'success') {
            New-Item -ItemType File -Path $fixtureBinary -Force | Out-Null
            $global:LASTEXITCODE = 0
        } else { $global:LASTEXITCODE = 37 }
    }
    try {
        foreach ($childBehavior in @('success', 'nonzero', 'throw')) {
            if (Test-Path -LiteralPath $fixtureBinary) { Remove-Item -LiteralPath $fixtureBinary -Force }
            $env:PANGLOSS_EXTRA_ARGS = '--target wasm32-unknown-unknown'
            $before = $observations.Count
            $errorText = ''
            try { $resolved = Resolve-HygieneTool } catch { $errorText = "$_" }
            Assert-Equal ($before + 1) $observations.Count 'a cold cache must invoke the child'
            Assert-False $observations[$before].Present 'native bootstrap must not inherit outer Cargo arguments'
            Assert-Equal '--target wasm32-unknown-unknown' $env:PANGLOSS_EXTRA_ARGS 'caller arguments must be restored'
            Assert-Equal $callerLocation (Get-Location).Path 'caller directory must be restored'
            if ($childBehavior -eq 'success') {
                Assert-Equal '' $errorText
                Assert-Equal $fixtureBinary $resolved
            } elseif ($childBehavior -eq 'nonzero') {
                Assert-True ($errorText -match 'bootstrap failed \(exit 37\)') 'nonzero child failure must propagate'
            } else {
                Assert-True ($errorText -match 'fixture child threw') 'thrown child failure must propagate'
            }
        }
        New-Item -ItemType File -Path $fixtureBinary -Force | Out-Null
        $before = $observations.Count
        Assert-Equal $fixtureBinary (Resolve-HygieneTool)
        Assert-Equal $before $observations.Count 'cache hit must not invoke a child'
        Assert-Equal '--target wasm32-unknown-unknown' $env:PANGLOSS_EXTRA_ARGS 'cache hit must preserve caller arguments'
        Remove-Item -LiteralPath $fixtureBinary -Force
        Remove-Item Env:PANGLOSS_EXTRA_ARGS -ErrorAction SilentlyContinue
        $childBehavior = 'success'
        Assert-Equal $fixtureBinary (Resolve-HygieneTool)
        Assert-False (Test-Path Env:PANGLOSS_EXTRA_ARGS) 'an absent caller variable must stay absent'
    } finally {
        if ($hadPrevious) { [Environment]::SetEnvironmentVariable('PANGLOSS_EXTRA_ARGS', $previous, 'Process') }
        else { Remove-Item Env:PANGLOSS_EXTRA_ARGS -ErrorAction SilentlyContinue }
        if (Test-Path -LiteralPath $fixtureBinary) { Remove-Item -LiteralPath $fixtureBinary -Force }
        Remove-Item -LiteralPath $fixture -Force
    }
}

Test-Case 'the tool store is per-user, not per-worktree' {
    Use-TempStore { param($store)
        $name = if ($IsWindows) { 'pg-comment-hygiene.exe' } else { 'pg-comment-hygiene' }
        $os = if ($IsWindows) { 'windows' } elseif ($IsMacOS) { 'macos' } else { 'linux' }
        $arch = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
        Assert-Equal (Join-Path $store "$os-$arch/abc/$name") (Get-HygieneCachedPath -Fingerprint 'abc')
    }
}

Test-Case 'eviction keeps the 8 most recently used fingerprints and never the protected one' {
    Use-TempStore { param($store)
        $root = Get-HygieneStoreRoot
        foreach ($i in 1..12) {
            $d = Join-Path $root "fp$i"
            New-Item -ItemType Directory -Force $d | Out-Null
            (Get-Item $d).LastWriteTimeUtc = [DateTime]::UtcNow.AddMinutes(-100 + $i)
        }
        # fp1 is the oldest but protected (just published).
        Invoke-HygieneStoreEviction -Protect 'fp1'
        $left = @(Get-ChildItem $root -Directory | ForEach-Object Name | Sort-Object)
        Assert-True ($left -contains 'fp1') 'protected dir survives'
        foreach ($n in 5..12) { Assert-True ($left -contains "fp$n") "fp$n is among the newest 8" }
        foreach ($n in 2..4) { Assert-False ($left -contains "fp$n") "fp$n is evicted" }
        Assert-Equal 9 $left.Count
    }
}

Test-Case 'a cache hit refreshes the directory mtime' {
    Use-TempStore { param($store)
        $repo = (Resolve-Path "$PSScriptRoot/../../..").Path
        $fp = Get-HygieneInputFingerprint -RepoRoot $repo
        $bin = Get-HygieneCachedPath -Fingerprint $fp
        New-Item -ItemType File -Force $bin | Out-Null
        $dir = Split-Path $bin
        (Get-Item $dir).LastWriteTimeUtc = [DateTime]::UtcNow.AddDays(-3)
        Assert-Equal $bin (Resolve-HygieneTool)
        Assert-True (((Get-Item $dir).LastWriteTimeUtc) -gt [DateTime]::UtcNow.AddMinutes(-5)) 'mtime touched'
    }
}


Test-CaseIsolated 'bootstrap target dir is outside the worktree and outside the store fingerprints' {
    $store = Join-Path ([IO.Path]::GetTempPath()) "pg-hyg-boot-$PID"
    $env:PANGLOSS_HYGIENE_STORE = $store
    try {
        $target = Get-HygieneBootstrapTargetDir
        $repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
        Assert-False ($target.StartsWith($repoRoot)) "bootstrap target $target must not be inside the worktree (so not under rust/target)"
        Assert-False ($target.StartsWith("$(Get-HygieneStoreRoot)/")) 'eviction would treat a store child as a fingerprint dir'
    } finally { Remove-Item Env:PANGLOSS_HYGIENE_STORE -ErrorAction SilentlyContinue }
}

Test-CaseIsolated 'pg.ps1 gives the -HygieneBootstrap build the bootstrap target dir instead of the default' {
    $text = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../pg.ps1')
    Assert-True ($text -match '(?s)if \(\$HygieneBootstrap\) \{[^}]*\$targetDir = Get-HygieneBootstrapTargetDir')
}
Write-TestSummary
