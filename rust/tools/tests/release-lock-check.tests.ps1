. "$PSScriptRoot\_release-fixture.ps1"

# release.ps1 -Prepare: precondition refusals, dry run, offline lock refresh and managed check

Test-Case 'stale workspace lock is refreshed by real Cargo offline before a real locked check' {
    $fixture = New-ReleaseFixture -RealCargo
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -RealCargo
        Assert-Equal 0 $result.ExitCode $result.Output
        $updatedLock = Get-Content (Join-Path $fixture.Repository 'rust\Cargo.lock') -Raw
        Assert-True ($updatedLock -match 'name = "pg-cli"\r?\nversion = "0\.7\.0"') "Cargo must refresh the workspace member lock version: $updatedLock"
        $lockDiff = Invoke-TestGit -Repository $fixture.Repository -Arguments @('diff', 'HEAD^', 'HEAD', '--', 'rust/Cargo.lock')
        $changedLines = @($lockDiff -split "`n" | Where-Object { $_ -match '^[+-]' -and $_ -notmatch '^(\+\+\+|---)' })
        Assert-Equal 2 $changedLines.Count "only the workspace member version lines may change: $lockDiff"
        Assert-Contains $changedLines '-version = "0.6.2"' 'lock diff should remove the old workspace version only'
        Assert-Contains $changedLines '+version = "0.7.0"' 'lock diff should add the new workspace version only'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'dry run checks preconditions and changes no files, commit, or tag' {
    $fixture = New-ReleaseFixture
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -DryRun
        Assert-Equal 0 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'DRY RUN') 'dry run must identify itself'
        Assert-Equal 'main' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('branch', '--show-current'))
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('branch', '--list', 'release/*')) 'dry run must not create the branch'
        Assert-Equal $fixture.Base (Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', 'HEAD'))
        Assert-Equal '0.6.2' ([regex]::Match((Get-Content (Join-Path $fixture.Repository 'rust\Cargo.toml') -Raw), '(?m)^version\s*=\s*"(?<v>[^"]+)"').Groups['v'].Value)
        Assert-Equal '0.6.2' ([regex]::Match((Get-Content (Join-Path $fixture.Repository 'packages\client\package.json') -Raw), '(?m)^\s*"version"\s*:\s*"(?<v>[^"]+)"').Groups['v'].Value)
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '--list', 'v0.7.0'))
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('status', '--porcelain'))
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'dirty working tree is refused' {
    $fixture = New-ReleaseFixture
    try {
        [System.IO.File]::WriteAllText((Join-Path $fixture.Repository 'untracked.txt'), 'dirty')
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 30 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'working tree has uncommitted changes') 'refusal must name the dirty tree'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'an existing local release branch is refused' {
    $fixture = New-ReleaseFixture
    try {
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('branch', 'release/v0.7.0') | Out-Null
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 31 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'release/v0\.7\.0 already exists') 'refusal must name the branch'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'a release branch already on origin is refused' {
    $fixture = New-ReleaseFixture
    try {
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('push', 'origin', 'main:refs/heads/release/v0.7.0') | Out-Null
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 31 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'already exists on origin') 'refusal must name the remote branch'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'existing version tag is refused' {
    $fixture = New-ReleaseFixture
    try {
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '-a', 'v0.7.0', '-m', 'existing') | Out-Null
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 34 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'v0\.7\.0 already exists locally') 'refusal must name the existing tag'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'version tag created remotely after the local clone is refused' {
    $fixture = New-ReleaseFixture
    try {
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '-a', 'v0.7.0', '-m', 'existing') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('push', 'origin', 'v0.7.0') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '-d', 'v0.7.0') | Out-Null
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 34 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'v0\.7\.0 already exists on origin') 'refusal must name the remote tag'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'workspace version cannot be cut twice' {
    $fixture = New-ReleaseFixture
    try {
        $manifestPath = Join-Path $fixture.Repository 'rust\Cargo.toml'
        $manifest = (Get-Content $manifestPath -Raw) -replace 'version = "0\.6\.2"', 'version = "0.7.0"'
        [System.IO.File]::WriteAllText($manifestPath, $manifest, [System.Text.UTF8Encoding]::new($false))
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('add', 'rust/Cargo.toml') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('commit', '-m', 'already stamped') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('push', 'origin', 'main') | Out-Null
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 33 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'workspace version is already 0\.7\.0') 'refusal must name the already stamped version'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'missing changelog section is refused' {
    $fixture = New-ReleaseFixture -ChangelogKind Missing
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 33 $result.ExitCode $result.Output
        Assert-True ($result.Output -match "neither '## Unreleased' nor '## 0\.7\.0'") 'refusal must name the missing sections'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'managed check failure prevents the release commit' {
    $fixture = New-ReleaseFixture
    try {
        $prior = $env:PG_RELEASE_TEST_FAIL
        $env:PG_RELEASE_TEST_FAIL = '1'
        try { $result = Invoke-ReleaseScript -Repository $fixture.Repository }
        finally { $env:PG_RELEASE_TEST_FAIL = $prior }
        Assert-Equal 32 $result.ExitCode $result.Output
        Assert-Equal $fixture.Base (Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', 'HEAD'))
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '--list', 'v0.7.0'))
        Assert-True ((Get-Content (Join-Path $fixture.Repository 'rust\Cargo.toml') -Raw) -match 'version = "0\.7\.0"') 'failed managed check should leave the attempted stamp for inspection'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'managed offline lock refresh that leaves Cargo.lock unchanged is refused' {
    $fixture = New-ReleaseFixture
    try {
        $prior = $env:PG_RELEASE_TEST_NO_LOCK_UPDATE
        $env:PG_RELEASE_TEST_NO_LOCK_UPDATE = '1'
        try { $result = Invoke-ReleaseScript -Repository $fixture.Repository }
        finally { $env:PG_RELEASE_TEST_NO_LOCK_UPDATE = $prior }
        Assert-Equal 32 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'did not refresh Cargo\.lock') 'refusal must name the ineffective lock refresh'
        Assert-Equal $fixture.Base (Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', 'HEAD'))
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '--list', 'v0.7.0'))
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'offline lock refresh that changes lock metadata outside member versions is refused' {
    $fixture = New-ReleaseFixture
    try {
        $prior = $env:PG_RELEASE_TEST_EXTRA_LOCK_CHANGE
        $env:PG_RELEASE_TEST_EXTRA_LOCK_CHANGE = '1'
        try { $result = Invoke-ReleaseScript -Repository $fixture.Repository }
        finally { $env:PG_RELEASE_TEST_EXTRA_LOCK_CHANGE = $prior }
        Assert-Equal 32 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'changed Cargo\.lock outside local workspace-member version lines') 'refusal must identify changes beyond workspace-member versions'
        Assert-Equal $fixture.Base (Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', 'HEAD'))
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '--list', 'v0.7.0'))
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'a CRLF checkout whose lock Cargo rewrites as LF is accepted' {
    $fixture = New-ReleaseFixture
    try {
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('config', 'core.autocrlf', 'true') | Out-Null
        Remove-Item -LiteralPath (Join-Path $fixture.Repository 'rust\Cargo.lock')
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('checkout', '--', 'rust/Cargo.lock') | Out-Null
        $checkedOut = Get-Content (Join-Path $fixture.Repository 'rust\Cargo.lock') -Raw
        Assert-True ($checkedOut -match "`r`n") 'fixture lock must be checked out with CRLF'
        $prior = $env:PG_RELEASE_TEST_LF_LOCK
        $env:PG_RELEASE_TEST_LF_LOCK = '1'
        try { $result = Invoke-ReleaseScript -Repository $fixture.Repository }
        finally { $env:PG_RELEASE_TEST_LF_LOCK = $prior }
        Assert-Equal 0 $result.ExitCode $result.Output
        Assert-Equal 'release: v0.7.0' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('log', '-1', '--format=%s')) 'release must commit after a line-ending-only rewrite'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'managed check that refreshes the wrong pg-cli lock version is refused' {
    $fixture = New-ReleaseFixture
    try {
        $prior = $env:PG_RELEASE_TEST_BAD_LOCK_VERSION
        $env:PG_RELEASE_TEST_BAD_LOCK_VERSION = '1'
        try { $result = Invoke-ReleaseScript -Repository $fixture.Repository }
        finally { $env:PG_RELEASE_TEST_BAD_LOCK_VERSION = $prior }
        Assert-Equal 32 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'Cargo\.lock records pg-cli version ''9\.9\.9''; expected exactly one local workspace package at ''0\.7\.0''') 'refusal must name the ineffective lock version refresh'
        Assert-Equal $fixture.Base (Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', 'HEAD'))
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '--list', 'v0.7.0'))
    } finally { Remove-ReleaseFixture $fixture }
}

Write-TestSummary
