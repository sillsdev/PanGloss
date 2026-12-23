<#
  .DESCRIPTION
  Covers: the pg.ps1 run receipt (rust/tools/_timings.ps1): record shape, append-only JSON lines,
  fail-safe logging (unwritable path, disabled), the median/p90 reader, and that pg.ps1 wires a
  receipt into its slot-timeout and final exits.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_timings.ps1"

$tmp = Join-Path ([IO.Path]::GetTempPath()) "pg-timings-test-$PID"
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
$repo = (& git -C $PSScriptRoot rev-parse --show-toplevel | Out-String).Trim()

Test-Case 'a record carries mode, worktree slug, HEAD and every timing field' {
    $r = New-PgTimingRecord -Mode test -RepoRoot $repo -ExitCode 0 -SlotSeconds 1.5 -BuildSeconds 40.04 -TestSeconds 100 -TotalSeconds 160.2
    foreach ($k in 'ts', 'mode', 'worktree', 'head', 'seed', 'slot_s', 'build_s', 'test_s', 'total_s', 'exit') { Assert-True ($r.Contains($k)) "field $k" }
    Assert-Equal 'test' $r.mode
    Assert-Equal (Split-Path -Leaf $repo) $r.worktree
    Assert-True ($r.head -match '^[0-9a-f]{40}$') 'HEAD is the full sha'
    Assert-Equal 40.0 $r.build_s
}

Test-Case 'Write-PgTimingRecord appends one JSON line per call and creates the directory' {
    $log = Join-Path $tmp 'a/b/runs.jsonl'
    $r = New-PgTimingRecord -Mode check -RepoRoot $repo -ExitCode 0 -SlotSeconds 0 -BuildSeconds 1 -TestSeconds 0 -TotalSeconds 2
    Assert-True (Write-PgTimingRecord -Record $r -LogPath $log) 'first write'
    Assert-True (Write-PgTimingRecord -Record $r -LogPath $log) 'second write'
    $lines = @(Get-Content $log)
    Assert-Equal 2 $lines.Count
    Assert-Equal 'check' ($lines[1] | ConvertFrom-Json).mode
}

Test-Case 'concurrent appenders each land one whole line' {
    $log = Join-Path $tmp 'conc.jsonl'
    $mod = "$PSScriptRoot\..\_timings.ps1"
    1..6 | ForEach-Object -ThrottleLimit 6 -Parallel {
        . $using:mod
        foreach ($i in 1..20) { $null = Write-PgTimingRecord -Record ([ordered]@{ mode = 'x'; n = $_ * 100 + $i }) -LogPath $using:log }
    }
    $lines = @(Get-Content $log)
    Assert-Equal 120 $lines.Count
    Assert-Equal 120 @($lines | ForEach-Object { ($_ | ConvertFrom-Json).n } | Sort-Object -Unique).Count
}

Test-Case 'logging never throws: unwritable path returns false, off disables' {
    $r = [ordered]@{ mode = 'x' }
    $blocker = Join-Path $tmp 'file'
    Set-Content $blocker 'x'
    Assert-True (-not (Write-PgTimingRecord -Record $r -LogPath (Join-Path $blocker 'sub/log.jsonl'))) 'a file where a directory is needed'
    Assert-True (-not (Write-PgTimingRecord -Record $r -LogPath $null)) 'no path'
    Assert-True ($null -eq (Get-PgTimingsLogPath -Override 'off')) 'off'
    Assert-Equal '/x/y.jsonl' (Get-PgTimingsLogPath -Override '/x/y.jsonl')
    Assert-True ((Get-PgTimingsLogPath -Override '') -match 'pangloss.timings.pg-runs\.jsonl$') 'default under the cache dir'
}

