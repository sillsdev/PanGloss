. "$PSScriptRoot\_release-fixture.ps1"

# release.ps1 -Tag: tagging the merged release commit and its refusals

Test-Case 'tag names the merged release commit, not later commits, and does not push by default' {
    $fixture = New-ReleaseFixture
    try {
        Assert-Equal 0 (Invoke-ReleaseScript -Repository $fixture.Repository).ExitCode
        $merged = Merge-ReleaseBranch -Fixture $fixture -LaterCommit
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -Mode Tag
        Assert-Equal 0 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'git push origin v0\.7\.0') 'script must print the tag push command'
        Assert-Equal 'tag' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('cat-file', '-t', 'refs/tags/v0.7.0'))
        Assert-Equal $merged (Invoke-TestGit -Repository $fixture.Repository -Arguments @('rev-parse', 'refs/tags/v0.7.0^{commit}')) 'tag must sit on the release commit'
        Assert-Equal 'PanGloss v0.7.0' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('for-each-ref', '--format=%(contents)', 'refs/tags/v0.7.0'))
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('ls-remote', 'origin', 'refs/tags/v0.7.0')) 'tag must not be pushed without -Push'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'tag -Push pushes the annotated tag to origin' {
    $fixture = New-ReleaseFixture
    try {
        Assert-Equal 0 (Invoke-ReleaseScript -Repository $fixture.Repository).ExitCode
        $merged = Merge-ReleaseBranch -Fixture $fixture
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -Mode Tag -Push
        Assert-Equal 0 $result.ExitCode $result.Output
        Assert-True ((Invoke-TestGit -Repository $fixture.Repository -Arguments @('ls-remote', 'origin', 'refs/tags/v0.7.0^{}')) -match $merged) 'origin must hold the tag on the release commit'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'tag dry run creates nothing' {
    $fixture = New-ReleaseFixture
    try {
        Assert-Equal 0 (Invoke-ReleaseScript -Repository $fixture.Repository).ExitCode
        Merge-ReleaseBranch -Fixture $fixture | Out-Null
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -Mode Tag -DryRun
        Assert-Equal 0 $result.ExitCode $result.Output
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '--list'))
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'tag is refused while origin/main still has another workspace version' {
    $fixture = New-ReleaseFixture
    try {
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -Mode Tag
        Assert-Equal 33 $result.ExitCode $result.Output
        Assert-True ($result.Output -match "workspace version is '0\.6\.2', not 0\.7\.0") 'refusal must name both versions'
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '--list'))
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'tag is refused when the release commit has no changelog section' {
    $fixture = New-ReleaseFixture
    try {
        $manifestPath = Join-Path $fixture.Repository 'rust\Cargo.toml'
        [System.IO.File]::WriteAllText($manifestPath, ((Get-Content $manifestPath -Raw) -replace '0\.6\.2', '0.7.0'), [System.Text.UTF8Encoding]::new($false))
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('commit', '-a', '-m', 'stamp without notes') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('push', 'origin', 'main') | Out-Null
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -Mode Tag
        Assert-Equal 33 $result.ExitCode $result.Output
        Assert-True ($result.Output -match "no '## 0\.7\.0' CHANGELOG\.md section") 'refusal must name the missing section'
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '--list'))
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'tag is refused when the tag already exists locally or on origin' {
    $fixture = New-ReleaseFixture
    try {
        Assert-Equal 0 (Invoke-ReleaseScript -Repository $fixture.Repository).ExitCode
        Merge-ReleaseBranch -Fixture $fixture | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '-a', 'v0.7.0', '-m', 'existing') | Out-Null
        $local = Invoke-ReleaseScript -Repository $fixture.Repository -Mode Tag
        Assert-Equal 34 $local.ExitCode $local.Output
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('push', 'origin', 'v0.7.0') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '-d', 'v0.7.0') | Out-Null
        $remote = Invoke-ReleaseScript -Repository $fixture.Repository -Mode Tag
        Assert-Equal 34 $remote.ExitCode $remote.Output
        Assert-True ($remote.Output -match 'already exists on origin') 'refusal must name the remote tag'
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'tag is refused in a shallow clone' {
    $fixture = New-ReleaseFixture
    try {
        Assert-Equal 0 (Invoke-ReleaseScript -Repository $fixture.Repository).ExitCode
        Merge-ReleaseBranch -Fixture $fixture -LaterCommit | Out-Null
        $shallow = Join-Path $fixture.Root 'shallow'
        Invoke-TestGit -Repository $fixture.Root -Arguments @('clone', '--quiet', '--depth', '1', '--branch', 'main', ('file://' + ($fixture.Remote -replace '\\', '/')), $shallow) | Out-Null
        $result = Invoke-ReleaseScript -Repository $shallow -Mode Tag
        Assert-Equal 31 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'shallow') 'refusal must name the shallow clone'
        Assert-Equal '' (Invoke-TestGit -Repository $shallow -Arguments @('tag', '--list'))
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'tag is refused when the walk reaches a commit with an unreadable workspace version' {
    $fixture = New-ReleaseFixture
    try {
        $manifestPath = Join-Path $fixture.Repository 'rust\Cargo.toml'
        $original = Get-Content $manifestPath -Raw
        [System.IO.File]::WriteAllText($manifestPath, ($original -replace 'version = "0\.6\.2"', 'version = 0.6.2'), [System.Text.UTF8Encoding]::new($false))
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('commit', '-a', '-m', 'reformat version') | Out-Null
        [System.IO.File]::WriteAllText($manifestPath, ($original -replace '0\.6\.2', '0.7.0'), [System.Text.UTF8Encoding]::new($false))
        [System.IO.File]::WriteAllText((Join-Path $fixture.Repository 'CHANGELOG.md'), "# Changelog`n`n## 0.7.0`n`nNotes`n", [System.Text.UTF8Encoding]::new($false))
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('commit', '-a', '-m', 'stamp') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('push', 'origin', 'main') | Out-Null
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -Mode Tag
        Assert-Equal 33 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'could not read the workspace version') 'refusal must say the walk hit an unreadable version'
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '--list'))
    } finally { Remove-ReleaseFixture $fixture }
}

Test-Case 'tag is refused when packages/client/package.json version does not match' {
    $fixture = New-ReleaseFixture
    try {
        Assert-Equal 0 (Invoke-ReleaseScript -Repository $fixture.Repository).ExitCode
        $pkgPath = Join-Path $fixture.Repository 'packages\client\package.json'
        [System.IO.File]::WriteAllText($pkgPath, ((Get-Content $pkgPath -Raw) -replace '0\.7\.0', '0.6.2'), [System.Text.UTF8Encoding]::new($false))
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('commit', '-a', '-m', 'drift client version') | Out-Null
        Merge-ReleaseBranch -Fixture $fixture | Out-Null
        $result = Invoke-ReleaseScript -Repository $fixture.Repository -Mode Tag
        Assert-Equal 33 $result.ExitCode $result.Output
        Assert-True ($result.Output -match 'packages/client/package\.json version') 'refusal must name the client package version mismatch'
        Assert-Equal '' (Invoke-TestGit -Repository $fixture.Repository -Arguments @('tag', '--list'))
    } finally { Remove-ReleaseFixture $fixture }
}

Write-TestSummary
