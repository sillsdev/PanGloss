<#
  .DESCRIPTION
  preland's tool-test job: one capped test temp root in RAM, an environment given per child, and its verdict.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\preland.ps1"

function New-ToolScript([string]$Dir, [string]$Name, [string]$Body) {
    $path = Join-Path $Dir "$Name.tests.ps1"
    [IO.File]::WriteAllText($path, "$Body`n'1 test(s), 0 failed, 0 skipped'`n")
    return Get-Item -LiteralPath $path
}

# The environment the cases change; each restores it.
$saved = @{}
foreach ($name in 'PANGLOSS_TEST_TMP_CAP_MB', 'PANGLOSS_TEST_TMP_WAIT_SECONDS', 'PANGLOSS_RUN_TMP', 'PG_KEEP_TEST_TEMP', 'CI') { $saved[$name] = [Environment]::GetEnvironmentVariable($name); [Environment]::SetEnvironmentVariable($name, $null) }

Test-Case 'a child gets the cache home only with the root in RAM, with the real checker store and sccache cache' {
    $ram = @(Get-PrelandToolTestEnvironment -Root '/dev/shm/r' -InRam $true -CacheHome '/h/.cache' -HygieneStore '' -SccacheDir '')
    Assert-Equal 'TMPDIR=/dev/shm/r XDG_CACHE_HOME=/dev/shm/r/cache PANGLOSS_HYGIENE_STORE=/h/.cache/pangloss/comment-hygiene SCCACHE_DIR=/h/.cache/sccache' ($ram -join ' ')
    $set = @(Get-PrelandToolTestEnvironment -Root '/dev/shm/r' -InRam $true -CacheHome '/h/.cache' -HygieneStore '/s' -SccacheDir '/c')
    Assert-True ($set -contains 'PANGLOSS_HYGIENE_STORE=/s' -and $set -contains 'SCCACHE_DIR=/c') 'what is already set is kept'
    Assert-Equal 'TMPDIR=/tmp/r' (@(Get-PrelandToolTestEnvironment -Root '/tmp/r' -InRam $false) -join ' ') 'disk root: temp only'
    Assert-Equal 0 @(Get-PrelandToolTestEnvironment -Root $null -InRam $false).Count 'no root, nothing'
}

Test-Case 'the comment checker is prepared before the scripts start, only where the crate exists' -LinuxOnly 'starts env' {
    $dir = New-TestTempDir
    $file = New-ToolScript $dir 'quick' ''
    $script:asked = 0
    $run = Complete-PrelandToolTests (Start-PrelandToolTests -Files $file -RustRoot $dir -ResolveChecker { $script:asked++ })
    Assert-Equal 0 $script:asked 'no crate'
    New-Item -ItemType Directory -Force -Path (Join-Path $dir 'crates/pg-comment-hygiene') | Out-Null
    $run = Complete-PrelandToolTests (Start-PrelandToolTests -Files $file -RustRoot $dir -ResolveChecker { $script:asked++ })
    Assert-Equal 1 $script:asked 'crate present'
}

Test-Case 'each script runs with its temp and cache in the run root, this process keeps its own, and the root is removed' -LinuxOnly 'tmpfs and env' {
    $dir = New-TestTempDir
    $before = [Environment]::GetEnvironmentVariable('TMPDIR')
    $body = '"T=$env:TMPDIR"; "X=$env:XDG_CACHE_HOME"; [IO.File]::WriteAllText("' + $dir + '/started", ""); foreach ($i in 1..600) { if (Test-Path "' + $dir + '/seen") { break }; Start-Sleep -Milliseconds 50 }'
    $files = @((New-ToolScript $dir 'one' $body), (New-ToolScript $dir 'two' $body))
    $started = Start-PrelandToolTests -Files $files
    foreach ($i in 1..600) { if (Test-Path -LiteralPath "$dir/started") { break }; Start-Sleep -Milliseconds 50 }
    # What a cargo step starting now would inherit.
    $sibling = "$(& sh -c 'printf %s "$TMPDIR"')"
    [IO.File]::WriteAllText("$dir/seen", '')
    $run = Complete-PrelandToolTests $started
    Assert-Equal "$before" $sibling 'a child of this process keeps the original TMPDIR'
    Assert-Equal 2 $run.Results.Count 'both reported'
    foreach ($result in $run.Results) {
        Assert-True ($result.Output -match '(?m)^T=(/\S*pg-run-\S+)') "temp in the run root: $($result.Output)"
        $root = $Matches[1]
        Assert-True ($result.Output -match "(?m)^X=$([regex]::Escape($root))/cache") 'cache home inside it'
    }
    Assert-False (Test-Path -LiteralPath $root) 'the root is gone'
    Assert-Equal 'PASS' (Get-PrelandToolVerdict -Run $run -Expected 2).Status
}

Test-Case 'a tool pass that passes the cap is stopped and FAILs' -LinuxOnly 'needs a tmpfs' {
    $dir = New-TestTempDir
    $file = New-ToolScript $dir 'big' '[IO.File]::WriteAllBytes("$env:TMPDIR/big", [byte[]]::new(3MB)); Start-Sleep -Seconds 60'
    $run = Complete-PrelandToolTests (Start-PrelandToolTests -Files $file -Cap 1MB)
    Assert-True ($run.CapProblem -like '*over the 1.0 MB cap*') "cap: $($run.CapProblem)"
    Assert-True ($run.Results[0].Seconds -lt 50) 'the script was stopped'
    $verdict = Get-PrelandToolVerdict -Run $run -Expected 1
    Assert-Equal 'FAIL' $verdict.Status
    Assert-True ($verdict.Detail -like '*cap*big.tests.ps1*') $verdict.Detail
}

