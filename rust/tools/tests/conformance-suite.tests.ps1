<#
  .DESCRIPTION
  Covers: Get-ConformancePin / Get-ConformanceSuiteDir / Sync-ConformanceSuite (rust/tools/_common.ps1)
  -- the fetch that replaces "someone clones the suite by hand in every fresh worktree". `conformance/` is
  a filtered clone of sillsdev/fieldworks-parser-conformance at the commit `conformance.commit` names.

  Why this file exists: a fresh worktree has no `conformance/`, and the fixture gates fail minutes into a
  build with a confusing panic. The function must also move a stale suite to a changed pin, refuse to
  overwrite local edits, and touch neither the network nor git when already at the pin.

  NEVER touches the network. The "remote" is a LOCAL source repository reached by overriding
  $script:ConformanceSuiteUrl; the failure shape points it at a nonexistent local path, so git fails
  immediately and deterministically whether or not this machine has internet access. The real
  github.com clone is exercised by a throwaway `pg.ps1 -Mode new-worktree`, not here.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$script:Git = @('-c', 'user.email=test@example.com', '-c', 'user.name=test')
$script:SavedOverride = $env:HC_CONFORMANCE_SUITE
$env:HC_CONFORMANCE_SUITE = $null
$script:RealUrl = $script:ConformanceSuiteUrl
# The per-user mirror lives under the cache home: keep every test's mirror out of the real one.
$script:SavedCacheHome = $env:XDG_CACHE_HOME
$script:SavedMirrorSwitch = $env:PANGLOSS_CONFORMANCE_MIRROR
$env:XDG_CACHE_HOME = New-TestTempDir -Prefix 'pg-suite-cache'
$env:PANGLOSS_CONFORMANCE_MIRROR = $null

function New-SuiteSourceRepo {
    # A stand-in for the suite: one commit holding constructs.txt; returns the repo and its first commit.
    $source = New-TestTempDir -Prefix 'pg-suite-src'
    git -C $source init -q -b main | Out-Null
    Set-Content -Path (Join-Path $source 'constructs.txt') -Value 'one'
    git -C $source add -A | Out-Null
    git -C $source @script:Git commit -q -m one | Out-Null
    return $source
}

function Add-SourceCommit {
    param([string]$Source, [string]$Text)
    Set-Content -Path (Join-Path $Source 'constructs.txt') -Value $Text
    git -C $Source add -A | Out-Null
    git -C $Source @script:Git commit -q -m $Text | Out-Null
    return (git -C $Source rev-parse HEAD).Trim()
}

function New-PinnedRepoRoot {
    param([Parameter(Mandatory)][string]$Pin)
    $root = New-TestTempDir -Prefix 'pg-suite-root'
    Set-Content -Path (Join-Path $root 'conformance.commit') -Value $Pin
    return $root
}

function Get-TreeStamp {
    # Every path under a directory with its write time and size: any git write (fetch, checkout, gc, index refresh) changes it.
    param([string]$Path)
    return @(Get-ChildItem -LiteralPath $Path -Recurse -Force | Sort-Object FullName |
        ForEach-Object { "$($_.FullName)|$($_.LastWriteTimeUtc.Ticks)|$(if ($_.PSIsContainer) { 'dir' } else { $_.Length })" })
}

function Wait-TreeQuiet {
    # The "before" stamp counts only once two stamps a second apart agree: a fresh clone can still be touched just after it returns.
    param([string]$Path)
    $previous = Get-TreeStamp -Path $Path
    for ($i = 0; $i -lt 30; $i++) {
        Start-Sleep -Milliseconds 1100
        $current = Get-TreeStamp -Path $Path
        if (-not (Compare-Object $previous $current)) { return $current }
        $previous = $current
    }
    return $previous
}

# --- The pin file ---

Test-Case 'Get-ConformancePin reads one full SHA and trims it' {
    $root = New-TestTempDir -Prefix 'pg-suite-pin'
    Set-Content -Path (Join-Path $root 'conformance.commit') -Value "  7a0f7419fc706425171080ddbe3db263197b2d0d  "
    Assert-Equal '7a0f7419fc706425171080ddbe3db263197b2d0d' (Get-ConformancePin -RepoRoot $root)
}

