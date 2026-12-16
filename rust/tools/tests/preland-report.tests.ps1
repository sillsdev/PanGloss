<#
  .DESCRIPTION
  Covers #1346: a failing `pg.ps1 -Mode preland` with redirected output names the failed check in that output. The outer
  run passes the inner `stile run` output through, saves the full report (bounded, no environment, secrets masked) and
  ends with one line naming the exit code's meaning, the failed checks and the report path. Also covers the motif_contract
  step that preland now runs when pg-cli or pg-service changed.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"
. "$PSScriptRoot\..\_preland-report.ps1"

$work = New-TestTempDir
# Run inside preland, these tests inherit PANGLOSS_ADMITTED=1 from the wrapper; the stub pg.ps1 runs must behave as an outer process.
$env:PANGLOSS_ADMITTED = $null
$summary = @(
    '===== preland summary =====',
    '  PASS     fmt              0.4s  ',
    '  FAIL     focused-tests   12.0s  changed crates: pg-cli; exit 101',
    '  TIMEOUT  source-guards    1.0s  waited for a slot',
    '  SKIPPED  conformance      0.0s  no changed path',
    'preland: 4 check(s), 1 failed, 1 timed out, 1 skipped, 14s wall')

Test-Case 'the stile run wrapper passes the inner output through and keeps it, and still returns the exit code' {
    $cap = [System.Collections.Generic.List[string]]::new()
    $runner = { param($StileArgs) 'inner line one'; 'FAIL focused-tests'; [int]42 }
    $shown = & { $code = Invoke-PgUnderStileRun -Bound @{ Mode = 'preland' } -Mode preland -Runner $runner -Capture $cap; "code=$code" } 6>&1 | ForEach-Object { "$_" }
    Assert-True ($shown -contains 'inner line one') 'inner line reaches the caller output'
    Assert-True ($shown -contains 'FAIL focused-tests') 'failed check reaches the caller output'
    Assert-True ($shown -contains 'code=42') 'exit code returned'
    Assert-Equal 2 $cap.Count
}

Test-Case 'the exit codes have a meaning and the failed checks are read from the summary rows' {
    Assert-True ((Get-PrelandExitMeaning -ExitCode 42) -match 'FAILED') '42'
    Assert-True ((Get-PrelandExitMeaning -ExitCode 43) -match 'TIMED OUT') '43'
    Assert-True ((Get-PrelandExitMeaning -ExitCode 7) -match 'before preland reported') 'other'
    Assert-Equal 'focused-tests,source-guards (timed out)' ((Get-PrelandFailedChecks -Lines (@('  FAIL  a tool test case', '        detail') + $summary)) -join ',')
    $final = Get-PrelandFinalLine -ExitCode 42 -Lines $summary -ReportPath '/x/r.log'
    Assert-True ($final -match 'exit 42' -and $final -match 'focused-tests' -and $final -match '/x/r\.log') 'final line names all three'
}

Test-Case 'the saved report is bounded, has no environment, and masks secrets' {
    $dir = Join-Path $work 'reports'
    $env:PRELAND_REPORT_TEST_SECRET = 'do-not-leak-me'
    try {
        $lines = $summary + @('GITHUB_TOKEN=abc123secretvalue', 'push with ghp_abcdefghijklmnopqrstuvwxyz0123456789 done')
        1..23 | ForEach-Object { $p = Save-PrelandReport -Lines $lines -ExitCode 42 -Head ('a' * 40) -Dir $dir; Start-Sleep -Milliseconds 5 }
        $text = Get-Content -Raw -LiteralPath $p
        Assert-True ($text -match 'focused-tests') 'check name saved'
        Assert-True ($text -notmatch 'abc123secretvalue|ghp_abcdef|do-not-leak-me') 'no secret or environment value'
        Assert-Equal 20 @(Get-ChildItem $dir -Filter 'preland-*.log').Count
        Assert-True (Test-Path (Join-Path $dir 'latest.log')) 'latest.log'
    } finally { $env:PRELAND_REPORT_TEST_SECRET = $null }
}

# PATH without stile (as in CI), keeping git and everything else; a tool that lived beside stile is linked in.
function Get-PathWithoutStile {
    param([string]$ShimDir)
    $sep = [IO.Path]::PathSeparator
    $dirs = @($env:PATH -split [regex]::Escape($sep) | Where-Object { $_ })
    $keep = @($dirs | Where-Object { $d = $_; -not (@('stile', 'stile.exe', 'stile.cmd', 'stile.bat') | Where-Object { Test-Path -LiteralPath (Join-Path $d $_) }) })
    $lost = @($dirs | Where-Object { $d = $_; $keep -notcontains $d })
    New-Item -ItemType Directory -Force -Path $ShimDir | Out-Null
    foreach ($d in $lost) {
        foreach ($tool in 'git', 'git.exe', 'pwsh', 'pwsh.exe', 'bash') {
            $src = Join-Path $d $tool
            if ((Test-Path -LiteralPath $src) -and $IsLinux) { & ln -sf $src (Join-Path $ShimDir $tool) }
        }
    }
    return (@($keep) + @($ShimDir)) -join $sep
}

