<#
  .DESCRIPTION
  Covers: run-all.ps1: one capped test temp root in RAM, the environment each script gets, its verdict and the
  script names it takes.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\run-all.ps1"

function New-ToolScript([string]$Dir, [string]$Name, [string]$Body) {
    $path = Join-Path $Dir "$Name.tests.ps1"
    [IO.File]::WriteAllText($path, "$Body`n'1 test(s), 0 failed, 0 skipped'`n")
    return Get-Item -LiteralPath $path
}

# The environment the cases change; each restores it.
$saved = @{}
foreach ($name in 'PANGLOSS_TEST_TMP_CAP_MB', 'PANGLOSS_TEST_TMP_WAIT_SECONDS', 'PANGLOSS_RUN_TMP', 'PG_KEEP_TEST_TEMP', 'CI') { $saved[$name] = [Environment]::GetEnvironmentVariable($name); [Environment]::SetEnvironmentVariable($name, $null) }
$noRam = if (-not (Get-PgTmpfsDir)) { 'no tmpfs for a test temp root on this host' }

Test-Case 'a script gets the cache home only with the root in RAM, with the real checker store and sccache cache' {
    function Flat($set) { @($set.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ' ' }
    $ram = Flat (Get-ToolTestEnvironment -Root '/dev/shm/r' -InRam $true -CacheHome '/h/.cache' -HygieneStore '' -SccacheDir '')
    Assert-Equal 'TMPDIR=/dev/shm/r XDG_CACHE_HOME=/dev/shm/r/cache PANGLOSS_HYGIENE_STORE=/h/.cache/pangloss/comment-hygiene' $ram 'no SCCACHE_DIR is invented'
    $set = Get-ToolTestEnvironment -Root '/dev/shm/r' -InRam $true -CacheHome '/h/.cache' -HygieneStore '/s' -SccacheDir '/c'
    Assert-Equal '/s /c' "$($set.PANGLOSS_HYGIENE_STORE) $($set.SCCACHE_DIR)" 'what is already set is kept'
    Assert-Equal 'TMPDIR=/tmp/r' (Flat (Get-ToolTestEnvironment -Root '/tmp/r' -InRam $false)) 'disk root: temp only'
    Assert-Equal 0 (Get-ToolTestEnvironment -Root $null -InRam $false).Count 'no root, nothing'
}

Test-Case 'the comment checker is prepared before the scripts start, only where the crate exists' -LinuxOnly 'starts env' {
    $dir = New-TestTempDir
    $file = New-ToolScript $dir 'quick' ''
    $script:asked = 0
    $run = (Invoke-ToolTests -Files $file -RustRoot $dir -ResolveChecker { $script:asked++ })
    Assert-Equal 0 $script:asked 'no crate'
    New-Item -ItemType Directory -Force -Path (Join-Path $dir 'crates/pg-comment-hygiene') | Out-Null
    $run = (Invoke-ToolTests -Files $file -RustRoot $dir -ResolveChecker { $script:asked++ })
    Assert-Equal 1 $script:asked 'crate present'
}

Test-Case 'each script runs with its temp, cache and state in the run root, this process keeps its own, and the root is removed' -Skip $noRam {
    $dir = New-TestTempDir
    $before = [Environment]::GetEnvironmentVariable('TMPDIR')
    $body = '"T=$env:TMPDIR"; "X=$env:XDG_CACHE_HOME"; "S=$env:PANGLOSS_STATE_ROOT"'
    $run = Invoke-ToolTests -Files @((New-ToolScript $dir 'one' $body), (New-ToolScript $dir 'two' $body))
    Assert-Equal "$before" "$env:TMPDIR" 'this process keeps its TMPDIR'
    Assert-Equal 2 $run.Results.Count 'both reported'
    $states = foreach ($result in $run.Results) {
        Assert-True ($result.Output -match '(?m)^T=(/\S*pg-run-\S+)') "temp in the run root: $($result.Output)"
        $root = $Matches[1]
        Assert-True ($result.Output -match "(?m)^X=$([regex]::Escape($root))/cache") 'cache home inside it'
        Assert-True ($result.Output -match "(?m)^S=$([regex]::Escape($root))/(\S+)") 'state inside it'
        $Matches[1]
    }
    Assert-True ($states[0] -ne $states[1]) 'a state folder of its own'
    Assert-False (Test-Path -LiteralPath $root) 'the root is gone'
    Assert-Equal 0 (Get-ToolTestVerdict -Run $run -Expected 2).ExitCode
}

Test-Case 'a tool pass that passes the cap is stopped and FAILs' -Skip $noRam {
    $dir = New-TestTempDir
    $file = New-ToolScript $dir 'big' '[IO.File]::WriteAllBytes("$env:TMPDIR/big", [byte[]]::new(3MB)); Start-Sleep -Seconds 60'
    $run = (Invoke-ToolTests -Files $file -Cap 1MB)
    Assert-True ($run.CapProblem -like '*over the 1.0 MB cap*') "cap: $($run.CapProblem)"
    Assert-True ($run.Results[0].Seconds -lt 50) 'the script was stopped'
    $verdict = Get-ToolTestVerdict -Run $run -Expected 1
    Assert-Equal 46 $verdict.ExitCode
    Assert-True ($verdict.Detail -like '*cap*big.tests.ps1*') $verdict.Detail
}

Test-Case 'with no RAM for the root nothing runs and the run exits 46' -Skip $noRam {
    $env:PANGLOSS_TEST_TMP_WAIT_SECONDS = '1'
    try {
        $dir = New-TestTempDir
        $file = New-ToolScript $dir 'never' ('[IO.File]::WriteAllText("' + $dir + '/ran", "")')
        $run = (Invoke-ToolTests -Files $file -Cap 1PB)
        $verdict = Get-ToolTestVerdict -Run $run -Expected 1
        Assert-Equal 46 $verdict.ExitCode
        Assert-True ($verdict.Detail -like 'not enough RAM*') $verdict.Detail
        Assert-False (Test-Path -LiteralPath "$dir/ran") 'no script ran'
    } finally { $env:PANGLOSS_TEST_TMP_WAIT_SECONDS = $null }
}

Test-Case 'the verdict follows the scripts; writes over 2 MB, or over 10 MB in the release scripts, only warn' {
    function Row($file, $code, $bytes) { [PSCustomObject]@{ File = $file; ExitCode = $code; Seconds = 1; Written = $bytes } }
    function Verdict($rows, [int]$expected = @($rows).Count) { Get-ToolTestVerdict -Run ([PSCustomObject]@{ Results = @($rows); CapProblem = $null; RamProblem = $null; Measured = $true }) -Expected $expected }
    function Code($rows, [int]$expected = @($rows).Count) { (Verdict $rows $expected).ExitCode }
    function Warned($rows) { $v = Verdict $rows; "$($v.ExitCode) $($v.Warnings -join '; ')" }
    $ok = Row 'a.tests.ps1' 0 0
    Assert-Equal 0 (Code $ok)
    Assert-Equal 1 (Code @($ok, (Row 'b.tests.ps1' 1 0))) 'a failed script'
    Assert-Equal 1 (Code $ok 2) 'one did not report'
    Assert-True ((Warned (Row 'b.tests.ps1' 0 $null)) -like '0 disk writes were not measured*') 'not measured'
    Assert-True ((Warned (Row 'b.tests.ps1' 0 3MB)) -like '0 *sent 3.0 MB to disk, over the 2.0 MB limit*') 'over the limit'
    Assert-Equal '0 ' (Warned (Row 'release-tag.tests.ps1' 0 6MB)) 'release scripts have their own limit'
    Assert-True ((Warned (Row 'release-tag.tests.ps1' 0 11MB)) -like '0 *over the 10.0 MB limit*')
    Assert-True ((Warned (Row 'release-new.tests.ps1' 0 3MB)) -like '0 *over the 2.0 MB limit*') 'a script not listed gets the ordinary limit'
}

Test-Case 'with no root in RAM a run passes and says writes are not measured' {
    $env:PANGLOSS_RUN_TMP = 'off'
    try {
        $dir = New-TestTempDir
        $run = Invoke-ToolTests -Files (New-ToolScript $dir 'quick' '')
        $verdict = Get-ToolTestVerdict -Run $run -Expected 1
        Assert-Equal 0 $verdict.ExitCode "$($verdict.Detail) $($run.Results.Output)"
        Assert-True ($verdict.Detail -like '*disk writes not measured here') $verdict.Detail
    } finally { $env:PANGLOSS_RUN_TMP = $null }
}

Test-Case 'sccache keeps its real folder: stile''s when it names one, else its default through a link that removal leaves alone' -Skip $noRam {
    $dir = New-TestTempDir
    $cache = Join-Path $dir 'cache-home'
    New-Item -ItemType Directory -Force -Path "$cache/sccache" | Out-Null
    Set-Content -LiteralPath "$cache/sccache/kept" -Value x
    $file = New-ToolScript $dir 'see' '"D=$env:SCCACHE_DIR"; "K=$(Test-Path "$env:XDG_CACHE_HOME/sccache/kept")"'
    $saved = $env:SCCACHE_DIR
    $env:SCCACHE_DIR = $null
    try {
        $none = (Invoke-ToolTests -Files $file -CacheHome $cache -StileRunner { $null })
        Assert-True ($none.Results[0].Output -match '(?m)^D=\r?$') "unset: $($none.Results[0].Output)"
        Assert-True ($none.Results[0].Output -match '(?m)^K=True') 'the default folder is the real one'
        Assert-True (Test-Path -LiteralPath "$cache/sccache/kept") 'removing the root leaves it'
        $stile = (Invoke-ToolTests -Files $file -CacheHome $cache -StileRunner { "export SCCACHE_DIR='/from/stile'`nexport SCCACHE_CACHE_SIZE='1G'`nexport SCCACHE_SERVER_PORT='4999'`n" })
        Assert-True ($stile.Results[0].Output -match '(?m)^D=/from/stile') $stile.Results[0].Output
        Assert-True ([string]::IsNullOrEmpty($env:SCCACHE_DIR)) 'this process is left as it was'
    } finally { $env:SCCACHE_DIR = $saved }
}

# End to end: real scripts, real runner, real disk. 128 KiB against a 64 KiB limit is all it takes.
$diskDir = Join-Path $PSScriptRoot "../../target/write-limit-$PID"
$noDisk = if (-not $IsLinux) { 'Linux-only: needs /proc io' }
elseif (-not (Test-Path -LiteralPath '/proc/self/io')) { 'this kernel has no /proc/<pid>/io' }
elseif ($noRam) { $noRam }
else {
    New-Item -ItemType Directory -Force -Path $diskDir | Out-Null
    $type = "$(& stat -f -c %T $diskDir)"
    if ($type -in @('tmpfs', 'ramfs')) { "the folder meant to be on disk is $type" }
}
$plant = '$s = [IO.File]::Create((Join-Path {0} "planted")); $s.Write([byte[]]::new(128KB)); $s.Flush($true); $s.Dispose()'

Test-Case 'a script that writes to a real disk folder passes with a warning that names it' -Skip $noDisk {
    $dir = New-TestTempDir
    $files = @((New-ToolScript $dir 'quiet' ''), (New-ToolScript $dir 'disk-writer' ($plant -f "'$diskDir'")))
    $run = (Invoke-ToolTests -Files $files)
    $verdict = Get-ToolTestVerdict -Run $run -Expected 2 -WriteLimit 64KB
    Assert-Equal 0 $verdict.ExitCode "$($run.Results.Output)"
    Assert-True ("$($verdict.Warnings)" -match 'over the .* limit; largest: disk-writer\.tests\.ps1 ') "$($verdict.Warnings)"
}

Test-Case 'the same bytes written under TMPDIR pass' -Skip $noDisk {
    $dir = New-TestTempDir
    $run = (Invoke-ToolTests -Files (New-ToolScript $dir 'temp-writer' ($plant -f '$env:TMPDIR')))
    $verdict = Get-ToolTestVerdict -Run $run -Expected 1 -WriteLimit 64KB
    Assert-True $run.Measured 'measured'
    Assert-Equal 0 $verdict.ExitCode "$($verdict.Detail) $($run.Results.Output)"
}

if (Test-Path -LiteralPath $diskDir) { Remove-Item -LiteralPath $diskDir -Recurse -Force }
Test-Case 'script names select what runs, and an unknown name is refused' {
    $pwshExe = (Get-Process -Id $PID).Path
    $out = & $pwshExe -NoProfile -File (Join-Path $PSScriptRoot 'run-all.ps1') no-such-script 2>&1 | Out-String
    Assert-Equal 2 $LASTEXITCODE $out
    $log = Join-Path (New-TestTempDir) 'runs.jsonl'
    $oldLog = $env:PANGLOSS_TIMINGS_LOG
    $env:PANGLOSS_TIMINGS_LOG = $log
    try { $out = & $pwshExe -NoProfile -File (Join-Path $PSScriptRoot 'run-all.ps1') test-data-ownership 2>&1 | Out-String }
    finally { $env:PANGLOSS_TIMINGS_LOG = $oldLog }
    Assert-Equal 0 $LASTEXITCODE $out
    $record = Get-Content -Raw -LiteralPath $log | ConvertFrom-Json
    Assert-Equal 'tool-tests' $record.mode
    if (-not $noRam) { Assert-True ($null -ne $record.test_write_bytes) 'the bytes written are recorded' }
    Assert-True ($out -match '(?m)^1 file\(s\), 0 failed') $out
}

foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
Write-TestSummary
