<#
  .DESCRIPTION
  Where the per-run test temp root goes (tmpfs or disk), its per-run cap, the RAM admission across concurrent runs,
  and the disk-bytes reading (rust/tools/_test-tmp.ps1).
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$mounts = @('/dev/sdd / ext4 rw 0 0', 'none /dev/shm tmpfs rw 0 0')

Test-Case 'a tmpfs candidate is used on Linux outside CI, and only there' -LinuxOnly 'reads mount table paths' {
    Assert-Equal '/dev/shm' (Get-PgTmpfsDir -Candidate '/dev/shm' -Linux $true -Ci $false -Mounts $mounts) 'tmpfs mount'
    Assert-True ($null -eq (Get-PgTmpfsDir -Candidate '/dev/shm' -Linux $true -Ci $true -Mounts $mounts)) 'CI keeps disk temp'
    Assert-True ($null -eq (Get-PgTmpfsDir -Candidate '/dev/shm' -Linux $false -Ci $false -Mounts $mounts)) 'Windows keeps disk temp'
    Assert-True ($null -eq (Get-PgTmpfsDir -Candidate '/dev/shm' -Linux $true -Ci $false -Mounts @('/dev/sdd / ext4 rw 0 0'))) 'a disk directory is not used'
    Assert-True ($null -eq (Get-PgTmpfsDir -Candidate '/dev/shm' -Linux $true -Ci $false -Mounts @('none /dev/shm tmpfs rw,noexec 0 0'))) 'a noexec tmpfs is not used'
    Assert-True ($null -eq (Get-PgTmpfsDir -Candidate '/no/such/dir' -Linux $true -Ci $false -Mounts $mounts)) 'missing directory'
}

Test-Case 'room counts what every live run may still take, not only what it holds' {
    $gb = 1GB
    $alone = Test-PgTmpRoom -Cap $gb -MemAvailable (6 * $gb) -TmpfsFree (16 * $gb) -Reserve (4 * $gb)
    Assert-True $alone.Ok 'one run fits in cap plus reserve'
    $empty = Test-PgTmpRoom -Cap $gb -MemAvailable (6 * $gb) -TmpfsFree (16 * $gb) -Reserve (4 * $gb) -LiveRootBytes @([long]0, [long]0)
    Assert-False $empty.Ok 'two runs that have written nothing still reserve their caps'
    $full = Test-PgTmpRoom -Cap $gb -MemAvailable (6 * $gb) -TmpfsFree (16 * $gb) -Reserve (4 * $gb) -LiveRootBytes @([long]$gb)
    Assert-True $full.Ok 'a run that already filled its cap is in MemAvailable'
    $smallFs = Test-PgTmpRoom -Cap $gb -MemAvailable (32 * $gb) -TmpfsFree ($gb / 2) -Reserve (4 * $gb)
    Assert-False $smallFs.Ok 'a tmpfs with less free space than the cap'
    Assert-True ($smallFs.Detail -like '*cap*reserve*') 'the refusal names the numbers'
}

Test-Case 'a run with no room waits, then gets no root and creates nothing' {
    $parent = New-TestTempDir -Prefix 'pg-tmpfs'
    $made = New-PgTmpfsRoot -Parent $parent -Cap 1MB -WaitSeconds 1 -Room { param($p, $c) [PSCustomObject]@{ Ok = $false; Detail = 'no room' } }
    Assert-True ($null -eq $made.Root) 'no root'
    Assert-Equal 'no room' $made.Detail 'reason is returned'
    Assert-Equal 0 @(Get-ChildItem -LiteralPath $parent -Directory).Count 'nothing was created'
}