Test-Case 'Get-ConformancePin refuses a missing file, a short SHA, two lines and a branch name' {
    $root = New-TestTempDir -Prefix 'pg-suite-pin-bad'
    Assert-True ($null -eq (Get-ConformancePin -RepoRoot $root)) 'no file'
    foreach ($bad in @('7a0f7419fc', "7a0f7419fc706425171080ddbe3db263197b2d0d`n7a0f7419fc706425171080ddbe3db263197b2d0d", 'main', '')) {
        Set-Content -Path (Join-Path $root 'conformance.commit') -Value $bad
        Assert-True ($null -eq (Get-ConformancePin -RepoRoot $root)) "[$bad] must not read as a pin"
    }
}

Test-Case 'the repository root holds a valid conformance.commit and ignores conformance/' {
    $root = Get-RepoRoot
    Assert-True ($null -ne (Get-ConformancePin -RepoRoot $root)) 'conformance.commit must hold one full SHA'
    $ignored = & git -C $root check-ignore conformance/ 2>$null
    Assert-True ($ignored -match 'conformance') '/conformance/ must be gitignored'
    Assert-Equal 18 $script:ExitCodeConformanceSuiteMissing 'the preflight exit code'
}

# --- Fetch, exact commit ---

Test-Case 'an absent suite is cloned at exactly the pinned commit, not at the remote head' {
    $source = New-SuiteSourceRepo
    $first = (git -C $source rev-parse HEAD).Trim()
    Add-SourceCommit -Source $source -Text two | Out-Null
    $root = New-PinnedRepoRoot -Pin $first
    $script:ConformanceSuiteUrl = $source
    $r = Sync-ConformanceSuite -RepoRoot $root
    Assert-True $r.Ok "clone failed: $($r.Detail)"
    Assert-Equal 'cloned' $r.Mode
    Assert-Equal $first ((git -C (Join-Path $root 'conformance') rev-parse HEAD).Trim()) 'HEAD must be the pin, though the remote main moved on'
    Assert-Equal 'one' ((Get-Content (Join-Path $root 'conformance/constructs.txt')).Trim()) 'the pinned tree is checked out'
    Assert-Equal 0 @(Get-ChildItem -Path $root -Filter '.conformance-clone-*' -Force).Count 'no temp clone left behind'
}

Test-Case 'already at the pin needs no network and writes nothing' {
    $source = New-SuiteSourceRepo
    $pin = (git -C $source rev-parse HEAD).Trim()
    $root = New-PinnedRepoRoot -Pin $pin
    $script:ConformanceSuiteUrl = $source
    Assert-True (Sync-ConformanceSuite -RepoRoot $root).Ok
    $suite = Join-Path $root 'conformance'
    $before = Wait-TreeQuiet -Path $suite
    $script:ConformanceSuiteUrl = Join-Path $source 'does-not-exist'
    Start-Sleep -Milliseconds 1100
    $r = Sync-ConformanceSuite -RepoRoot $root
    Assert-True $r.Ok $r.Detail
    Assert-Equal 'already-present' $r.Mode
    $changed = @(Compare-Object $before (Get-TreeStamp -Path $suite) | ForEach-Object { $_.InputObject })
    Assert-Equal 0 $changed.Count "no file under conformance/ was written; changed: $($changed -join '; ')"
}

