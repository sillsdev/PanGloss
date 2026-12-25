<#
  .DESCRIPTION
  Covers: Export-ReleaseArtifact and Get-WorkspaceVersion (rust/tools/_common.ps1), in plain temp directories.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

# --- The release deliverable leaves the build cache. ---

Test-Case 'a release binary is copied to dist/v<version>/ with a .sha256 matching the copy''s own bytes' {
    $tgt = New-TestTempDir -Prefix 'pg-export-target'
    $repo = New-TestTempDir -Prefix 'pg-export-repo'
    New-Item -ItemType Directory -Force -Path (Join-Path $tgt 'release') | Out-Null
    $bin = Join-Path $tgt 'release\pangloss.exe'
    Set-Content -Path $bin -Value 'MZ fake binary bytes' -Encoding ascii

    $r = Export-ReleaseArtifact -TargetDir $tgt -RepoRoot $repo -Version '9.9.9'
    Assert-True $r.Ok $r.Detail
    $dest = Join-Path $repo 'dist\v9.9.9\pangloss.exe'
    Assert-True (Test-Path $dest) 'the binary must exist OUTSIDE the target dir once exported'
    Assert-Equal (Get-FileHash -LiteralPath $bin -Algorithm SHA256).Hash (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash
    $sidecar = Get-Content "$dest.sha256" -Raw
    Assert-True ($sidecar -match (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash) 'the .sha256 must record the hash of the copy that shipped'

    # The point of the whole change: deleting the cache must not delete the deliverable.
    Remove-Item -Recurse -Force $tgt -ErrorAction SilentlyContinue
    Assert-True (Test-Path $dest) 'the export must survive its target dir being reclaimed'
    Remove-Item -Recurse -Force $repo -ErrorAction SilentlyContinue
}

Test-Case 'a release profile that produced NO binary refuses instead of reporting a successful export' {
    $tgt = New-TestTempDir -Prefix 'pg-export-empty'
    $repo = New-TestTempDir -Prefix 'pg-export-empty-repo'
    New-Item -ItemType Directory -Force -Path (Join-Path $tgt 'release') | Out-Null
    $r = Export-ReleaseArtifact -TargetDir $tgt -RepoRoot $repo -Version '9.9.9'
    Assert-False $r.Ok 'an export that copied nothing must never read as success'
    Assert-Equal 0 @($r.Exported).Count
    Assert-True ($r.Detail -match 'no release binary') 'the refusal must name what it could not find'
    Assert-False (Test-Path (Join-Path $repo 'dist')) 'a failed export must not leave an empty dist/ implying an artifact exists'
    Remove-Item -Recurse -Force $tgt, $repo -ErrorAction SilentlyContinue
}

Test-Case 'Get-WorkspaceVersion reads the stamped [workspace.package] version, and reports absence rather than guessing' {
    $rustRoot = New-TestTempDir -Prefix 'pg-export-version'
    Set-Content -Path (Join-Path $rustRoot 'Cargo.toml') -Value "[workspace.package]`nversion = `"1.2.3`"`n" -Encoding utf8
    Assert-Equal '1.2.3' (Get-WorkspaceVersion -RustRoot $rustRoot)
    $empty = New-TestTempDir -Prefix 'pg-export-noversion'
    Assert-True ($null -eq (Get-WorkspaceVersion -RustRoot $empty)) 'a missing Cargo.toml must return $null so the caller can refuse, not export to dist/v/'
    Remove-Item -Recurse -Force $rustRoot, $empty -ErrorAction SilentlyContinue
}

Test-Case 'pg.ps1 exports release artifacts even when Resolve-TargetDir returns null (Linux default)' {
    $pg = Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\pg.ps1') -Raw
    Assert-True ($pg -match [regex]::Escape("if (`$Mode -eq 'release' -and `$code -eq 0)")) 'release export must not skip when targetDir is null'
    Assert-True ($pg -match [regex]::Escape('Get-CargoTargetDir -RustRoot $rustRoot')) 'release export must fall back to Get-CargoTargetDir'
}

Write-TestSummary