# A copy of the tool scripts with a stub preland that fails one named check; pg.ps1 runs it as it runs the real one.
function New-StubTools {
    param([string]$Root, [int]$Code)
    # A repo of its own: pg.ps1 refuses a script and cwd that belong to different worktrees.
    New-Item -ItemType Directory -Force -Path (Join-Path $Root 'rust/tools') | Out-Null
    & git -C $Root init -q 2>&1 | Out-Null
    $Root = Join-Path $Root 'rust/tools'
    Copy-Item (Join-Path $PSScriptRoot '..\pg.ps1'), (Join-Path $PSScriptRoot '..\_*.ps1') -Destination $Root
    $stub = "Write-Host '[preland] stub run'`n" + (($summary | ForEach-Object { "Write-Host '$_'" }) -join "`n") + "`nexit $Code`n"
    Set-Content -LiteralPath (Join-Path $Root 'preland.ps1') -Value $stub
}

Test-Case 'a failing preland redirected to a file names the failed check, the exit meaning and the saved report' {
    $tools = Join-Path $work 'stubtools'
    New-StubTools -Root $tools -Code 42
    # Fresh repo so the stub copy sits in a worktree of its own and the receipt store is off.
    $reports = Join-Path $work 'e2e-reports'
    $out = Join-Path $work 'redirected.txt'
    $noStile = Get-PathWithoutStile -ShimDir (Join-Path $work 'nostile')
    $env:PANGLOSS_PRELAND_REPORTS = $reports
    $env:PANGLOSS_PRELAND_RECEIPTS = 'off'
    $oldPath = $env:PATH
    try {
        $env:PATH = $noStile
        Push-Location $tools
        & (Join-Path $PSHOME $(if ($IsWindows) { 'pwsh.exe' } else { 'pwsh' })) -NoProfile -File (Join-Path $tools 'rust/tools/pg.ps1') -Mode preland > $out 2>&1
        $code = $LASTEXITCODE
    } finally { Pop-Location; $env:PATH = $oldPath; $env:PANGLOSS_PRELAND_REPORTS = $null; $env:PANGLOSS_PRELAND_RECEIPTS = $null }
    $text = Get-Content -LiteralPath $out
    Assert-Equal 42 $code 'exit code kept'
    Assert-True (@($text | Where-Object { $_ -match 'FAIL\s+focused-tests' }).Count -gt 0) "check name in the redirected file: $($text -join ' | ')"
    $last = @($text | Where-Object { $_.Trim() })[-1]
    Assert-True ($last -match 'exit 42' -and $last -match 'focused-tests' -and $last -match 'preland-reports|e2e-reports') "last line: $last"
    Assert-True (Test-Path (Join-Path $reports 'latest.log')) 'report saved'
}

Test-Case 'a failing preland under a stile run wrapper still shows the inner report in the redirected file' -LinuxOnly 'the stub stile is a shell script' {
    $tools = Join-Path $work 'stubtools2'
    New-StubTools -Root $tools -Code 43
    $bin = Join-Path $work 'stilebin'
    New-Item -ItemType Directory -Force -Path $bin | Out-Null
    # Like the real stile run when its own output is a file: the child's output goes out on stdout, then the exit code is the child's.
    Set-Content -LiteralPath (Join-Path $bin 'stile') -Value "#!/bin/sh`nwhile [ `"`$1`" != -- ]; do shift; done; shift; exec `"`$@`"`n"
    & chmod +x (Join-Path $bin 'stile')
    $out = Join-Path $work 'redirected2.txt'
    $env:PANGLOSS_PRELAND_REPORTS = Join-Path $work 'e2e-reports2'
    $env:PANGLOSS_PRELAND_RECEIPTS = 'off'
    $oldPath = $env:PATH
    try {
        $env:PATH = "$bin$([IO.Path]::PathSeparator)$oldPath"
        Push-Location $tools
        & pwsh -NoProfile -File (Join-Path $tools 'rust/tools/pg.ps1') -Mode preland > $out 2>&1
        $code = $LASTEXITCODE
    } finally { Pop-Location; $env:PATH = $oldPath; $env:PANGLOSS_PRELAND_REPORTS = $null; $env:PANGLOSS_PRELAND_RECEIPTS = $null }
    $text = Get-Content -LiteralPath $out
    Assert-Equal 43 $code 'timeout exit kept'
    Assert-True (@($text | Where-Object { $_ -match 'TIMEOUT\s+source-guards' }).Count -gt 0) "inner report in the file: $($text -join ' | ')"
    Assert-True ((@($text | Where-Object { $_.Trim() })[-1]) -match 'exit 43.*TIMED OUT') 'last line from the outer process'
}

Test-Case 'pruning keeps the 20 newest reports by write time, whatever their names sort like' {
    $dir = Join-Path $work 'prune-reports'
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    # Old files get names that sort last; recent files get names that sort first.
    foreach ($i in 1..5) { $f = Join-Path $dir "preland-zzzzzzzz-old$i.log"; Set-Content -LiteralPath $f -Value 'old'; (Get-Item -LiteralPath $f).LastWriteTime = [DateTime]::Now.AddDays(-10 - $i) }
    foreach ($i in 1..20) { $f = Join-Path $dir ("preland-aaaaaaaa-new{0:d2}.log" -f $i); Set-Content -LiteralPath $f -Value 'new'; (Get-Item -LiteralPath $f).LastWriteTime = [DateTime]::Now.AddMinutes(-$i) }
    $path = Save-PrelandReport -Lines @('x') -ExitCode 0 -Head 'abcdef0123456789' -Dir $dir
    $left = @(Get-ChildItem -LiteralPath $dir -Filter 'preland-*.log')
    Assert-Equal 20 $left.Count 'pruned to 20'
    Assert-Equal 0 @($left | Where-Object { $_.Name -like 'preland-zzzzzzzz-*' }).Count 'the old files are the ones removed'
    Assert-True (Test-Path -LiteralPath $path) 'the new report is kept'
}

Write-TestSummary