Test-Case 'a pin change moves the suite, fetching the commit when it is not local' {
    $source = New-SuiteSourceRepo
    $pin1 = (git -C $source rev-parse HEAD).Trim()
    $root = New-PinnedRepoRoot -Pin $pin1
    $script:ConformanceSuiteUrl = $source
    Assert-True (Sync-ConformanceSuite -RepoRoot $root).Ok
    $pin2 = Add-SourceCommit -Source $source -Text two
    Set-Content -Path (Join-Path $root 'conformance.commit') -Value $pin2
    $r = Sync-ConformanceSuite -RepoRoot $root
    Assert-True $r.Ok $r.Detail
    Assert-Equal 'moved' $r.Mode
    $suite = Join-Path $root 'conformance'
    Assert-Equal $pin2 ((git -C $suite rev-parse HEAD).Trim())
    Assert-Equal 'two' ((Get-Content (Join-Path $suite 'constructs.txt')).Trim())
    Set-Content -Path (Join-Path $root 'conformance.commit') -Value $pin1
    Assert-Equal 'moved' (Sync-ConformanceSuite -RepoRoot $root).Mode 'moving back to a local commit also works'
    Assert-Equal $pin1 ((git -C $suite rev-parse HEAD).Trim())
}

Test-Case 'a suite with uncommitted changes is left alone when the pin moved' {
    $source = New-SuiteSourceRepo
    $pin1 = (git -C $source rev-parse HEAD).Trim()
    $pin2 = Add-SourceCommit -Source $source -Text two
    $root = New-PinnedRepoRoot -Pin $pin1
    $script:ConformanceSuiteUrl = $source
    Assert-True (Sync-ConformanceSuite -RepoRoot $root).Ok
    $suite = Join-Path $root 'conformance'
    Set-Content -Path (Join-Path $suite 'constructs.txt') -Value 'my local edit'
    Set-Content -Path (Join-Path $root 'conformance.commit') -Value $pin2
    $r = Sync-ConformanceSuite -RepoRoot $root
    Assert-False $r.Ok 'a dirty suite at the wrong commit must stop the run'
    Assert-Equal 'dirty' $r.Mode
    Assert-True ($r.Detail -match 'uncommitted') $r.Detail
    Assert-True ($r.RecoveryCommand -match 'conformance.ps1') 'names what to run'
    Assert-Equal $pin1 ((git -C $suite rev-parse HEAD).Trim()) 'HEAD did not move'
    Assert-Equal 'my local edit' ((Get-Content (Join-Path $suite 'constructs.txt')).Trim()) 'the edit survived'
}

Test-Case 'a dirty suite already at the pin is not a problem' {
    $source = New-SuiteSourceRepo
    $pin = (git -C $source rev-parse HEAD).Trim()
    $root = New-PinnedRepoRoot -Pin $pin
    $script:ConformanceSuiteUrl = $source
    Assert-True (Sync-ConformanceSuite -RepoRoot $root).Ok
    Set-Content -Path (Join-Path $root 'conformance/constructs.txt') -Value 'edit'
    $r = Sync-ConformanceSuite -RepoRoot $root
    Assert-True $r.Ok
    Assert-Equal 'already-present' $r.Mode
}

# --- Failure shapes ---

Test-Case 'an unreachable remote fails with the command to run and leaves no half clone' {
    $source = New-SuiteSourceRepo
    $pin = (git -C $source rev-parse HEAD).Trim()
    $root = New-PinnedRepoRoot -Pin $pin
    $script:ConformanceSuiteUrl = Join-Path $source 'does-not-exist'
    $r = Sync-ConformanceSuite -RepoRoot $root
    Assert-False $r.Ok
    Assert-Equal 'failed' $r.Mode
    # Join-Path yields backslashes on Windows, so accept either separator.
    Assert-True ($r.RecoveryCommand -match 'rust[\\/]tools[\\/]conformance\.ps1') "recovery command does not name rust/tools/conformance.ps1: $($r.RecoveryCommand)"
    Assert-False (Test-Path (Join-Path $root 'conformance')) 'nothing at conformance/'
    Assert-Equal 0 @(Get-ChildItem -Path $root -Filter '.conformance-clone-*' -Force).Count 'no temp clone left behind'
}

Test-Case 'a pin the remote does not have fails and leaves nothing' {
    $source = New-SuiteSourceRepo
    $root = New-PinnedRepoRoot -Pin ('0' * 40)
    $script:ConformanceSuiteUrl = $source
    $r = Sync-ConformanceSuite -RepoRoot $root
    Assert-False $r.Ok
    Assert-False (Test-Path (Join-Path $root 'conformance')) 'nothing at conformance/'
}