Test-Case 'the reader gives count, median and p90 by mode and skips failed runs and junk lines' {
    $log = Join-Path $tmp 'sum.jsonl'
    $rows = foreach ($i in 1..10) { '{"mode":"test","total_s":' + ($i * 10) + ',"build_s":' + $i + ',"test_s":' + ($i * 9) + ',"exit":0}' }
    $rows += '{"mode":"test","total_s":9999,"build_s":0,"test_s":0,"exit":1}'
    $rows += 'not json'
    $rows += '{"mode":"check","total_s":5,"build_s":5,"test_s":0,"exit":0}'
    Set-Content $log $rows
    $s = @(Get-PgTimingSummary -LogPath $log)
    Assert-Equal 2 $s.Count
    $t = $s | Where-Object Mode -eq 'test'
    Assert-Equal 10 $t.N
    Assert-Equal 50 $t.MedianTotal
    Assert-Equal 90 $t.P90Total
    Assert-Equal 5 $t.MedianBuild
    $withFail = @(Get-PgTimingSummary -LogPath $log -IncludeFailed -Mode test)
    Assert-Equal 11 $withFail[0].N
    Assert-Equal 0 @(Get-PgTimingSummary -LogPath (Join-Path $tmp 'missing.jsonl')).Count
}

Test-Case 'the seed result is read from the worktree''s last restore.log line' -LinuxOnly 'git worktree layout' {
    $r = Join-Path $tmp 'seedrepo'
    New-Item -ItemType Directory -Force -Path $r | Out-Null
    & git -C $r init -q 2>&1 | Out-Null
    $store = Join-Path $r '.git/pangloss-build-seed'
    New-Item -ItemType Directory -Force -Path $store | Out-Null
    $root = (& git -C $r rev-parse --show-toplevel | Out-String).Trim()
    Set-Content (Join-Path $store 'restore.log') @("2026-01-01T00:00:00`tmiss`tabc`t0`t0.4`t$root", "2026-01-01T00:01:00`texact`tabc`t0`t2.1`t$root", "2026-01-01T00:02:00`tmiss`tabc`t0`t0.4`t/other")
    Assert-Equal 'exact' (Get-PgSeedRestoreResult -RepoRoot $root)
    Assert-True ($null -eq (Get-PgSeedRestoreResult -RepoRoot $tmp)) 'unknown outside a repo'
}

Test-Case 'a tool test logs no run: the shared harness turns the timing log off' {
    Assert-True ($null -eq (Get-PgTimingsLogPath)) 'inherited by every child pg.ps1'
}

# A target folder with one fresh unit and one test program built an hour ago, and hard-link-like copies.
function New-FakeTarget {
    $t = Join-Path $tmp "target-$([guid]::NewGuid().ToString('N'))"
    $old = [DateTime]::UtcNow.AddHours(-1)
    foreach ($rel in 'pg-x/.fingerprint/old-0000000000000000/invoked.timestamp', 'pg-x/.fingerprint/old-0000000000000000/test-lib-old', 'pg-x/deps/old-0000000000000000') {
        $f = New-Item -ItemType File -Force -Path "$t/$rel"
        $f.LastWriteTimeUtc = $old
    }
    $t
}
function Add-FakeFile {
    param([string]$Root, [string]$Rel, [int]$Kb = 0)
    $path = "$Root/$Rel"
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $path) | Out-Null
    [IO.File]::WriteAllBytes($path, [byte[]]::new($Kb * 1KB))
}

Test-Case 'a run that compiles nothing records zero units, programs and new_mb' {
    $t = New-FakeTarget
    $since = [DateTime]::UtcNow
    Add-FakeFile $t 'pg-x/deps/stray.d' 2048
    $o = Get-PgBuildOutput -TargetDir $t -SinceUtc $since
    Assert-Equal 0 $o.units
    Assert-Equal 0 $o.programs
    Assert-Equal 0 $o.new_mb 'the folder is not walked'
    Assert-Equal 0 (Get-PgBuildOutput -TargetDir (Join-Path $tmp 'no-such-target') -SinceUtc $since).units
}

