<#
  .DESCRIPTION
  Late build-seed restore for pg.ps1. The seed is restored once, from .stile/on-worktree-new, and build-seed.ps1 refuses when
  rust/target exists. A worktree whose target was removed afterwards (by anything) used to build cold, 8-15 GB of unshared
  target each. Invoke-LateSeedRestore calls build-seed.ps1 -Action restore when the default target (rust/target) is missing or
  an empty directory, and does nothing otherwise: a partially populated target is never restored over. It never throws.
  PANGLOSS_BUILD_SEED=0 disables it. Returns $null when nothing was attempted, else a one-line message; the receipt
  value is 'restored-missing-target' on a hit and 'restore-missing-target-failed' otherwise.
#>

function Test-SeedTargetMissingOrEmpty {
    param([string]$TargetPath)
    if (-not (Test-Path -LiteralPath $TargetPath)) { return $true }
    $item = Get-Item -LiteralPath $TargetPath -Force
    if (-not $item.PSIsContainer) { return $false }
    return -not (Get-ChildItem -LiteralPath $TargetPath -Force | Select-Object -First 1)
}

function Invoke-LateSeedRestore {
    param(
        [Parameter(Mandatory)][string]$RepoRoot,
        # An explicit CARGO_TARGET_DIR or cache root target is outside what the seed restores: pass $true to skip.
        [switch]$CustomTarget,
        # Test seam: stands in for `pwsh build-seed.ps1 -Action restore`; returns the restore's one-line text, throws on failure.
        [scriptblock]$Restorer = {
            param($Root)
            $out = & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'build-seed.ps1') -Action restore -RepoRoot $Root 2>&1 | Out-String
            if ($LASTEXITCODE -ne 0) { throw $out.Trim() }
            $out.Trim()
        }
    )
    $script:PgLateSeedReceipt = $null
    try {
        if ($env:PANGLOSS_BUILD_SEED -eq '0' -or -not $IsLinux -or $CustomTarget) { return $null }
        $target = Join-Path $RepoRoot 'rust/target'
        if (-not (Test-SeedTargetMissingOrEmpty -TargetPath $target)) { return $null }
        # An empty directory blocks the restore ("already exists"); removing it without -Recurse cannot lose anything.
        if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Force }
        $text = [string](& $Restorer $RepoRoot)
        if ($text -match 'build seed: hit') {
            $script:PgLateSeedReceipt = 'restored-missing-target'
            return "[pg] build seed: rust/target was missing, restored it ($($text.Trim()))"
        }
        $script:PgLateSeedReceipt = 'restore-missing-target-failed'
        return "[pg] build seed: rust/target was missing and no seed restored it ($($text.Trim())); building cold"
    } catch {
        $script:PgLateSeedReceipt = 'restore-missing-target-failed'
        return "[pg] build seed: rust/target was missing and the restore failed ($($_.Exception.Message.Trim())); building cold"
    }
}
