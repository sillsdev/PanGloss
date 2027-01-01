. "$PSScriptRoot\_release-fixture.ps1"

# release.ps1 -Prepare: changelog stamping, fragments, branching, gh PR creation

Test-Case 'prepare stamps workspace, lock, and changelog on release/vX.Y.Z from origin/main without pushing' {
    $fixture = New-ReleaseFixture
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 0 $result.ExitCode $result.Output
        Assert-Equal 'release/v0.7.0' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('branch', '--show-current'))
        Assert-Equal $fixture.Base (Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', 'HEAD^')) 'branch must start at origin/main'
        Assert-Equal 'release: v0.7.0' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('log', '-1', '--format=%s'))
        Assert-Equal $fixture.Base (Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', 'refs/heads/main')) 'local main must not move'
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '--list')) 'prepare must not tag'
        Assert-True ((Get-Content (Join-Path $fixture.Repository 'rust\Cargo.toml') -Raw) -match 'version = "0\.7\.0"') 'workspace package version must be stamped'
        Assert-True ((Get-Content (Join-Path $fixture.Repository 'packages\client\package.json') -Raw) -match '"version": "0\.7\.0"') '@pangloss/client version must be stamped'
        $updatedLock = Get-Content (Join-Path $fixture.Repository 'rust\Cargo.lock') -Raw
        Assert-True ($updatedLock -match 'name = "pg-cli"\r?\nversion = "?0\.7\.0') "managed refresh must update the lockfile package version: $updatedLock"
        Assert-Equal $fixture.Base (Invoke-TestGit -Repository $fixture.Repository -Arguments @('ls-remote', 'origin', 'refs/heads/main') | ForEach-Object { ($_ -split '\s+')[0] }) 'script must not push main'
        Assert-Equal 0 @(Invoke-TestGit -Repository $fixture.Repository -Arguments @('ls-remote', 'origin') | Where-Object { $_ -match 'release/' }).Count '-NoPush must not push the branch'
        $committedPaths = Invoke-TestGit -Repository $fixture.Repository -Arguments @('diff-tree', '--no-commit-id', '--name-only', '-r', 'HEAD')
        Assert-Equal 'CHANGELOG.md`ndocs/development/release-receipt.txt`npackages/client/package.json`nrust/Cargo.lock`nrust/Cargo.toml' ($committedPaths -replace "`r", '' -replace "`n", '`n') 'commit should hold the changelog, version stamps, and lockfile'
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('status', '--porcelain')) 'release commit must leave the tree clean'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'prepare renames Unreleased to the version with a Released date line' {
    $fixture = New-ReleaseFixture
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 0 $result.ExitCode $result.Output
        $today = Get-Date -Format 'yyyy-MM-dd'
        $text = (Get-Content (Join-Path $fixture.Repository 'CHANGELOG.md') -Raw) -replace "`r`n", "`n"
        Assert-Equal "# Changelog`n`n## 0.7.0`n`nReleased $today.`n`nRelease notes`n`n## 0.6.2`n`nEarlier release`n" $text
    } finally { Remove-ReleaseFixture $fixture }
}

$fragmentSet = @{ 'README.md' = "# About`n"; 'b-second.md' = "- Second (#2)`n  - detail`n"; 'a-first.md' = "- First (#1)`n"; 'B-upper.md' = "- Upper (#3)`r`n" }