Test-Case 'a missing pin file and a conformance/ that is not a clone both fail with a reason' {
    $root = New-TestTempDir -Prefix 'pg-suite-nopin'
    $r = Sync-ConformanceSuite -RepoRoot $root
    Assert-False $r.Ok
    Assert-True ($r.Detail -match 'conformance.commit') $r.Detail
    $root2 = New-PinnedRepoRoot -Pin ('1' * 40)
    New-Item -ItemType Directory -Path (Join-Path $root2 'conformance') | Out-Null
    $r2 = Sync-ConformanceSuite -RepoRoot $root2
    Assert-False $r2.Ok
    Assert-True ($r2.Detail -match 'not a git clone') $r2.Detail
}

# --- The per-user mirror ---

Test-Case 'a second worktree is cloned from the mirror without touching the remote, at exactly the pin' -LinuxOnly 'the mirror is off on Windows' {
    $source = New-SuiteSourceRepo
    $pin = (git -C $source rev-parse HEAD).Trim()
    $script:ConformanceSuiteUrl = $source
    $first = New-PinnedRepoRoot -Pin $pin
    Assert-True (Sync-ConformanceSuite -RepoRoot $first).Ok
    Assert-True (Test-Path -LiteralPath (Get-ConformanceMirrorPath)) 'the first clone creates the mirror'
    Remove-Item -LiteralPath $source -Recurse -Force
    $second = New-PinnedRepoRoot -Pin $pin
    $r = Sync-ConformanceSuite -RepoRoot $second
    Assert-True $r.Ok "mirror clone failed: $($r.Detail)"
    Assert-True ($r.Detail -match 'mirror') $r.Detail
    Assert-Equal $pin ((git -C (Join-Path $second 'conformance') rev-parse HEAD).Trim())
    Assert-Equal $source ((git -C (Join-Path $second 'conformance') remote get-url origin).Trim()) 'origin points at the real remote, not the mirror'
    Assert-Equal 0 @(Get-ChildItem -Path $second -Filter '.conformance-clone-*' -Force).Count
}

Test-Case 'a deleted mirror falls back to a plain clone and is rebuilt' -LinuxOnly 'the mirror is off on Windows' {
    $source = New-SuiteSourceRepo
    $pin = (git -C $source rev-parse HEAD).Trim()
    $script:ConformanceSuiteUrl = $source
    Assert-True (Sync-ConformanceSuite -RepoRoot (New-PinnedRepoRoot -Pin $pin)).Ok
    Remove-Item -LiteralPath (Get-ConformanceMirrorPath) -Recurse -Force
    $root = New-PinnedRepoRoot -Pin $pin
    $r = Sync-ConformanceSuite -RepoRoot $root
    Assert-True $r.Ok $r.Detail
    Assert-Equal $pin ((git -C (Join-Path $root 'conformance') rev-parse HEAD).Trim())
    Assert-True (Test-Path -LiteralPath (Get-ConformanceMirrorPath)) 'the mirror is recreated'
}

Test-Case 'a corrupt mirror is replaced, and the remote being gone as well still fails closed' -LinuxOnly 'the mirror is off on Windows' {
    $source = New-SuiteSourceRepo
    $pin = (git -C $source rev-parse HEAD).Trim()
    $script:ConformanceSuiteUrl = $source
    $mirror = Get-ConformanceMirrorPath
    New-Item -ItemType Directory -Force -Path $mirror | Out-Null
    Set-Content -Path (Join-Path $mirror 'HEAD') -Value 'garbage'
    $root = New-PinnedRepoRoot -Pin $pin
    $r = Sync-ConformanceSuite -RepoRoot $root
    Assert-True $r.Ok $r.Detail
    Assert-Equal $pin ((git -C (Join-Path $root 'conformance') rev-parse HEAD).Trim())
    Remove-Item -LiteralPath $mirror -Recurse -Force
    Remove-Item -LiteralPath $source -Recurse -Force
    Assert-False (Sync-ConformanceSuite -RepoRoot (New-PinnedRepoRoot -Pin $pin)).Ok 'no mirror and no remote fails'
}