Test-Case 'units, relinked test programs and new_mb come from what was written since the start' {
    $t = New-FakeTarget
    $since = [DateTime]::UtcNow
    # A library, a linked test program, a test unit that only type-checked, and a build script.
    Add-FakeFile $t 'pg-x/.fingerprint/a-1111111111111111/invoked.timestamp'
    Add-FakeFile $t 'pg-x/.fingerprint/a-1111111111111111/lib-a'
    Add-FakeFile $t 'pg-x/deps/liba-1111111111111111.rlib' 1024
    Add-FakeFile $t 'pg-x/.fingerprint/a-2222222222222222/invoked.timestamp'
    Add-FakeFile $t 'pg-x/.fingerprint/a-2222222222222222/test-lib-a'
    Add-FakeFile $t 'pg-x/deps/a-2222222222222222' 2048
    Add-FakeFile $t 'pg-x/.fingerprint/b-3333333333333333/invoked.timestamp'
    Add-FakeFile $t 'pg-x/.fingerprint/b-3333333333333333/test-lib-b'
    Add-FakeFile $t 'pg-x/deps/libb-3333333333333333.rmeta' 1024
    Add-FakeFile $t 'pg-x/build/c-4444444444444444/build_script_build-4444444444444444' 1024
    Add-FakeFile $t 'pg-x/build/c-4444444444444444/build-script-build' 1024
    Add-FakeFile $t 'pg-x/a' 2048
    $o = Get-PgBuildOutput -TargetDir $t -SinceUtc $since
    Assert-Equal 3 $o.units
    Assert-Equal 1 $o.programs
    Assert-Equal 5.0 $o.new_mb 'the uplifted copies are counted once'
    $doubled = (Split-Path $t) + '//' + (Split-Path -Leaf $t) + '/'
    Assert-Equal 5.0 (Get-PgBuildOutput -TargetDir $doubled -SinceUtc $since).new_mb 'another spelling of the folder counts the same'
}

Test-Case 'the record takes the selection and the build output, and omits the output it was not given' {
    $with = New-PgTimingRecord -Mode test -RepoRoot $repo -ExitCode 0 -SlotSeconds 0 -BuildSeconds 1 -TestSeconds 0 -TotalSeconds 2 -Packages 'pg-a', 'pg-b' `
        -Output ([PSCustomObject]@{ units = 0; programs = 0; new_mb = 0.0 })
    Assert-Equal 'pg-a,pg-b' $with.packages
    Assert-Equal 0 $with.units
    foreach ($k in 'programs', 'new_mb') { Assert-True ($with.Contains($k)) "field $k" }
    $without = New-PgTimingRecord -Mode check -RepoRoot $repo -ExitCode 0 -SlotSeconds 0 -BuildSeconds 1 -TestSeconds 0 -TotalSeconds 2
    Assert-Equal 'all' $without.packages
    Assert-False $without.Contains('units')
}

Test-Case 'the reader gives medians of the new fields by mode and selection, and reads old lines' {
    $log = Join-Path $tmp 'new-fields.jsonl'
    $rows = foreach ($i in 1, 2, 9) { '{"mode":"test","packages":"pg-a","total_s":1,"build_s":1,"test_s":0,"exit":0,"units":' + $i + ',"programs":' + ($i * 2) + ',"new_mb":' + ($i * 1.5) + '}' }
    $rows += '{"mode":"test","packages":"all","total_s":1,"build_s":1,"test_s":0,"exit":0,"units":40,"programs":30,"new_mb":900}'
    $rows += '{"mode":"test","total_s":1,"build_s":1,"test_s":0,"exit":0}'
    Set-Content $log $rows
    $s = @(Get-PgTimingSummary -LogPath $log)
    Assert-Equal 3 $s.Count
    $a = $s | Where-Object Packages -eq 'pg-a'
    Assert-Equal 2 $a.MedianUnits
    Assert-Equal 4 $a.MedianPrograms
    Assert-Equal 3 $a.MedianNewMb
    $old = $s | Where-Object { -not $_.Packages }
    Assert-Equal 1 $old.N
    Assert-True ($null -eq $old.MedianUnits) 'no field, no median'
}

Test-Case 'pg.ps1 writes a receipt on slot timeout and the final exit' {
    $pg = Get-Content -Raw "$PSScriptRoot\..\pg.ps1"
    Assert-True ($pg -match '(?s)Save-PgRunReceipt -ExitCode \$code\s+exit \$code\s*$') 'final exit'
    Assert-True ($pg -match 'Save-PgRunReceipt -ExitCode \$script:ExitCodeBuildSlotTimeout') 'slot timeout'
}

Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
Write-TestSummary
