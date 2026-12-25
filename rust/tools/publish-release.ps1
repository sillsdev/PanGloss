<#
.SYNOPSIS
  Stable-path wrapper around PanGloss's rust/tools/release.ps1 for single-approval publishing.
.DESCRIPTION
  Runs PanGloss release phases from a fixed script path so approval prefix-matching covers every
  version (no version-specific worktree path in the command line). Always delegates version
  stamping, changelog folding, lane-corpus checking (exit 36), and annotated tagging to the
  worktree's own rust/tools/release.ps1, and uses stile for worktree creation/removal.

.EXAMPLE
  pwsh -NoProfile -File rust/tools/publish-release.ps1 -Version 0.45.0 -Phase All
  pwsh -NoProfile -File rust/tools/publish-release.ps1 -Version 0.45.0 -Phase Prepare -DryRun
  pwsh -NoProfile -File rust/tools/publish-release.ps1 -Version 0.44.0 -Phase Watch
#>
[CmdletBinding(PositionalBinding = $false)]
param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+$')]
    [string]$Version,

    [ValidateSet('Prepare', 'Enqueue', 'Tag', 'Watch', 'Cleanup', 'All')]
    [string]$Phase = 'All',

    [switch]$DryRun,
    [switch]$SkipCleanup,
    [string]$DeclaredDifferences,

    [string]$Repo = 'sillsdev/PanGloss',
    [string]$RepoName = 'PanGloss',
    [string]$RootClone = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path,
    [string]$WorktreesRoot = ''
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '_common.ps1')

