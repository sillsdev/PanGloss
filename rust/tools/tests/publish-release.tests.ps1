. "$PSScriptRoot\_test-harness.ps1"

$scriptPath = Join-Path $PSScriptRoot '..\publish-release.ps1'

Test-Case 'publish-release.ps1 parses with zero syntax errors' {
    Assert-True (Test-Path -LiteralPath $scriptPath -PathType Leaf) 'publish-release.ps1 must exist'
    $tokens = $null
    $errors = $null
    [void][System.Management.Automation.Language.Parser]::ParseFile($scriptPath, [ref]$tokens, [ref]$errors)
    Assert-Equal 0 $errors.Count ($errors | ForEach-Object { "$($_.Extent.StartLineNumber): $($_.Message)" })
}

Test-Case 'parameter validation rejects invalid versions' {
    foreach ($bad in @('1.2', 'v0.45.0', '0.45.0-rc.1')) {
        $out = & pwsh -NoProfile -File $scriptPath -Version $bad -Phase Watch -DryRun 2>&1 | Out-String
        Assert-False ($LASTEXITCODE -eq 0) "invalid version [$bad] must be rejected (output: $out)"
    }
}

Test-Case 'DryRun Watch exits 0 with expected message' {
    $out = & pwsh -NoProfile -File $scriptPath -Phase Watch -Version 0.45.0 -DryRun 2>&1 | Out-String
    Assert-Equal 0 $LASTEXITCODE $out
    Assert-True ($out -match [regex]::Escape('[DryRun] Would watch release.yml for v0.45.0.')) $out
}

Test-Case 'DryRun Cleanup exits 0 with expected message and zero side effects' {
    $out = & pwsh -NoProfile -File $scriptPath -Phase Cleanup -Version 99.99.99 -DryRun 2>&1 | Out-String
    Assert-Equal 0 $LASTEXITCODE $out
    Assert-True ($out -match [regex]::Escape('[DryRun] Would remove worktree')) $out
}

Test-Case 'default RootClone and WorktreesRoot contain no hardcoded user path and resolve from script location' {
    $raw = Get-Content -LiteralPath $scriptPath -Raw
    Assert-False ($raw -match '/home/') 'publish-release.ps1 must not contain hardcoded /home/ paths'
    Assert-False ($raw -match '[A-Za-z]:\\Users\\') 'publish-release.ps1 must not contain hardcoded Windows user paths'

    $tmp = New-TestTempDir -Prefix 'publish-release-paths'
    $fakeTools = Join-Path $tmp 'PanGloss\rust\tools'
    New-Item -ItemType Directory -Force -Path $fakeTools | Out-Null
    $copied = Join-Path $fakeTools 'publish-release.ps1'
    Copy-Item -LiteralPath $scriptPath -Destination $copied
    foreach ($helper in @('_common.ps1', '_slots.ps1', '_test-tmp.ps1', '_conformance-driver.ps1', '_platform_linux.ps1', '_linux_gc.ps1')) {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot "..\$helper") -Destination (Join-Path $fakeTools $helper)
    }

    $out = & pwsh -NoProfile -File $copied -Phase Cleanup -Version 99.99.99 2>&1 | Out-String
    Assert-Equal 0 $LASTEXITCODE $out
    $expectedWt = Join-Path (Join-Path $tmp 'PanGloss.worktrees') 'release-99.99.99'
    Assert-True ($out -match [regex]::Escape($expectedWt)) "expected default WorktreesRoot [$expectedWt], got: $out"

    $outCustom = & pwsh -NoProfile -File $copied -Phase Cleanup -Version 99.99.99 -RepoName CustomRepo 2>&1 | Out-String
    Assert-Equal 0 $LASTEXITCODE $outCustom
    $expectedCustom = Join-Path (Join-Path $tmp 'CustomRepo.worktrees') 'release-99.99.99'
    Assert-True ($outCustom -match [regex]::Escape($expectedCustom)) "expected custom RepoName WorktreesRoot [$expectedCustom], got: $outCustom"
}

Write-TestSummary
