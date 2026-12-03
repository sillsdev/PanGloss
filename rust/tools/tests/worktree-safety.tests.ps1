<#
  .DESCRIPTION
  Covers what an unattended or manual worktree cleanup may and may not do: Get-WorktreeRemovalRefusal,
  Remove-ManagedWorktree (removal only through the injected `stile worktree remove` stand-in),
  Remove-WorktreeBuildOutput (rust/target only) and the activity-aware idle rule. Real git repos in temp dirs.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

function Invoke-G { param([string]$Dir, [string[]]$GitArgs) $o = & git -C $Dir @GitArgs 2>&1; if ($LASTEXITCODE -ne 0) { throw "git $($GitArgs -join ' '): $o" } }

function New-WorktreeFixture {
    $root = New-TestTempDir 'pg-wtsafe'
    $origin = Join-Path $root 'origin.git'
    $main = Join-Path $root 'main'
    & git init -q --bare $origin
    & git init -q --initial-branch=main $main
    foreach ($kv in @('user.name=T', 'user.email=t@example.invalid')) { $k, $v = $kv.Split('='); Invoke-G $main @('config', $k, $v) }
    Invoke-G $main @('remote', 'add', 'origin', $origin)
    Set-Content -LiteralPath (Join-Path $main 'a.txt') -Value 'a'
    Invoke-G $main @('add', '.'); Invoke-G $main @('commit', '-q', '-m', 'init'); Invoke-G $main @('push', '-q', '-u', 'origin', 'main')
    $fx = [PSCustomObject]@{ Root = $root; Main = $main; Proc = (Join-Path $root 'proc') }
    New-Item -ItemType Directory -Force -Path $fx.Proc | Out-Null
    return $fx
}

function Add-Worktree {
    param($Fx, [string]$Name, [switch]$Detached, [switch]$Push, [switch]$Unpushed)
    $path = Join-Path $Fx.Root $Name
    if ($Detached) { Invoke-G $Fx.Main @('worktree', 'add', '-q', '--detach', $path, 'main') }
    else {
        Invoke-G $Fx.Main @('worktree', 'add', '-q', '-b', $Name, $path, 'main')
        if ($Push) { Invoke-G $path @('push', '-q', '-u', 'origin', $Name) }
        if ($Unpushed) { Set-Content -LiteralPath (Join-Path $path 'b.txt') -Value 'b'; Invoke-G $path @('add', '.'); Invoke-G $path @('commit', '-q', '-m', 'local only') }
    }
    return (Resolve-Path $path).Path
}

function Set-FakeProcess {
    param($Fx, [int]$ProcessId, [string]$Cwd)
    $d = Join-Path $Fx.Proc "$ProcessId"
    New-Item -ItemType Directory -Force -Path $d | Out-Null
    New-Item -ItemType SymbolicLink -Path (Join-Path $d 'cwd') -Target $Cwd | Out-Null
}

Test-Case 'a detached HEAD, a branch with no upstream, unpushed commits and a locked worktree are each refused' {
    $fx = New-WorktreeFixture
    try {
        $det = Add-Worktree $fx 'det' -Detached
        Assert-Equal 'detached-head' (Get-WorktreeRemovalRefusal -Path $det -ProcRoot $fx.Proc).Refusal
        $noUp = Add-Worktree $fx 'noup'
        Assert-Equal 'no-upstream' (Get-WorktreeRemovalRefusal -Path $noUp -ProcRoot $fx.Proc).Refusal
        $un = Add-Worktree $fx 'unp' -Push -Unpushed
        Assert-Equal 'unpushed' (Get-WorktreeRemovalRefusal -Path $un -ProcRoot $fx.Proc).Refusal
        $lk = Add-Worktree $fx 'lck' -Push
        Invoke-G $fx.Main @('worktree', 'lock', $lk)
        Assert-Equal 'locked' (Get-WorktreeRemovalRefusal -Path $lk -ProcRoot $fx.Proc).Refusal
        $ok = Add-Worktree $fx 'okay' -Push
        Assert-True ($null -eq (Get-WorktreeRemovalRefusal -Path $ok -ProcRoot $fx.Proc)) 'a clean, pushed, unlocked, unused worktree has no refusal'
    } finally { Remove-Item -Recurse -Force -LiteralPath $fx.Root -ErrorAction SilentlyContinue }
}