Test-Case 'a dead run root in tmpfs is removed when the next root is made' -LinuxOnly 'the live-pid check reads /proc' {
    $parent = New-TestTempDir -Prefix 'pg-tmpfs'
    $dead = Join-Path $parent 'pg-run-999999999-deadbeef'
    New-Item -ItemType Directory -Force -Path $dead | Out-Null
    [IO.File]::WriteAllText((Join-Path $dead 'left.bin'), 'x')
    $made = New-PgTmpfsRoot -Parent $parent -Cap 1MB -WaitSeconds 1 -Room { param($p, $c) [PSCustomObject]@{ Ok = $true; Detail = 'room' } }
    Assert-True (Test-Path -LiteralPath $made.Root) 'the new root exists'
    Assert-False (Test-Path -LiteralPath $dead) 'the dead run root is gone'
}

Test-Case 'Enter-PgRunTempRoot falls back to disk with no tmpfs, and refuses without disk fallback when RAM is short' -LinuxOnly 'New-PgRunTempRoot is Linux-only' {
    $oldTmp = $env:TMPDIR; $oldWait = $env:PANGLOSS_TEST_TMP_WAIT_SECONDS; $oldCap = $env:PANGLOSS_TEST_TMP_CAP_MB; $oldOff = $env:PANGLOSS_RUN_TMP; $oldKeep = $env:PG_KEEP_TEST_TEMP
    try {
        $env:PANGLOSS_RUN_TMP = $null; $env:PG_KEEP_TEST_TEMP = $null
        $disk = Enter-PgRunTempRoot -TmpfsDir ''
        Assert-False $disk.InRam 'no tmpfs'
        Assert-True ($disk.Root -like '*pg-run-*') 'disk root'
        Remove-PgRunTempRoot -Root $disk.Root -PreviousTmpDir $disk.PreviousTmpDir
        $parent = New-TestTempDir -Prefix 'pg-tmpfs'
        $env:PANGLOSS_TEST_TMP_WAIT_SECONDS = '1'
        $env:PANGLOSS_TEST_TMP_CAP_MB = '1073741824'
        $short = Enter-PgRunTempRoot -TmpfsDir $parent
        Assert-True ($null -eq $short.Root) 'no root'
        Assert-Equal $script:ExitCodeTestTmpRam $short.Blocker.Code 'blocker code'
        Assert-True ($short.Blocker.Message -like 'not enough RAM*') 'clear message'
        Assert-Equal $oldTmp $env:TMPDIR 'TMPDIR is untouched'
    } finally {
        $env:TMPDIR = $oldTmp; $env:PANGLOSS_TEST_TMP_WAIT_SECONDS = $oldWait; $env:PANGLOSS_TEST_TMP_CAP_MB = $oldCap; $env:PANGLOSS_RUN_TMP = $oldOff; $env:PG_KEEP_TEST_TEMP = $oldKeep
    }
}

Test-Case 'the cap guard stops the processes of a run that passes its cap and leaves others alone' -LinuxOnly 'reads /proc environ' {
    $root = New-TestTempDir -Prefix 'pg-cap'
    $oldTmp = $env:TMPDIR
    try {
        $other = Start-Process -FilePath 'sleep' -ArgumentList '60' -PassThru
        $env:TMPDIR = $root
        $inside = Start-Process -FilePath 'sleep' -ArgumentList '60' -PassThru
        $env:TMPDIR = $oldTmp
        $guard = Start-PgTmpCapGuard -Root $root -Cap 1MB -IntervalMs 100
        [IO.File]::WriteAllBytes((Join-Path $root 'big.bin'), [byte[]]::new(3MB))
        Assert-True ($inside.WaitForExit(20000)) 'the process using the root was stopped'
        Assert-False $other.HasExited 'an unrelated process keeps running'
        $state = Stop-PgTmpCapGuard $guard
        Assert-True $state.Exceeded 'the guard reports the cap'
        Assert-True ($state.Peak -ge 3MB) 'the peak is recorded'
        Assert-True ((Get-PgCapMessage -Peak $state.Peak -Cap $state.Cap) -like '*over the 1.0 MB cap*') 'message names the cap'
        Assert-True ((Get-PgCapMessage -Peak $state.Peak -Cap $state.Cap) -like '*PANGLOSS_TEST_TMP_CAP_MB raises the cap for one run*') 'message says how to raise it'
    } finally {
        $env:TMPDIR = $oldTmp
        foreach ($p in @($inside, $other)) { if ($p -and -not $p.HasExited) { $p.Kill() } }
    }
}

