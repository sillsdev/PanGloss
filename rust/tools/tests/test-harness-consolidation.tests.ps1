. "$PSScriptRoot\_test-harness.ps1"

. "$PSScriptRoot\..\_test-inventory.ps1"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$inventoryPath = 'rust/tools/_test-inventory.ps1'
$crateSpecs = @(Get-TestSourceCrateSpecs -RepoRoot $repoRoot)

foreach ($spec in $crateSpecs) {
    $packageRoot = $spec.PackageRoot
    $testsRoot = Join-Path $packageRoot 'tests'
    $manifestPath = Join-Path $packageRoot 'Cargo.toml'
    $cargoToml = Get-Content -Raw -LiteralPath $manifestPath
    $targets = @(Get-TestTargets $cargoToml)

    Test-Case "$($spec.Name) declares its explicit integration-test target range" {
        Assert-True ($targets.Count -ge $spec.MinTargets -and $targets.Count -le $spec.MaxTargets) `
            "expected $($spec.MinTargets)–$($spec.MaxTargets) explicit [[test]] targets, got $($targets.Count)"
        Assert-True ($cargoToml -match '(?ms)^\[package\]\s*(?:(?!^\[).)*?^autotests\s*=\s*false\s*$') `
            'Cargo must disable implicit integration-test discovery'
    }

    Test-Case "$($spec.Name) has unique existing explicit target paths" {
        Assert-True ($targets.Count -gt 0) 'Cargo manifest has no explicit integration-test targets'
        $duplicateNames = @($targets | Group-Object Name | Where-Object Count -gt 1 | ForEach-Object Name)
        $duplicatePaths = @($targets | Group-Object Path | Where-Object Count -gt 1 | ForEach-Object Name)
        $missingPaths = @($targets | Where-Object {
            -not (Test-Path -LiteralPath (Join-Path $packageRoot $_.Path))
        } | ForEach-Object Path)
        Assert-Equal 0 $duplicateNames.Count "duplicate Cargo test target names: $($duplicateNames -join ', ')"
        Assert-Equal 0 $duplicatePaths.Count "duplicate Cargo test target paths: $($duplicatePaths -join ', ')"
        Assert-Equal 0 $missingPaths.Count "Cargo test targets point at missing files: $($missingPaths -join ', ')"
    }

    Test-Case "$($spec.Name) maps every original source exactly once" {
        $problems = @(Get-TestSourceMappingProblems -Spec $spec -InventoryPath $inventoryPath)
        Assert-Equal 0 $problems.Count ("test source inventory is inconsistent:`n  " + ($problems -join "`n  "))
    }
}

. "$PSScriptRoot\..\_common.ps1"
$backendTestsRoot = Join-Path $repoRoot 'rust\crates\pg-foma-backend\tests'
$fomaTestsRoot = Join-Path $repoRoot 'rust\crates\pg-foma\tests'
Test-Case 'an absorbed backend test-file stem resolves to its harness and module' {
    $r = Resolve-HarnessTestTarget -TestsDir $backendTestsRoot -TestTarget 'cover_subrule_morphosyntactic_gating'
    Assert-True ($null -ne $r) 'an absorbed stem must resolve'
    Assert-Equal 'cover_subrule_morphosyntactic_gating' $r.Module
    Assert-True (Test-Path (Join-Path $backendTestsRoot "harnesses\$($r.Target).rs")) 'the resolved target must be a harness'
}
Test-Case 'a standalone compiler target still resolves to itself' {
    Assert-Equal $null (Resolve-HarnessTestTarget -TestsDir $backendTestsRoot -TestTarget 'typology_speedup') 'a standalone target stays itself'
}

Test-Case 'an unlisted root-level test source is reported with the exact ExpectedSourceNames edit' {
    $pkg = New-TestTempDir -Prefix 'inventory'
    New-Item -ItemType Directory -Force -Path (Join-Path $pkg 'tests/harnesses') | Out-Null
    Set-Content -LiteralPath (Join-Path $pkg 'Cargo.toml') -Value "[package]`nautotests = false`n[[test]]`nname = `"h`"`npath = `"tests/harnesses/h.rs`"`n"
    Set-Content -LiteralPath (Join-Path $pkg 'tests/harnesses/h.rs') -Value "#[path = `"../listed.rs`"]`nmod listed;`n"
    Set-Content -LiteralPath (Join-Path $pkg 'tests/listed.rs') -Value ''
    Set-Content -LiteralPath (Join-Path $pkg 'tests/brand_new.rs') -Value ''
    $spec = @{ Name = 'pg-fixture'; PackageRoot = $pkg; ExpectedSourceNames = @('listed.rs') }
    $problems = @(Get-TestSourceMappingProblems -Spec $spec -InventoryPath 'inv.ps1')
    Assert-Equal 1 $problems.Count ($problems -join '; ')
    Assert-True ($problems[0] -like "*add the line 'brand_new.rs' to the ExpectedSourceNames of the 'pg-fixture' entry in inv.ps1*") $problems[0]
}

Write-TestSummary
