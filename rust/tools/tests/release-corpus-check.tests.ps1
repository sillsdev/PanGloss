. "$PSScriptRoot\_release-fixture.ps1"

# Fake binaries answer `batch --out X ... grammar words`; the word diffword gets an extra reading after.

$checkScript = Join-Path $PSScriptRoot '..\release-corpus-check.ps1'

function New-FakePangloss([string]$Dir, [string]$Name, [string]$Extra) {
    $path = Join-Path $Dir $Name
    $body = @"
`$out = `$args[(`$args.IndexOf('--out')) + 1]
`$words = Get-Content -LiteralPath `$args[-1]
`$i = 0
`$rows = foreach (`$w in `$words) { `$i++; "`$i`t`$w`t1`tok`t" + `$(if (`$w -eq 'diffword' -and '$Extra') { 'r1;$Extra' } else { 'r1' }) }
Set-Content -LiteralPath `$out -Value `$rows
exit 0
"@
    Set-Content -LiteralPath $path -Value $body
    return $path
}

function New-LaneFixture([switch]$Private) {
    $root = New-TestTempDir 'pg-corpus-check'
    $corpus = Join-Path $root 'corpus.tsv'
    Set-Content -LiteralPath $corpus -Value (@("diffword`t5") + (1..30 | ForEach-Object { "w$_`t$_" }))
    Set-Content -LiteralPath (Join-Path $root 'grammar.xml') -Value '<x/>'
    $cfg = Join-Path $root 'lanes.toml'
    $lane = if ($Private) { "[lane.priv]`nwork_dir = `"$root/work`"" } else { "[lane.pub]`npublic = true`nwords = `"$root/pub.words.txt`"" }
    Set-Content -LiteralPath $cfg -Value "$lane`ngrammar = `"$root/grammar.xml`"`ncorpus = `"$corpus`"`ncount = 10`ninclude = `"$root/inc.txt`"`n"
    Set-Content -LiteralPath (Join-Path $root 'inc.txt') -Value @('diffword', 'not-in-corpus')
    return [PSCustomObject]@{ Root = $root; Config = $cfg; Before = (New-FakePangloss $root 'before.ps1' ''); After = (New-FakePangloss $root 'after.ps1' 'r2') }
}

function Invoke-Check($Fx, [string[]]$More = @()) {
    $out = & $pwsh -NoProfile -NonInteractive -File $checkScript -Config $Fx.Config -Before $Fx.Before -After $Fx.After -OutDir (Join-Path $Fx.Root 'out') @More 2>&1 | ForEach-Object { "$_" }
    return [PSCustomObject]@{ ExitCode = $LASTEXITCODE; Output = $out -join "`n" }
}

Test-Case 'no lane config is skipped with exit 0' {
    $out = & $pwsh -NoProfile -File $checkScript -Config (Join-Path ([IO.Path]::GetTempPath()) 'no-such-lane-config.toml') 2>&1 | ForEach-Object { "$_" }
    Assert-Equal 0 $LASTEXITCODE
    Assert-True ($out -join "`n" -match 'skipped: no lane config')
}

Test-Case 'an undeclared gained reading fails and a public lane names the word' {
    $fx = New-LaneFixture
    try {
        $r = Invoke-Check $fx
        Assert-Equal 1 $r.ExitCode $r.Output
        Assert-True ($r.Output -match 'diffword\s+-0 \+1') $r.Output
        Assert-True ($r.Output -match '10 words') 'sample is the configured count'
        Assert-True ((Get-Content (Join-Path $fx.Root 'pub.words.txt')) -contains 'diffword') 'include words are in the sample'
        Assert-False ((Get-Content (Join-Path $fx.Root 'pub.words.txt')) -contains 'not-in-corpus') 'include words absent from the corpus stay out'
    } finally { Remove-Item -LiteralPath $fx.Root -Recurse -Force -ErrorAction SilentlyContinue }
}

Test-Case 'a declared difference passes' {
    $fx = New-LaneFixture
    try {
        $decl = Join-Path $fx.Root 'declared.tsv'
        Set-Content -LiteralPath $decl -Value @('# why', "pub`tdiffword")
        $r = Invoke-Check $fx @('-Declared', $decl)
        Assert-Equal 0 $r.ExitCode $r.Output
        Assert-True ($r.Output -match '1 declared, 0 undeclared') $r.Output
    } finally { Remove-Item -LiteralPath $fx.Root -Recurse -Force -ErrorAction SilentlyContinue }
}

Test-Case 'identical binaries pass' {
    $fx = New-LaneFixture
    try {
        $fx.After = $fx.Before
        $r = Invoke-Check $fx
        Assert-Equal 0 $r.ExitCode $r.Output
    } finally { Remove-Item -LiteralPath $fx.Root -Recurse -Force -ErrorAction SilentlyContinue }
}

Test-Case 'a private lane prints counts only and leaves no run files' {
    $fx = New-LaneFixture -Private
    try {
        $r = Invoke-Check $fx
        Assert-Equal 1 $r.ExitCode $r.Output
        Assert-False ($r.Output -match 'diffword') $r.Output
        Assert-True ($r.Output -match '1 undeclared') $r.Output
        Assert-False (Test-Path (Join-Path $fx.Root 'work/release-corpus-run')) 'run files are deleted'
        Assert-False (Test-Path (Join-Path $fx.Root 'out')) 'nothing in the shared out dir'
    } finally { Remove-Item -LiteralPath $fx.Root -Recurse -Force -ErrorAction SilentlyContinue }
}

Test-Case 'a private lane without work_dir is refused' {
    $fx = New-LaneFixture
    try {
        (Get-Content $fx.Config -Raw) -replace 'public = true', '' | Set-Content $fx.Config
        $r = Invoke-Check $fx
        Assert-Equal 2 $r.ExitCode $r.Output
    } finally { Remove-Item -LiteralPath $fx.Root -Recurse -Force -ErrorAction SilentlyContinue }
}

Test-Case 'release.ps1 -Prepare stops with exit 36 on an undeclared difference and skips without a config' {
    $fixture = New-ReleaseFixture -ChangelogText "# Changelog`n`n## 0.6.2`n`nEarlier release`n" -Fragments @{ 'a.md' = "- A (#1)`n" }
    $fx = New-LaneFixture
    try {
        Copy-Item (Join-Path $PSScriptRoot '..\release-corpus-check.ps1') (Join-Path $fixture.Repository 'rust\tools\release-corpus-check.ps1')
        Copy-Item (Join-Path $PSScriptRoot '..\_common.ps1') (Join-Path $fixture.Repository 'rust\tools\_common.ps1')
        Copy-Item (Join-Path $PSScriptRoot '..\parse_compare.py') (Join-Path $fixture.Repository 'rust\tools\parse_compare.py')
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('add', '-A') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('commit', '-m', 'tools') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('push', 'origin', 'main') | Out-Null
        $skip = Invoke-ReleaseScript -Repository $fixture.Repository
        Assert-Equal 0 $skip.ExitCode $skip.Output
        Assert-True ($skip.Output -match 'lane-corpus check skipped: no lane config') $skip.Output
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('switch', 'main') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('branch', '-D', 'release/v0.7.0') | Out-Null
        $fail = Invoke-ReleaseScript -Repository $fixture.Repository -LaneConfig $fx.Config -ExtraArgs @('-LaneBefore', $fx.Before, '-LaneAfter', $fx.After)
        Assert-Equal 36 $fail.ExitCode $fail.Output
    } finally { Remove-ReleaseFixture $fixture; Remove-Item -LiteralPath $fx.Root -Recurse -Force -ErrorAction SilentlyContinue }
}

Test-Case 'parse_compare does not count a word nobody parsed as identical' {
    $dir = New-TestTempDir 'not-compared'
    $compare = Join-Path $PSScriptRoot '..\parse_compare.py'
    $python = if ($IsWindows) { 'python' } else { 'python3' }
    $tsv = Join-Path $dir 'a.tsv'
    Set-Content -LiteralPath $tsv -Value @("0`ta`t1`tok`tr1", "1`tb`t0`tSCREENED`t-", "2`tc`t0`tNOTPARSED`t-")
    $diff = Join-Path $dir 'diff.tsv'
    $text = & $python -I $compare $tsv $tsv --diff-out $diff | Out-String
    Assert-Equal 0 $LASTEXITCODE $text
    Assert-True ($text -match 'not compared: 2\b') $text
    Assert-True ($text -match 'PARSE-EXACT\s+1\s+\(100\.0%\)') $text
    Set-Content -LiteralPath $tsv -Value "0`ta`t0`tNOTPARSED`t-"
    $text = & $python -I $compare $tsv $tsv | Out-String
    Assert-Equal 1 $LASTEXITCODE $text
    Assert-True ($text -match 'PARSE-EXACT\s+0\b') $text
}

Write-TestSummary