Test-Case 'an sccache temp dir under the tmpfs root resolves to disk, not to the tmpfs' {
    Assert-Equal '/tmp' (Resolve-SccacheServerTempDir -Path '/dev/shm/pg-run-12-deadbeef' -Fallback '/tmp' -TmpfsDir '/dev/shm')
}

Test-Case 'the disk byte count is read from a proc io file' {
    $f = Join-Path (New-TestTempDir) 'io'
    [IO.File]::WriteAllText($f, "syscw: 3`nwrite_bytes: 4096`ncancelled_write_bytes: 0`n")
    Assert-Equal 4096 (Get-PgWriteBytes -IoFile $f)
}

Test-Case 'a memory limit on the process must leave room for the cap and the tests' {
    $gb = 1GB
    $tight = Test-PgTmpRoom -Cap $gb -MemAvailable (32 * $gb) -TmpfsFree (16 * $gb) -CgroupHeadroom (2 * $gb) -CgroupReserve (2 * $gb)
    Assert-False $tight.Ok 'not enough under the limit'
    Assert-True ($tight.Detail -like '*memory limit*') 'the limit is named'
    Assert-True (Test-PgTmpRoom -Cap $gb -MemAvailable (32 * $gb) -TmpfsFree (16 * $gb) -CgroupHeadroom (4 * $gb) -CgroupReserve (2 * $gb)).Ok 'enough'
}

Test-Case 'the headroom is the tightest limit up the cgroup tree, with file cache counted as free' -LinuxOnly 'cgroup v2 files' {
    $top = New-TestTempDir -Prefix 'pg-cg'
    $mid = Join-Path $top 'slice'; $leaf = Join-Path $mid 'scope'
    New-Item -ItemType Directory -Force -Path $leaf | Out-Null
    [IO.File]::WriteAllText("$leaf/memory.max", "max`n")
    [IO.File]::WriteAllText("$mid/memory.max", "1000`n")
    [IO.File]::WriteAllText("$mid/memory.current", "600`n")
    [IO.File]::WriteAllText("$mid/memory.stat", "anon 1`ninactive_file 100`nactive_file 50`n")
    Assert-Equal 550 (Get-PgCgroupHeadroom -Dir $leaf -Top $top)
    [IO.File]::WriteAllText("$leaf/memory.events", "oom 1`noom_kill 2`n")
    Assert-Equal 2 (Get-PgOomKills -Dir $leaf)
}

Test-Case 'the runner log is totalled and its largest writers listed' {
    $s = Get-PgTestWriteSummary -Lines @("500`tall-1 --exact a::big", "7`tall-2 --exact a::b", "0`tall-2 --list", 'garbage')
    Assert-Equal 507 $s.Total 'total'
    Assert-Equal 2 $s.Top.Count 'only writers are listed'
    Assert-Equal 500 $s.Top[0].Bytes 'largest first'
}

Test-Case 'the runner logs what a test process wrote and keeps its exit code' -LinuxOnly 'bash runner reads /proc' {
    $log = Join-Path (New-TestTempDir) 'writes.tsv'
    $env:PANGLOSS_TEST_WRITE_LOG = $log
    try {
        & bash (Join-Path $PSScriptRoot '../test-write-runner.sh') /bin/sh -c 'exit 7'
        Assert-Equal 7 $LASTEXITCODE 'exit code passes through'
        Assert-True ([IO.File]::ReadAllText($log) -match "^\d+`tsh -c exit 7") 'one line per process'
    } finally { Remove-Item Env:PANGLOSS_TEST_WRITE_LOG }
}