Test-Case 'with no RAM for the root nothing runs and the row is KILLED' -LinuxOnly 'needs a tmpfs' {
    $env:PANGLOSS_TEST_TMP_WAIT_SECONDS = '1'
    try {
        $dir = New-TestTempDir
        $file = New-ToolScript $dir 'never' ('[IO.File]::WriteAllText("' + $dir + '/ran", "")')
        $run = Complete-PrelandToolTests (Start-PrelandToolTests -Files $file -Cap 1PB)
        $verdict = Get-PrelandToolVerdict -Run $run -Expected 1
        Assert-Equal 'KILLED' $verdict.Status
        Assert-True ($verdict.Detail -like 'not enough RAM*') $verdict.Detail
        Assert-False (Test-Path -LiteralPath "$dir/ran") 'no script ran'
    } finally { $env:PANGLOSS_TEST_TMP_WAIT_SECONDS = $null }
}

Test-Case 'the row follows the scripts when the temp root had room' {
    $ok = [PSCustomObject]@{ File = 'a'; ExitCode = 0; Seconds = 1; Written = 0 }
    $bad = [PSCustomObject]@{ File = 'b'; ExitCode = 1; Seconds = 1; Written = 0 }
    $killed = [PSCustomObject]@{ File = 'c'; ExitCode = 137; Seconds = 1; Written = 0 }
    function Run($results) { [PSCustomObject]@{ Results = $results; CapProblem = $null; RamProblem = $null; Measured = $true } }
    Assert-Equal 'FAIL' (Get-PrelandToolVerdict -Run (Run @($ok, $bad)) -Expected 2).Status
    Assert-Equal 'KILLED' (Get-PrelandToolVerdict -Run (Run @($ok, $killed)) -Expected 2).Status
    Assert-Equal 'FAIL' (Get-PrelandToolVerdict -Run (Run @($ok)) -Expected 2).Status 'one did not report'
    $heavy = [PSCustomObject]@{ File = 'release-x.tests.ps1'; ExitCode = 0; Seconds = 1; Written = 6MB }
    Assert-Equal 'PASS' (Get-PrelandToolVerdict -Run (Run @($ok, $heavy)) -Expected 2).Status 'release scripts have their own limit'
    Assert-Equal 'FAIL' (Get-PrelandToolVerdict -Run (Run @($ok, $heavy)) -Expected 2 -ReleaseWriteLimit 5MB).Status
    $silent = [PSCustomObject]@{ File = 'd'; ExitCode = 0; Seconds = 1; Written = $null }
    Assert-Equal 'FAIL' (Get-PrelandToolVerdict -Run (Run @($silent)) -Expected 1).Status 'not measured'
}

# End to end: real scripts, real runner, real disk. 128 KiB against a 64 KiB limit is all it takes.
$diskDir = Join-Path $PSScriptRoot "../../target/write-limit-$PID"
$noDisk = if (-not $IsLinux) { 'Linux-only: needs /proc io' }
elseif (-not (Test-Path -LiteralPath '/proc/self/io')) { 'this kernel has no /proc/<pid>/io' }
else {
    New-Item -ItemType Directory -Force -Path $diskDir | Out-Null
    $type = "$(& stat -f -c %T $diskDir)"
    if ($type -in @('tmpfs', 'ramfs')) { "the folder meant to be on disk is $type" }
}
$plant = '$s = [IO.File]::Create((Join-Path {0} "planted")); $s.Write([byte[]]::new(128KB)); $s.Flush($true); $s.Dispose()'

Test-Case 'a script that writes to a real disk folder fails the tool step and is named' -Skip $noDisk {
    $dir = New-TestTempDir
    $files = @((New-ToolScript $dir 'quiet' ''), (New-ToolScript $dir 'disk-writer' ($plant -f "'$diskDir'")))
    $run = Complete-PrelandToolTests (Start-PrelandToolTests -Files $files)
    $verdict = Get-PrelandToolVerdict -Run $run -Expected 2 -WriteLimit 64KB
    Assert-Equal 'FAIL' $verdict.Status "$($run.Results.Output)"
    Assert-True ($verdict.Detail -match 'over the .* limit; largest: disk-writer\.tests\.ps1 ') $verdict.Detail
}

Test-Case 'the same bytes written under TMPDIR pass' -Skip $noDisk {
    $dir = New-TestTempDir
    $run = Complete-PrelandToolTests (Start-PrelandToolTests -Files (New-ToolScript $dir 'temp-writer' ($plant -f '$env:TMPDIR')))
    $verdict = Get-PrelandToolVerdict -Run $run -Expected 1 -WriteLimit 64KB
    Assert-True $run.Measured 'measured'
    Assert-Equal 'PASS' $verdict.Status "$($verdict.Detail) $($run.Results.Output)"
}

Test-Case 'a driver-like child that writes to disk is a problem, and one that writes to its temp folder is not' -Skip $noDisk {
    $disk = Invoke-PrelandInTestTempRoot -FilePath 'sh' -ArgumentList @('-c', "head -c 131072 /dev/zero > '$diskDir/child'") -WriteLimit 64KB
    Assert-True ($disk.Problem -like 'sh and its children sent *over the * limit*') "problem: $($disk.Problem)"
    $temp = Invoke-PrelandInTestTempRoot -FilePath 'sh' -ArgumentList @('-c', 'head -c 131072 /dev/zero > "$TMPDIR/child"') -WriteLimit 64KB
    Assert-Equal '' "$($temp.Problem)"
}

if (Test-Path -LiteralPath $diskDir) { Remove-Item -LiteralPath $diskDir -Recurse -Force }
foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
Write-TestSummary