Test-Case 'a pin newer than the mirror is fetched into the mirror once' -LinuxOnly 'the mirror is off on Windows' {
    $source = New-SuiteSourceRepo
    $pin1 = (git -C $source rev-parse HEAD).Trim()
    $script:ConformanceSuiteUrl = $source
    Assert-True (Sync-ConformanceSuite -RepoRoot (New-PinnedRepoRoot -Pin $pin1)).Ok
    $pin2 = Add-SourceCommit -Source $source -Text two
    $root = New-PinnedRepoRoot -Pin $pin2
    $r = Sync-ConformanceSuite -RepoRoot $root
    Assert-True $r.Ok $r.Detail
    Assert-Equal $pin2 ((git -C (Join-Path $root 'conformance') rev-parse HEAD).Trim())
    & git -C (Get-ConformanceMirrorPath) cat-file -e "$pin2^{commit}"
    Assert-Equal 0 $LASTEXITCODE 'the mirror now holds the new pin'
}

Test-Case 'a mirror with a missing blob is removed, the clone falls back, and the next run rebuilds a healthy mirror' -LinuxOnly 'the mirror is off on Windows' {
    $source = New-SuiteSourceRepo
    $pin = (git -C $source rev-parse HEAD).Trim()
    $script:ConformanceSuiteUrl = $source
    Assert-True (Sync-ConformanceSuite -RepoRoot (New-PinnedRepoRoot -Pin $pin)).Ok
    $mirror = Get-ConformanceMirrorPath
    $blob = (git -C $mirror rev-parse "${pin}:constructs.txt").Trim()
    $loose = Join-Path $mirror "objects/$($blob.Substring(0, 2))/$($blob.Substring(2))"
    Assert-True (Test-Path -LiteralPath $loose) 'the blob is a loose object in the mirror'
    Remove-Item -LiteralPath $loose -Force
    $root = New-PinnedRepoRoot -Pin $pin
    $r = Sync-ConformanceSuite -RepoRoot $root
    Assert-True $r.Ok $r.Detail
    Assert-Equal $pin ((git -C (Join-Path $root 'conformance') rev-parse HEAD).Trim())
    $again = Sync-ConformanceSuite -RepoRoot (New-PinnedRepoRoot -Pin $pin)
    Assert-True ($again.Ok -and $again.Detail -match 'mirror') "the rebuilt mirror serves the next run: $($again.Detail)"
    & git -C $mirror rev-list --objects --quiet $pin
    Assert-Equal 0 $LASTEXITCODE 'the rebuilt mirror holds every object'
}

Test-Case 'a pin the mirror and the remote lack leaves nothing at the destination and keeps a healthy mirror' -LinuxOnly 'the mirror is off on Windows' {
    $source = New-SuiteSourceRepo
    $pin = (git -C $source rev-parse HEAD).Trim()
    $script:ConformanceSuiteUrl = $source
    Assert-True (Sync-ConformanceSuite -RepoRoot (New-PinnedRepoRoot -Pin $pin)).Ok
    $dest = Join-Path (New-TestTempDir -Prefix 'pg-suite-dest') 'conformance'
    Assert-False (Copy-ConformanceFromMirror -Pin ('9' * 40) -Destination $dest) 'an unknown pin fails'
    Assert-False (Test-Path -LiteralPath $dest) 'nothing is left behind'
    Assert-True (Test-ConformanceMirrorValid -Path (Get-ConformanceMirrorPath)) 'a healthy mirror is kept'
}