Test-Case 'a passed cap exits 46 over any code, and strict disk writes exit 47 only for a run that passed' {
    $over = [PSCustomObject]@{ Exceeded = $true }
    $under = [PSCustomObject]@{ Exceeded = $false }
    $big = [PSCustomObject]@{ Total = 3MB }
    Assert-Equal 46 (Resolve-PgTestExitCode -Code 0 -CapState $over) 'a passing run over the cap'
    Assert-Equal 46 (Resolve-PgTestExitCode -Code 101 -CapState $over) 'a failing run over the cap'
    Assert-Equal 47 (Resolve-PgTestExitCode -Code 0 -CapState $under -Writes $big -Strict $true) 'strict'
    Assert-Equal 0 (Resolve-PgTestExitCode -Code 0 -CapState $under -Writes $big -Strict $false) 'not strict'
    Assert-Equal 101 (Resolve-PgTestExitCode -Code 101 -CapState $under -Writes $big -Strict $true) 'a test failure keeps its code'
    Assert-Equal 0 (Resolve-PgTestExitCode -Code 0 -Writes ([PSCustomObject]@{ Total = 1MB }) -Strict $true) 'under the limit'
    Assert-True ([IO.File]::ReadAllText("$PSScriptRoot/../pg.ps1") -match '(?m)^\s*\$code = Resolve-PgTestExitCode -Code \$code -CapState \$capState -Writes \$writes ') 'pg.ps1 takes its exit code from it'
}

Test-Case 'the test-run switches are not part of the warm and gate-store keys' {
    . "$PSScriptRoot\..\_warm.ps1"
    $old = $env:PANGLOSS_TEST_DISK_STRICT; $oldLog = $env:PANGLOSS_TEST_WRITE_LOG
    try {
        $env:PANGLOSS_TEST_DISK_STRICT = '1'; $env:PANGLOSS_TEST_WRITE_LOG = '/x/log'
        Assert-Equal 0 @(Get-WarmEnvDigest | Where-Object { $_ -match 'PANGLOSS_TEST_(DISK_STRICT|WRITE_LOG)' }).Count 'neither is keyed'
    } finally { $env:PANGLOSS_TEST_DISK_STRICT = $old; $env:PANGLOSS_TEST_WRITE_LOG = $oldLog }
}

Test-Case 'a cap guard that died is reported in the output' -LinuxOnly 'the guard runs du' {
    $guard = Start-PgTmpCapGuard -Root (New-TestTempDir -Prefix 'pg-cap') -IntervalMs 100
    $guard.Job | Stop-Job
    $said = @(Stop-PgTmpCapGuard $guard 6>&1 | ForEach-Object { "$_" }) -join "`n"
    Assert-True ($said -like '*cap guard failed*') "the warning is printed: $said"
}

Test-Case 'the runner dies by the same signal as its test process, after logging' -LinuxOnly 'bash runner reads /proc' {
    $log = Join-Path (New-TestTempDir) 'writes.tsv'
    $env:PANGLOSS_TEST_WRITE_LOG = $log
    try {
        $runner = Join-Path $PSScriptRoot '../test-write-runner.sh'
        foreach ($signal in 'SEGV', 'ABRT', 'TERM') {
            $number = @{ SEGV = 11; ABRT = 6; TERM = 15 }[$signal]
            $seen = & perl -e 'system(@ARGV); print $? & 127' bash $runner /bin/sh -c "ulimit -c 0; kill -$signal `$`$" 2>$null
            Assert-Equal "$number" "$seen" "killed by SIG$signal"
        }
        Assert-Equal 3 @([IO.File]::ReadAllLines($log)).Count 'each was logged first'
    } finally { Remove-Item Env:PANGLOSS_TEST_WRITE_LOG }
}

. "$PSScriptRoot\..\preland.ps1"