Test-Case 'a process with its cwd inside the worktree refuses removal and build-output deletion' {
    $fx = New-WorktreeFixture
    try {
        $wt = Add-Worktree $fx 'busy' -Push
        New-Item -ItemType Directory -Force -Path (Join-Path $wt 'rust/target') | Out-Null
        Set-FakeProcess $fx 4242 (Join-Path $wt 'rust')
        $why = Get-WorktreeRemovalRefusal -Path $wt -ProcRoot $fx.Proc
        Assert-True ($why.Refusal -eq 'in-use' -and $why.Detail -match '4242') 'the pid is named'
        $o = Remove-WorktreeBuildOutput -Path $wt -Apply -ProcRoot $fx.Proc
        Assert-True (-not $o.Ok -and $o.Refusal -eq 'in-use') 'build output is kept while a process is inside'
        Assert-True (Test-Path (Join-Path $wt 'rust/target')) 'nothing was deleted'
        $sibling = Join-Path $fx.Root 'busy-other'
        New-Item -ItemType Directory -Force -Path $sibling | Out-Null
        Set-FakeProcess $fx 4243 $sibling
        Remove-Item -Recurse -Force (Join-Path $fx.Proc '4242')
        Assert-True ($null -eq (Get-WorktreeRemovalRefusal -Path $wt -ProcRoot $fx.Proc)) 'a sibling directory sharing a name prefix is not inside the worktree'
    } finally { Remove-Item -Recurse -Force -LiteralPath $fx.Root -ErrorAction SilentlyContinue }
}

Test-Case 'Remove-ManagedWorktree calls the remover only after every refusal passes, and never with --force' {
    $fx = New-WorktreeFixture
    try {
        $calls = [System.Collections.Generic.List[string]]::new()
        $remover = { param($p) $calls.Add($p); Remove-Item -Recurse -Force -LiteralPath $p; [PSCustomObject]@{ Code = 0; Out = '' } }.GetNewClosure()
        $roots = @((Join-Path $fx.Root 'targets')); New-Item -ItemType Directory -Force -Path $roots[0] | Out-Null
        foreach ($case in @(@('d1', 'detached-head'), @('n1', 'no-upstream'), @('u1', 'unpushed'))) {
            $wt = switch ($case[1]) { 'detached-head' { Add-Worktree $fx $case[0] -Detached } 'no-upstream' { Add-Worktree $fx $case[0] } 'unpushed' { Add-Worktree $fx $case[0] -Push -Unpushed } }
            $r = Remove-ManagedWorktree -RepoRoot $fx.Main -Path $wt -Apply -RepositoryId 'x' -Roots $roots -BusyProcesses @() -ProcRoot $fx.Proc -Remover $remover
            Assert-True (-not $r.Ok -and $r.Refusal -eq $case[1]) "$($case[0]) must refuse with $($case[1]), got '$($r.Refusal)'"
            Assert-True (Test-Path $wt) "$($case[0]) must still exist"
        }
        Assert-Equal 0 $calls.Count 'the remover is never reached on a refusal'
        $good = Add-Worktree $fx 'good' -Push
        $dry = Remove-ManagedWorktree -RepoRoot $fx.Main -Path $good -RepositoryId 'x' -Roots $roots -BusyProcesses @() -ProcRoot $fx.Proc -Remover $remover
        Assert-True ($dry.Ok -and $calls.Count -eq 0 -and (Test-Path $good)) 'a dry run removes nothing'
        $r = Remove-ManagedWorktree -RepoRoot $fx.Main -Path $good -Apply -RepositoryId 'x' -Roots $roots -BusyProcesses @() -ProcRoot $fx.Proc -Remover $remover
        Assert-True ($r.Ok -and $calls.Count -eq 1 -and -not (Test-Path $good)) 'a safe worktree goes through the remover'
        $failing = { param($p) [PSCustomObject]@{ Code = 1; Out = 'stile said no' } }
        $again = Add-Worktree $fx 'good2' -Push
        $f = Remove-ManagedWorktree -RepoRoot $fx.Main -Path $again -Apply -RepositoryId 'x' -Roots $roots -BusyProcesses @() -ProcRoot $fx.Proc -Remover $failing
        Assert-True (-not $f.Ok -and $f.Refusal -eq 'remove-failed' -and (Test-Path $again)) 'a failing stile removal is a refusal and deletes nothing itself'
        $common = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\_common.ps1')
        Assert-True ($common -match '& stile worktree remove \$WorktreePath 2>&1' -and $common -notmatch '& stile worktree remove[^\n]*--force') 'the default remover is stile without --force'
        $fn = [regex]::Match($common, '(?s)function Remove-ManagedWorktree \{.*?\n\}\n').Value
        Assert-False ($fn -match 'Remove-Item') 'Remove-ManagedWorktree has no direct delete'
    } finally { Remove-Item -Recurse -Force -LiteralPath $fx.Root -ErrorAction SilentlyContinue }
}

