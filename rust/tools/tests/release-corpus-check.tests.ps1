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

Test-Case 'Remove-OldReleaseBinaries keeps active tag plus newest five other versions' {
    $releaseScript = Join-Path $PSScriptRoot '..\release.ps1'
    $tokens = $null; $errors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile($releaseScript, [ref]$tokens, [ref]$errors)
    Assert-Equal 0 $errors.Count
    $fn = $ast.Find({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Remove-OldReleaseBinaries' }, $true)
    Assert-True ($null -ne $fn) 'Remove-OldReleaseBinaries must exist in release.ps1'
    . ([scriptblock]::Create($fn.Extent.Text))

    $cacheRoot = New-TestTempDir 'pg-prune-unit'
    try {
        $seeded = @('v0.1.0', 'v0.2.0', 'v0.7.0', 'v0.8.0', 'v0.9.0', 'v0.9.1', 'v0.9.2', 'v0.10.0')
        foreach ($d in ($seeded + @('notes'))) { New-Item -ItemType Directory -Force -Path (Join-Path $cacheRoot $d) | Out-Null }
        Remove-OldReleaseBinaries -CacheRoot $cacheRoot -KeepTag 'v0.10.0' -Keep 5
        $remaining = @((Get-ChildItem -LiteralPath $cacheRoot -Directory).Name | Sort-Object)
        Assert-Equal 'notes,v0.10.0,v0.7.0,v0.8.0,v0.9.0,v0.9.1,v0.9.2' ($remaining -join ',')

        # When KeepTag is older than the newest five, it is kept in addition to those five.
        $cacheRoot2 = New-TestTempDir 'pg-prune-old-active'
        foreach ($d in (@('v0.1.0', 'v0.2.0', 'v0.7.0', 'v0.8.0', 'v0.9.0', 'v0.9.1', 'v0.9.2', 'notes'))) {
            New-Item -ItemType Directory -Force -Path (Join-Path $cacheRoot2 $d) | Out-Null
        }
        Remove-OldReleaseBinaries -CacheRoot $cacheRoot2 -KeepTag 'v0.1.0' -Keep 5
        $remaining2 = @((Get-ChildItem -LiteralPath $cacheRoot2 -Directory).Name | Sort-Object)
        Assert-Equal 'notes,v0.1.0,v0.7.0,v0.8.0,v0.9.0,v0.9.1,v0.9.2' ($remaining2 -join ',')
    } finally {
        Remove-Item -LiteralPath $cacheRoot -Recurse -Force -ErrorAction SilentlyContinue
        if ($cacheRoot2) { Remove-Item -LiteralPath $cacheRoot2 -Recurse -Force -ErrorAction SilentlyContinue }
    }
}

Test-Case 'release.ps1 leaves cached release binaries intact when gh download fails' {
    $fixture = New-ReleaseFixture -ChangelogText "# Changelog`n`n## 0.6.2`n`nEarlier release`n" -Fragments @{ 'a.md' = "- A (#1)`n" }
    $fx = New-LaneFixture
    $fx.After = $fx.Before
    $cacheRoot = New-TestTempDir 'pg-release-bin-fail'
    $priorCache = $env:PANGLOSS_RELEASE_BIN_CACHE
    try {
        Copy-Item (Join-Path $PSScriptRoot '..\release-corpus-check.ps1') (Join-Path $fixture.Repository 'rust\tools\release-corpus-check.ps1')
        Copy-Item (Join-Path $PSScriptRoot '..\_common.ps1') (Join-Path $fixture.Repository 'rust\tools\_common.ps1')
        Copy-Item (Join-Path $PSScriptRoot '..\parse_compare.py') (Join-Path $fixture.Repository 'rust\tools\parse_compare.py')
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('add', '-A') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('commit', '-m', 'tools') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('push', 'origin', 'main') | Out-Null

        $seeded = @('v0.1.0', 'v0.2.0', 'v0.7.0', 'v0.8.0', 'v0.9.0', 'v0.9.1', 'v0.9.2')
        foreach ($dir in ($seeded + @('notes'))) {
            New-Item -ItemType Directory -Force -Path (Join-Path $cacheRoot $dir) | Out-Null
        }

        $ghMock = Join-Path $fx.Root 'gh-release-fail.ps1'
        $mockBody = @'
if ($args.Count -ge 2 -and $args[0] -eq 'release' -and $args[1] -eq 'view') {
    Write-Output 'v0.10.0'
    exit 0
}
if ($args.Count -ge 2 -and $args[0] -eq 'release' -and $args[1] -eq 'download') {
    [Console]::Error.WriteLine('mock download failure')
    exit 1
}
exit 0
'@
        [System.IO.File]::WriteAllText($ghMock, $mockBody, [System.Text.UTF8Encoding]::new($false))
        $env:PANGLOSS_RELEASE_BIN_CACHE = $cacheRoot
        $fail = Invoke-ReleaseScript -Repository $fixture.Repository -Gh $ghMock -LaneConfig $fx.Config -ExtraArgs @('-LaneAfter', $fx.After)
        Assert-Equal 36 $fail.ExitCode $fail.Output
        $afterFail = @((Get-ChildItem -LiteralPath $cacheRoot -Directory).Name | Sort-Object)
        $expectedFail = @($seeded + @('notes') | Sort-Object)
        Assert-Equal ($expectedFail -join ',') ($afterFail -join ',') $fail.Output
    } finally {
        $env:PANGLOSS_RELEASE_BIN_CACHE = $priorCache
        Remove-ReleaseFixture $fixture
        Remove-Item -LiteralPath $fx.Root -Recurse -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $cacheRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'release.ps1 prunes cached release binaries after downloading on POSIX' -LinuxOnly 'mock gh writes a POSIX sh shim as the downloaded binary' {
    $fixture = New-ReleaseFixture -ChangelogText "# Changelog`n`n## 0.6.2`n`nEarlier release`n" -Fragments @{ 'a.md' = "- A (#1)`n" }
    $fx = New-LaneFixture
    $fx.After = $fx.Before
    $cacheRoot = New-TestTempDir 'pg-release-bin-cache'
    $priorCache = $env:PANGLOSS_RELEASE_BIN_CACHE
    try {
        Copy-Item (Join-Path $PSScriptRoot '..\release-corpus-check.ps1') (Join-Path $fixture.Repository 'rust\tools\release-corpus-check.ps1')
        Copy-Item (Join-Path $PSScriptRoot '..\_common.ps1') (Join-Path $fixture.Repository 'rust\tools\_common.ps1')
        Copy-Item (Join-Path $PSScriptRoot '..\parse_compare.py') (Join-Path $fixture.Repository 'rust\tools\parse_compare.py')
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('add', '-A') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('commit', '-m', 'tools') | Out-Null
        Invoke-TestGit -Repository $fixture.Repository -Arguments @('push', 'origin', 'main') | Out-Null

        $seeded = @('v0.1.0', 'v0.2.0', 'v0.7.0', 'v0.8.0', 'v0.9.0', 'v0.9.1', 'v0.9.2')
        foreach ($dir in ($seeded + @('notes'))) {
            New-Item -ItemType Directory -Force -Path (Join-Path $cacheRoot $dir) | Out-Null
        }

        $ghMock = Join-Path $fx.Root 'gh-release-mock.ps1'
        $mockBody = @'
if ($args.Count -ge 2 -and $args[0] -eq 'release' -and $args[1] -eq 'view') {
    Write-Output 'v0.10.0'
    exit 0
}
if ($args.Count -ge 2 -and $args[0] -eq 'release' -and $args[1] -eq 'download') {
    $asset = $args[($args.IndexOf('-p')) + 1]
    $dest = $args[($args.IndexOf('-D')) + 1]
    New-Item -ItemType Directory -Force -Path $dest | Out-Null
    $bin = Join-Path $dest $asset
    $fake = (@(
        '#!/usr/bin/env sh'
        'out=""'
        'last=""'
        'prev=""'
        'for a in "$@"; do'
        '  if [ "$prev" = "--out" ]; then out="$a"; fi'
        '  prev="$a"'
        '  last="$a"'
        'done'
        'i=0'
        'while IFS= read -r w || [ -n "$w" ]; do'
        '  i=$((i + 1))'
        '  printf "%s\t%s\t1\tok\tr1\n" "$i" "$w"'
        'done < "$last" > "$out"'
        'exit 0'
    ) -join "`n") + "`n"
    [System.IO.File]::WriteAllText($bin, $fake, [System.Text.UTF8Encoding]::new($false))
    chmod +x $bin
    exit 0
}
exit 0
'@
        [System.IO.File]::WriteAllText($ghMock, $mockBody, [System.Text.UTF8Encoding]::new($false))
        $env:PANGLOSS_RELEASE_BIN_CACHE = $cacheRoot
        $ok = Invoke-ReleaseScript -Repository $fixture.Repository -Gh $ghMock -LaneConfig $fx.Config -ExtraArgs @('-LaneAfter', $fx.After)
        Assert-Equal 0 $ok.ExitCode $ok.Output
        $remaining = @((Get-ChildItem -LiteralPath $cacheRoot -Directory).Name | Sort-Object)
        $expected = @('notes', 'v0.10.0', 'v0.7.0', 'v0.8.0', 'v0.9.0', 'v0.9.1', 'v0.9.2')
        Assert-Equal ($expected -join ',') ($remaining -join ',') $ok.Output
    } finally {
        $env:PANGLOSS_RELEASE_BIN_CACHE = $priorCache
        Remove-ReleaseFixture $fixture
        Remove-Item -LiteralPath $fx.Root -Recurse -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $cacheRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'release-corpus-check probes --describe before passing --max-words all and honors caller --max-words' {
    $fx = New-LaneFixture
    try {
        $logBefore = Join-Path $fx.Root 'before.args'
        $logAfter = Join-Path $fx.Root 'after.args'
        $makeProbeFake = {
            param([string]$Name, [string]$LogFile, [bool]$HasMaxWords)
            $path = Join-Path $fx.Root $Name
            $flags = if ($HasMaxWords) { '[{"name":"--max-words"}]' } else { '[{"name":"--threads"}]' }
            $body = @"
if (`$args.Count -eq 1 -and `$args[0] -eq '--describe') {
    Write-Output '{"commands":[{"name":"batch","flags":$flags}]}'
    exit 0
}
Set-Content -LiteralPath '$LogFile' -Value (`$args -join ' ')
`$out = `$args[(`$args.IndexOf('--out')) + 1]
`$words = Get-Content -LiteralPath `$args[-1]
`$i = 0
`$rows = foreach (`$w in `$words) { `$i++; "`$i`t`$w`t1`tok`tr1" }
Set-Content -LiteralPath `$out -Value `$rows
exit 0
"@
            Set-Content -LiteralPath $path -Value $body
            return $path
        }
        $fx.Before = & $makeProbeFake 'old.ps1' $logBefore $false
        $fx.After = & $makeProbeFake 'new.ps1' $logAfter $true
        $r = Invoke-Check $fx
        Assert-Equal 0 $r.ExitCode $r.Output
        Assert-False ((Get-Content -Raw $logBefore) -match '--max-words') 'legacy binary must not receive --max-words'
        Assert-True ((Get-Content -Raw $logAfter) -match '--max-words all') 'new binary must receive --max-words all'

        # Caller-supplied --max-words suppresses automatic --max-words all.
        $cfgText = Get-Content -Raw $fx.Config
        Set-Content -LiteralPath $fx.Config -Value ($cfgText + "args = `"--max-words 5`"`n")
        $r2 = Invoke-Check $fx
        Assert-Equal 0 $r2.ExitCode $r2.Output
        $afterArgs = Get-Content -Raw $logAfter
        Assert-Equal 1 ([regex]::Matches($afterArgs, '--max-words').Count) "duplicate --max-words: $afterArgs"
    } finally { Remove-Item -LiteralPath $fx.Root -Recurse -Force -ErrorAction SilentlyContinue }
}

Write-TestSummary