if (-not $RootClone) {
    $RootClone = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
}
if (-not $WorktreesRoot) {
    $trimmedRoot = $RootClone.TrimEnd('/', '\')
    if (-not $trimmedRoot) { $trimmedRoot = $RootClone }
    $WorktreesRoot = Join-Path (Split-Path -Parent $trimmedRoot) "$RepoName.worktrees"
}

$WorktreeName = "release-$Version"
$WorktreePath = Join-Path $WorktreesRoot $WorktreeName
$ReleaseScript = Join-Path $WorktreePath 'rust/tools/release.ps1'
$Branch = "release/v$Version"
$TagName = "v$Version"
$PwshBin = (Get-Process -Id $PID).Path

function Write-Step([string]$Msg) {
    Write-Host "[publish $Version] $Msg" -ForegroundColor Cyan
}

function Fail([string]$Msg, [int]$Code = 1) {
    Write-Host "[publish $Version] ERROR: $Msg" -ForegroundColor Red
    exit $Code
}

function Ensure-Worktree {
    Write-Step "Fetching origin/main and tags in $RootClone"
    & git -C $RootClone fetch origin main --tags
    if ($LASTEXITCODE -ne 0) { Fail 'git fetch failed' $LASTEXITCODE }

    if (-not (Test-Path -LiteralPath $WorktreePath -PathType Container)) {
        Write-Step "Creating worktree via stile: $WorktreeName"
        & stile worktree new $RepoName $WorktreeName
        if ($LASTEXITCODE -ne 0) { Fail "stile worktree new $RepoName $WorktreeName failed" $LASTEXITCODE }
    } else {
        Write-Step "Reusing existing worktree: $WorktreePath"
    }

    if (-not (Test-Path -LiteralPath $ReleaseScript -PathType Leaf)) {
        Fail "Missing release script at $ReleaseScript" 1
    }
}

function Get-ReleasePr([string]$State = 'all') {
    $json = & gh pr list --repo $Repo --head $Branch --state $State --json number,state,isDraft,headRefOid,url,mergeCommit
    if ($LASTEXITCODE -ne 0) { Fail 'gh pr list failed' $LASTEXITCODE }
    $items = @($json | ConvertFrom-Json)
    if ($items.Count -gt 0) { return $items[0] }
    return $null
}

function Invoke-Prepare {
    Ensure-Worktree
    $argv = @('-NoProfile', '-File', $ReleaseScript, '-Prepare', '-Version', $Version)
    if ($DryRun) { $argv += '-DryRun' }
    if ($DeclaredDifferences) { $argv += @('-DeclaredDifferences', $DeclaredDifferences) }

    Write-Step "Running release.ps1 -Prepare -Version $Version"
    Push-Location $WorktreePath
    try {
        & $PwshBin @argv
        $rc = $LASTEXITCODE
    } finally {
        Pop-Location
    }
    if ($rc -ne 0) {
        if ($rc -eq 36) {
            Fail 'release.ps1 exited 36 (undeclared lane-corpus difference). Inspect and pass -DeclaredDifferences if intentional.' 36
        }
        Fail "release.ps1 -Prepare exited $rc" $rc
    }

    if ($DryRun) {
        Write-Step 'DryRun complete.'
        return
    }

    $binName = if ($IsWindows) { 'pangloss.exe' } else { 'pangloss' }
    $bin = Join-Path (Get-CargoTargetDir -RustRoot (Join-Path $WorktreePath 'rust')) (Join-Path 'release' $binName)
    if (Test-Path -LiteralPath $bin -PathType Leaf) {
        Write-Step 'Verifying pangloss --describe exits 0'
        & $bin --describe | Out-Null
        if ($LASTEXITCODE -ne 0) { Fail 'pangloss --describe failed' $LASTEXITCODE }
    }

    $pr = Get-ReleasePr 'open'
    if (-not $pr) { Fail "No open PR found for branch $Branch after -Prepare" 1 }
    Write-Step "Opened PR #$($pr.number) ($($pr.headRefOid)): $($pr.url)"
}

function Invoke-Enqueue {
    $pr = Get-ReleasePr 'open'
    if (-not $pr) {
        $merged = Get-ReleasePr 'merged'
        if ($merged) {
            Write-Step "PR #$($merged.number) is already merged; skipping enqueue."
            return
        }
        Fail "No open PR found for branch $Branch" 1
    }

    if ($pr.isDraft) {
        if ($DryRun) {
            Write-Step "[DryRun] Would mark PR #$($pr.number) ready for review."
        } else {
            Write-Step "Marking PR #$($pr.number) ready for review"
            & gh pr ready $pr.number --repo $Repo
            if ($LASTEXITCODE -ne 0) { Fail "gh pr ready #$($pr.number) failed" $LASTEXITCODE }
            Start-Sleep -Seconds 30
        }
    }

    Write-Step "Waiting for CI checks to register on PR #$($pr.number)..."
    $checkDeadline = (Get-Date).AddMinutes(3)
    while ((Get-Date) -lt $checkDeadline) {
        $chkJson = & gh pr checks $pr.number --repo $Repo --json name 2>$null
        if ($LASTEXITCODE -in @(0, 8) -and $chkJson) {
            $chks = @($chkJson | ConvertFrom-Json)
            if ($chks.Count -gt 0) { break }
        }
        Start-Sleep -Seconds 10
    }

    Write-Step "Watching CI checks on PR #$($pr.number)..."
    & gh pr checks $pr.number --repo $Repo --watch --fail-fast
    if ($LASTEXITCODE -ne 0) { Fail "CI checks failed on PR #$($pr.number)" $LASTEXITCODE }

    # Re-fetch head SHA after checks pass so --match-head-commit matches the tested commit.
    $pr = Get-ReleasePr 'open'
    if ($DryRun) {
        Write-Step "[DryRun] Would enqueue PR #$($pr.number) @ $($pr.headRefOid)."
        return
    }

    Write-Step "Enqueueing PR #$($pr.number) @ $($pr.headRefOid)"
    & gh pr merge $pr.number --repo $Repo --auto --squash --match-head-commit $pr.headRefOid
    if ($LASTEXITCODE -ne 0) { Fail "gh pr merge #$($pr.number) failed" $LASTEXITCODE }
}

function Invoke-Tag([bool]$WaitForMerge) {
    $deadline = (Get-Date).AddMinutes(45)
    while ($true) {
        $pr = Get-ReleasePr 'all'
        if ($pr -and $pr.state -eq 'MERGED') {
            Write-Step "PR #$($pr.number) merged as $($pr.mergeCommit.oid)"
            break
        }
        if (-not $WaitForMerge) {
            $state = if ($pr) { $pr.state } else { 'NOT FOUND' }
            Fail "PR for $Branch is not MERGED yet (state: $state)" 1
        }
        if ((Get-Date) -ge $deadline) {
            Fail "Timed out waiting for PR on $Branch to merge" 1
        }
        Write-Step "Waiting 20s for PR #$($pr.number) to finish merging..."
        Start-Sleep -Seconds 20
    }

    Ensure-Worktree
    $argv = @('-NoProfile', '-File', $ReleaseScript, '-Tag', '-Version', $Version, '-Push')
    if ($DryRun) { $argv += '-DryRun' }

    Write-Step "Running release.ps1 -Tag -Version $Version -Push"
    Push-Location $WorktreePath
    try {
        & $PwshBin @argv
        $rc = $LASTEXITCODE
    } finally {
        Pop-Location
    }
    if ($rc -ne 0) { Fail "release.ps1 -Tag exited $rc" $rc }
}

function Invoke-Watch {
    if ($DryRun) {
        Write-Step "[DryRun] Would watch release.yml for $TagName."
        return
    }

    Write-Step "Looking up release.yml run for $TagName..."
    $runId = $null
    $deadline = (Get-Date).AddMinutes(5)
    while ((Get-Date) -lt $deadline) {
        $json = & gh run list --repo $Repo --workflow release.yml --branch $TagName --limit 1 --json databaseId,status
        if ($LASTEXITCODE -eq 0 -and $json) {
            $runs = @($json | ConvertFrom-Json)
            if ($runs.Count -gt 0) {
                $runId = $runs[0].databaseId
                break
            }
        }
        Start-Sleep -Seconds 10
    }
    if (-not $runId) { Fail "No release.yml run appeared for $TagName within 5 minutes" 1 }

    Write-Step "Watching release.yml run $runId..."
    & gh run watch $runId --repo $Repo --exit-status
    if ($LASTEXITCODE -ne 0) { Fail "release.yml run $runId failed" $LASTEXITCODE }

    Write-Step "Confirming GitHub release $TagName..."
    & gh release view $TagName --repo $Repo --json tagName,isDraft,publishedAt,url
    if ($LASTEXITCODE -ne 0) { Fail "gh release view $TagName failed" $LASTEXITCODE }
}

function Invoke-Cleanup {
    if ($SkipCleanup) {
        Write-Step 'SkipCleanup set; leaving worktree in place.'
        return
    }
    if ($DryRun) {
        Write-Step "[DryRun] Would remove worktree $WorktreeName via stile."
        return
    }
    if (Test-Path -LiteralPath $WorktreePath -PathType Container) {
        Write-Step "Removing worktree via stile: $WorktreePath"
        & stile worktree remove $WorktreePath
        if ($LASTEXITCODE -ne 0) { Fail "stile worktree remove $WorktreePath failed" $LASTEXITCODE }
    } else {
        Write-Step "Worktree $WorktreePath already removed."
    }
}

switch ($Phase) {
    'Prepare' { Invoke-Prepare }
    'Enqueue' { Invoke-Enqueue }
    'Tag'     { Invoke-Tag -WaitForMerge:$false }
    'Watch'   { Invoke-Watch }
    'Cleanup' { Invoke-Cleanup }
    'All'     {
        Invoke-Prepare
        Invoke-Enqueue
        Invoke-Tag -WaitForMerge:$true
        Invoke-Watch
        Invoke-Cleanup
        Write-Step "Release $TagName published and cleaned up!"
    }
}