Test-Case 'a destination that cannot be written does not cost a healthy mirror, and stale half-built mirrors are cleaned' -LinuxOnly 'uses a path under a regular file' {
    $source = New-SuiteSourceRepo
    $pin = (git -C $source rev-parse HEAD).Trim()
    $script:ConformanceSuiteUrl = $source
    Assert-True (Sync-ConformanceSuite -RepoRoot (New-PinnedRepoRoot -Pin $pin)).Ok
    $mirror = Get-ConformanceMirrorPath
    $stale = "$mirror.new-1"
    New-Item -ItemType Directory -Force -Path $stale | Out-Null
    (Get-Item -LiteralPath $stale).LastWriteTimeUtc = [DateTime]::UtcNow.AddHours(-2)
    $fresh = "$mirror.new-2"
    New-Item -ItemType Directory -Force -Path $fresh | Out-Null
    $file = Join-Path (New-TestTempDir -Prefix 'pg-suite-dest') 'afile'
    Set-Content -Path $file -Value 'x'
    Assert-False (Copy-ConformanceFromMirror -Pin $pin -Destination (Join-Path $file 'conformance'))
    Assert-True (Test-ConformanceMirrorValid -Path $mirror) 'the mirror survives a destination fault'
    Assert-False (Test-Path -LiteralPath $stale) 'a stale half-built mirror is removed'
    Assert-True (Test-Path -LiteralPath $fresh) 'a recent one may belong to a running clone'
}

Test-Case 'PANGLOSS_CONFORMANCE_MIRROR=off neither reads nor creates a mirror' {
    $source = New-SuiteSourceRepo
    $pin = (git -C $source rev-parse HEAD).Trim()
    $script:ConformanceSuiteUrl = $source
    $env:PANGLOSS_CONFORMANCE_MIRROR = 'off'
    try {
        Assert-True ($null -eq (Get-ConformanceMirrorPath))
        $root = New-PinnedRepoRoot -Pin $pin
        $r = Sync-ConformanceSuite -RepoRoot $root
        Assert-True $r.Ok $r.Detail
        Assert-False ($r.Detail -match 'mirror') $r.Detail
    } finally { $env:PANGLOSS_CONFORMANCE_MIRROR = $null }
}

# --- The local-copy override ---

Test-Case 'HC_CONFORMANCE_SUITE uses the directory as is and skips the pin' {
    $local = New-TestTempDir -Prefix 'pg-suite-local'
    Set-Content -Path (Join-Path $local 'constructs.txt') -Value 'local'
    $root = New-PinnedRepoRoot -Pin ('2' * 40)
    $env:HC_CONFORMANCE_SUITE = $local
    try {
        $r = Sync-ConformanceSuite -RepoRoot $root
        Assert-True $r.Ok $r.Detail
        Assert-Equal 'override' $r.Mode
        Assert-Equal $local (Get-ConformanceSuiteDir -RepoRoot $root)
        Assert-False (Test-Path (Join-Path $root 'conformance')) 'nothing was cloned'
        $env:HC_CONFORMANCE_SUITE = (Join-Path $local 'missing')
        Assert-False (Sync-ConformanceSuite -RepoRoot $root).Ok 'an override that is not a suite fails'
    } finally { $env:HC_CONFORMANCE_SUITE = $null }
}

Test-Case 'conformance.ps1 exits 0 for a good override and 18 for a bad one' {
    $local = New-TestTempDir -Prefix 'pg-suite-local2'
    Set-Content -Path (Join-Path $local 'constructs.txt') -Value 'local'
    $script = Join-Path $PSScriptRoot '..\conformance.ps1'
    $env:HC_CONFORMANCE_SUITE = $local
    try {
        & pwsh -NoProfile -File $script *> $null
        Assert-Equal 0 $LASTEXITCODE 'good override'
        $env:HC_CONFORMANCE_SUITE = (Join-Path $local 'missing')
        & pwsh -NoProfile -File $script *> $null
        Assert-Equal 18 $LASTEXITCODE 'bad override'
    } finally { $env:HC_CONFORMANCE_SUITE = $null }
}

$script:ConformanceSuiteUrl = $script:RealUrl
$env:HC_CONFORMANCE_SUITE = $script:SavedOverride
$env:XDG_CACHE_HOME = $script:SavedCacheHome
$env:PANGLOSS_CONFORMANCE_MIRROR = $script:SavedMirrorSwitch
Write-TestSummary