Test-Case 'build-output cleanup deletes rust/target only, and a dry run deletes nothing' {
    $fx = New-WorktreeFixture
    try {
        $wt = Add-Worktree $fx 'tgt' -Push
        New-Item -ItemType Directory -Force -Path (Join-Path $wt 'rust/target') | Out-Null
        Set-Content -LiteralPath (Join-Path $wt 'rust/target/blob') -Value ('x' * 1000)
        New-Item -ItemType Directory -Force -Path (Join-Path $wt 'conformance') | Out-Null
        Set-Content -LiteralPath (Join-Path $wt 'conformance/keep.txt') -Value 'ignored data'
        $dry = Remove-WorktreeBuildOutput -Path $wt -ProcRoot $fx.Proc
        Assert-True ($dry.Ok -and $dry.Freed -ge 1000 -and (Test-Path (Join-Path $wt 'rust/target/blob'))) 'dry run reports bytes and keeps them'
        $do = Remove-WorktreeBuildOutput -Path $wt -Apply -ProcRoot $fx.Proc
        Assert-True ($do.Ok -and -not (Test-Path (Join-Path $wt 'rust/target'))) 'rust/target is gone'
        Assert-True ((Test-Path (Join-Path $wt 'a.txt')) -and (Test-Path (Join-Path $wt 'conformance/keep.txt'))) 'source and ignored data stay'
    } finally { Remove-Item -Recurse -Force -LiteralPath $fx.Root -ErrorAction SilentlyContinue }
}

Test-Case 'a fresh checkout on an old base is not idle: stale means no commit and no worktree activity' {
    $fx = New-WorktreeFixture
    try {
        $old = Add-Worktree $fx 'oldbase' -Push
        # Backdate the commit only; the worktree itself was created just now.
        $env:GIT_COMMITTER_DATE = '2020-01-01T00:00:00'; $env:GIT_AUTHOR_DATE = '2020-01-01T00:00:00'
        try { Invoke-G $old @('commit', '-q', '--allow-empty', '-m', 'old') } finally { $env:GIT_COMMITTER_DATE = $null; $env:GIT_AUTHOR_DATE = $null }
        Assert-Equal 0 @(Get-StaleWorktreeCandidates -RepoRoot $fx.Main -IdleDays 2).Count 'recent worktree activity keeps it off the list'
        $gitdir = & git -C $old rev-parse --absolute-git-dir
        foreach ($f in @($gitdir, (Join-Path $gitdir 'HEAD'), (Join-Path $gitdir 'logs/HEAD'), $old)) { (Get-Item -LiteralPath $f -Force).LastWriteTime = [datetime]'2020-01-01' }
        Assert-Equal 1 @(Get-StaleWorktreeCandidates -RepoRoot $fx.Main -IdleDays 2).Count 'with old commit and old activity it is a candidate'
    } finally { Remove-Item -Recurse -Force -LiteralPath $fx.Root -ErrorAction SilentlyContinue }
}

Test-Case 'the disk-only gc path never reaps processes or removes a worktree' {
    $pg = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\pg.ps1')
    Assert-True ($pg -match '(?s)if \(-not \$DiskOnly\) \{\s+\$processGc = Remove-LinuxOrphanedBuildProcesses') 'the process sweep is skipped under -DiskOnly'
    Assert-True ($pg -match '(?s)if \(-not \$DiskOnly\) \{\s+Remove-OrphanedCargoProcesses.*?Remove-StaleBuildSlotHolders') 'the slot-holder reaping is skipped under -DiskOnly'
    Assert-True ($pg -match '(?s)if \(\$DiskOnly\) \{\s+\$o = Remove-WorktreeBuildOutput.*?continue\s+\}\s+\$busyWorktreeProcesses') 'under -DiskOnly a worktree is only offered, never passed to Remove-ManagedWorktree'
    $common = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\_common.ps1')
    Assert-True ($common -match 'pg\.ps1''\) -Mode gc -Apply -DiskOnly') 'admission runs gc with -DiskOnly'
}

Write-TestSummary