Test-Case 'preland gives the test temp root to its child only, and removes it afterwards' -LinuxOnly 'New-PgRunTempRoot is Linux-only' {
    $dir = New-TestTempDir
    $before = [Environment]::GetEnvironmentVariable('TMPDIR')
    # A runspace that shares this process's environment, as the tool tests do, starts a child while the step runs.
    $parallel = Start-ThreadJob -ArgumentList $dir -ScriptBlock {
        param($dir)
        foreach ($i in 1..600) { if (Test-Path -LiteralPath "$dir/started") { break }; Start-Sleep -Milliseconds 50 }
        & sh -c 'printf %s "$TMPDIR"'
        [IO.File]::WriteAllText("$dir/seen", '')
    }
    $script = 'printf %s "$TMPDIR"; : > "$1/started"; i=0; while [ ! -e "$1/seen" ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done'
    $run = Invoke-PrelandInTestTempRoot -FilePath 'sh' -ArgumentList @('-c', $script, 'sh', $dir)
    $sibling = "$($parallel | Receive-Job -Wait -AutoRemoveJob)"
    Assert-True ($null -eq $run.Problem) "no problem: $($run.Problem)"
    $root = "$($run.Result.Lines)"
    Assert-True ($root -like '*pg-run-*') "the child ran with TMPDIR in the run root: $root"
    Assert-Equal "$before" $sibling 'a child started in parallel keeps the original TMPDIR'
    Assert-False (Test-Path -LiteralPath $root) 'the root is gone'
    Assert-Equal $before ([Environment]::GetEnvironmentVariable('TMPDIR')) 'TMPDIR is unchanged'
}

Test-Case 'a conformance driver that passes the temp cap fails the step whatever it printed' -LinuxOnly 'needs a tmpfs' {
    $old = $env:PANGLOSS_TEST_TMP_CAP_MB; $oldOff = $env:PANGLOSS_RUN_TMP; $oldKeep = $env:PG_KEEP_TEST_TEMP; $oldCi = $env:CI
    try {
        $env:PANGLOSS_TEST_TMP_CAP_MB = '1'; $env:PANGLOSS_RUN_TMP = $null; $env:PG_KEEP_TEST_TEMP = $null; $env:CI = $null
        $run = Invoke-PrelandInTestTempRoot -FilePath 'sh' -ArgumentList @('-c', 'head -c 3000000 /dev/zero > "$TMPDIR/big"; sleep 60')
        Assert-True ($run.Problem -like '*over the 1.0 MB cap*') "the cap is the problem: $($run.Problem)"
        $verdict = Get-PrelandDriverVerdict -DriverRun ([PSCustomObject]@{ Problem = $run.Problem; Result = [PSCustomObject]@{ Lines = @('[PASS] a'); ExitCode = 0 } })
        Assert-False $verdict.Ok 'failed'
        Assert-Equal $run.Problem $verdict.Detail 'the cap message is the verdict'
        $graded = Get-PrelandDriverVerdict -DriverRun ([PSCustomObject]@{ Problem = $null; Result = [PSCustomObject]@{ Lines = @('[FAIL] a'); ExitCode = 1 } })
        Assert-False $graded.Ok 'without a problem the driver lines are graded'
    } finally { $env:PANGLOSS_TEST_TMP_CAP_MB = $old; $env:PANGLOSS_RUN_TMP = $oldOff; $env:PG_KEEP_TEST_TEMP = $oldKeep; $env:CI = $oldCi }
}

Test-Case 'the stale sweep removes a dead process''s run and sccache-test folders and keeps a live one''s' -LinuxOnly 'reads /proc' {
    $parent = New-TestTempDir
    $dead = 999999999
    foreach ($name in "pg-run-$dead-aaaaaaaa", "pg-scc-$dead-bbbbbbbb", "pg-run-$PID-cccccccc", 'pg-other') { New-Item -ItemType Directory -Path (Join-Path $parent $name) | Out-Null }
    Remove-StalePgRunTempRoots -Parent $parent
    Assert-Equal "pg-other pg-run-$PID-cccccccc" ((Get-ChildItem -LiteralPath $parent -Directory | Sort-Object Name).Name -join ' ')
}

Write-TestSummary