Test-Case 'prepare folds fragments in ordinal file-name order, deletes them, and keeps README' {
    $fixture = New-ReleaseFixture -ChangelogText "# Changelog`n`n## 0.6.2`n`nEarlier release`n" -Fragments $fragmentSet
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 0 $result.ExitCode $result.Output
        $today = Get-Date -Format 'yyyy-MM-dd'
        $text = (Get-Content (Join-Path $fixture.Repository 'CHANGELOG.md') -Raw) -replace "`r`n", "`n"
        Assert-Equal "# Changelog`n`n## 0.7.0`n`nReleased $today.`n`n- Upper (#3)`n- First (#1)`n- Second (#2)`n  - detail`n`n## 0.6.2`n`nEarlier release`n" $text
        $left = Invoke-TestGit -Repository $fixture.Repository -Arguments @('ls-tree', '-r', '--name-only', 'HEAD', '--', 'changes')
        Assert-Equal 'changes/unreleased/README.md' $left 'only the README may remain in the release commit'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'prepare appends fragments after a legacy Unreleased body' {
    $fixture = New-ReleaseFixture -Fragments @{ 'a-first.md' = "- First (#1)`n" }
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 0 $result.ExitCode $result.Output
        $today = Get-Date -Format 'yyyy-MM-dd'
        $text = (Get-Content (Join-Path $fixture.Repository 'CHANGELOG.md') -Raw) -replace "`r`n", "`n"
        Assert-Equal "# Changelog`n`n## 0.7.0`n`nReleased $today.`n`nRelease notes`n`n- First (#1)`n`n## 0.6.2`n`nEarlier release`n" $text
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'a fragment that is not a bullet is refused and leaves the tree as found' {
    $fixture = New-ReleaseFixture -Fragments @{ 'a-bad.md' = "Not a bullet`n" }
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 33 $result.ExitCode $result.Output
        Assert-True ($result.Output -match "starting with '- '") 'refusal must say what a fragment holds'
        Assert-Equal 'main' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', '--abbrev-ref', 'HEAD')) 'the original branch must be restored'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'prepare keeps an already-present version section and leaves Unreleased alone' {
    $fixture = New-ReleaseFixture -ChangelogKind Existing
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 0 $result.ExitCode $result.Output
        $changelogDiff = Invoke-TestGit -Repository $fixture.Repository -Arguments @('diff', 'HEAD^', 'HEAD', '--name-only', '--', 'CHANGELOG.md')
        Assert-Equal '' $changelogDiff 'an existing section must not be rewritten'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'prepare branches from origin/main even when HEAD is another, stale branch' {
    $fixture = New-ReleaseFixture
    try {
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('commit', '--allow-empty', '-m', 'advance origin') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('push', 'origin', 'main') | Out-Null
        $tip = Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', 'HEAD')
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('switch', '-c', 'topic', $fixture.Base) | Out-Null
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 0 $result.ExitCode $result.Output
        Assert-Equal $tip (Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', 'HEAD^')) 'release commit must sit on the fetched origin/main tip'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'prepare pushes the branch and opens a PR through gh' {
    $fixture = New-ReleaseFixture
    try {
        $gh = New-GhMock -Root $fixture.Root
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -Publish -Gh $gh.Script
        Assert-Equal 0 $result.ExitCode $result.Output
        $head = Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', 'HEAD')
        Assert-Equal $head (Invoke-TestGit -Repository $fixture.Repository -Arguments @('ls-remote', 'origin', 'refs/heads/release/v0.7.0') | ForEach-Object { ($_ -split '\s+')[0] }) 'release branch must be pushed'
        Assert-Equal $fixture.Base (Invoke-TestGit -Repository $fixture.Repository -Arguments @('ls-remote', 'origin', 'refs/heads/main') | ForEach-Object { ($_ -split '\s+')[0] }) 'main must not be pushed'
        $ghArgs = Get-Content -LiteralPath $gh.Log -Raw
        Assert-True ($ghArgs -match '(?m)^release: v0\.7\.0\r?$') 'PR title must be the release subject'
        Assert-True ($ghArgs -match '(?m)^release/v0\.7\.0\r?$') 'PR head must be the release branch'
        Assert-True ($ghArgs -match '## 0\.7\.0') 'PR body must name the changelog section'
        Assert-True ($ghArgs -notmatch 'Generated with') 'PR body must carry no tool attribution'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'a failing gh pr create exits 35 and leaves the branch pushed' {
    $fixture = New-ReleaseFixture
    try {
        $gh = New-GhMock -Root $fixture.Root -ExitCode 1
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -Publish -Gh $gh.Script
        Assert-Equal 35 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'gh pr create failed') 'refusal must name the PR step'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'Unreleased as the last line with no trailing newline is renamed' {
    $fixture = New-ReleaseFixture -ChangelogText "# Changelog`n`n## 0.6.2`n`nEarlier`n`n## Unreleased"
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 0 $result.ExitCode $result.Output
        $lines = (Get-Content (Join-Path $fixture.Repository 'CHANGELOG.md') -Raw) -split "`n"
        Assert-True ($lines -ccontains '## 0.7.0') 'exact version heading must exist'
        Assert-True ($lines -cnotcontains '## Unreleased') 'Unreleased must be gone'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'only the first of two Unreleased headings is renamed' {
    $fixture = New-ReleaseFixture -ChangelogText "# Changelog`n`n## Unreleased`n`nA`n`n## Unreleased`n`nB`n"
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 0 $result.ExitCode $result.Output
        $text = Get-Content (Join-Path $fixture.Repository 'CHANGELOG.md') -Raw
        Assert-Equal 1 ([regex]::Matches($text, '(?m)^## 0\.7\.0$').Count)
        Assert-Equal 1 ([regex]::Matches($text, '(?m)^## Unreleased$').Count)
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'a CRLF changelog is refused before any branch exists, since CI needs LF lines' {
    $fixture = New-ReleaseFixture -ChangelogText "# Changelog`r`n`r`n## Unreleased`r`n`r`nNotes`r`n"
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 33 $result.ExitCode $result.Output
        Assert-True ($result.Output -match "exact '## 0\.7\.0' line") 'refusal must name the exact heading'
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('branch', '--list', 'release/v0.7.0')) 'the release branch must be removed'
        Assert-Equal 'main' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', '--abbrev-ref', 'HEAD')) 'must switch back'
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('status', '--porcelain')) 'tree must stay clean'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'prepare with a missing gh is refused with 35 before any branch is created' {
    $fixture = New-ReleaseFixture
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -Publish -Gh (Join-Path $fixture.Root 'no-such-gh.ps1')
        Assert-Equal 35 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'cannot run') 'refusal must say gh cannot run'
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('branch', '--list', 'release/v0.7.0'))
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'a non-numeric prerelease version is rejected by parameter validation' {
    $fixture = New-ReleaseFixture
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -Version '0.7.0-rc.1'
        Assert-False ($result.ExitCode -eq 0) 'prerelease version must not be accepted'
        Assert-Equal $fixture.Base (Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', 'HEAD'))
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('status', '--porcelain'))
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'prepare lists semantics fragments first under Parse results may change' {
    $fixture = New-ReleaseFixture -ChangelogText "# Changelog`n`n## 0.6.2`n`nEarlier release`n" -Fragments @{ 'a-plain.md' = "- Plain (#1)`n"; 'b-sem.md' = "---`nsemantics: true`n---`n- Semantic (#2)`n" }
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 0 $result.ExitCode $result.Output
        $today = Get-Date -Format 'yyyy-MM-dd'
        $text = (Get-Content (Join-Path $fixture.Repository 'CHANGELOG.md') -Raw) -replace "`r`n", "`n"
        Assert-Equal "# Changelog`n`n## 0.7.0`n`nReleased $today.`n`n### Parse results may change`n`n- Semantic (#2)`n`n### Changes`n`n- Plain (#1)`n`n## 0.6.2`n`nEarlier release`n" $text
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'prepare refuses a fragment with an unknown front matter key' {
    $fixture = New-ReleaseFixture -ChangelogText "# Changelog`n`n## 0.6.2`n`nEarlier release`n" -Fragments @{ 'a.md' = "---`nsemantic: yes`n---`n- X (#1)`n" }
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 33 $result.ExitCode $result.Output
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'prepare lists breaking fragments first, then semantics, then the rest' {
    $fixture = New-ReleaseFixture -ChangelogText "# Changelog`n`n## 0.6.2`n`nEarlier release`n" -Fragments @{ 'a-plain.md' = "- Plain (#1)`n"; 'b-sem.md' = "---`nsemantics: true`n---`n- Semantic (#2)`n"; 'c-break.md' = "---`nbreaking: true`n---`n- Breaking (#3)`n"; 'd-both.md' = "---`nsemantics: true`nbreaking: true`n---`n- Both (#4)`n"; 'e-off.md' = "---`nbreaking: false`n---`n- Off (#5)`n" }
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 0 $result.ExitCode $result.Output
        $today = Get-Date -Format 'yyyy-MM-dd'
        $text = (Get-Content (Join-Path $fixture.Repository 'CHANGELOG.md') -Raw) -replace "`r`n", "`n"
        Assert-Equal "# Changelog`n`n## 0.7.0`n`nReleased $today.`n`n### Breaking and format changes`n`n- Breaking (#3)`n- Both (#4)`n`n### Parse results may change`n`n- Semantic (#2)`n`n### Changes`n`n- Plain (#1)`n- Off (#5)`n`n## 0.6.2`n`nEarlier release`n" $text
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'prepare refuses a breaking key with a non-boolean value'  {
    $fixture = New-ReleaseFixture -ChangelogText "# Changelog`n`n## 0.6.2`n`nEarlier release`n" -Fragments @{ 'a.md' = "---`nbreaking: yes`n---`n- X (#1)`n" }
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 33 $result.ExitCode $result.Output
    } finally { Remove-ReleaseFixture $fixture }
}

Write-TestSummary
