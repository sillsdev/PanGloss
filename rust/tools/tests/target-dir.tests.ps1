<#
  .DESCRIPTION
  Covers Resolve-WindowsTargetDir: build output goes with the worktree unless the caller names CARGO_TARGET_DIR. Runs on every OS.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$saved = @{ t = $env:CARGO_TARGET_DIR; s = $env:PANGLOSS_SSD_CACHE_ROOT; c = $env:PANGLOSS_CARGO_CACHE_ROOT }
try {
    $rust = Join-Path (New-TestTempDir -Prefix 'pg-target-dir') 'rust'
    New-Item -ItemType Directory -Force -Path (Join-Path $rust '.cargo') | Out-Null

    Test-Case 'the Windows default is the worktree rust/target, whatever the old cache-root variables say' {
        $env:CARGO_TARGET_DIR = $null
        $env:PANGLOSS_SSD_CACHE_ROOT = Join-Path $rust 'elsewhere-ssd'
        $env:PANGLOSS_CARGO_CACHE_ROOT = Join-Path $rust 'elsewhere-hdd'
        Assert-Equal (Join-Path $rust 'target') (Resolve-WindowsTargetDir -RustRoot $rust)
    }

    Test-Case 'an explicit CARGO_TARGET_DIR is kept' {
        $env:CARGO_TARGET_DIR = Join-Path $rust 'named'
        Assert-Equal (Join-Path $rust 'named') (Resolve-WindowsTargetDir -RustRoot $rust)
    }

    Test-Case 'a worktree cargo config that names target-dir is left to cargo' {
        $env:CARGO_TARGET_DIR = $null
        Set-Content -LiteralPath (Join-Path $rust '.cargo/config.toml') -Value "[build]`ntarget-dir = `"x`""
        Assert-True ($null -eq (Resolve-WindowsTargetDir -RustRoot $rust)) 'cargo reads its own config'
    }

    Test-Case 'Get-CargoTargetDir honors unset, absolute, and relative CARGO_TARGET_DIR' {
        $env:CARGO_TARGET_DIR = $null
        Assert-Equal (Join-Path $rust 'target') (Get-CargoTargetDir -RustRoot $rust)
        $abs = Join-Path $rust 'custom-abs'
        $env:CARGO_TARGET_DIR = $abs
        Assert-Equal $abs (Get-CargoTargetDir -RustRoot $rust)
        $env:CARGO_TARGET_DIR = 'custom-rel'
        Assert-Equal ([IO.Path]::GetFullPath('custom-rel', $rust)) (Get-CargoTargetDir -RustRoot $rust)
    }
} finally {
    $env:CARGO_TARGET_DIR = $saved.t; $env:PANGLOSS_SSD_CACHE_ROOT = $saved.s; $env:PANGLOSS_CARGO_CACHE_ROOT = $saved.c
}

Write-TestSummary -DeclaredCases 3
