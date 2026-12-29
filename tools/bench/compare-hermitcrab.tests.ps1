# Self-test of measurement timing, sampling and Linux outer-cgroup detection.
# Run: pwsh -NoProfile -File tools/bench/compare-hermitcrab.tests.ps1
. (Join-Path $PSScriptRoot '..\..\rust\tools\tests\_test-harness.ps1')
. (Join-Path $PSScriptRoot 'measure.ps1')

function New-FakeCgroupTree {
    param([string]$Root, [string]$RelPath, [string]$MaxVal, [string]$SwapVal, [int]$OomKills = 0)
    $dir = if ($RelPath) { Join-Path $Root $RelPath } else { $Root }
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Set-Content -LiteralPath (Join-Path $dir 'memory.max') -Value $MaxVal
    Set-Content -LiteralPath (Join-Path $dir 'memory.swap.max') -Value $SwapVal
    Set-Content -LiteralPath (Join-Path $dir 'memory.events') -Value "low 0`nhigh 0`nmax 0`noom 0`noom_kill $OomKills`noom_group_kill 0"
    $proc = Join-Path $Root 'proc_cgroup'
    Set-Content -LiteralPath $proc -Value "0::/$RelPath"
    [pscustomobject]@{ Dir = $dir; ProcFile = $proc; EventsFile = (Join-Path $dir 'memory.events') }
}

Test-Case 'Find-OuterMemoryCgroup matches when memory.max <= cap and memory.swap.max == 0' {
    $dir = New-TestTempDir 'cg-match'
    $cap = 4L * 1024 * 1024 * 1024
    $cg = New-FakeCgroupTree -Root $dir -RelPath 'user.slice/stile.scope' -MaxVal "$cap" -SwapVal '0' -OomKills 2
    $found = Find-OuterMemoryCgroup -CapBytes $cap -ProcCgroupPath $cg.ProcFile -CgroupRoot $dir
    Assert-True ($null -ne $found)
    Assert-Equal $cg.Dir $found.Dir
    Assert-Equal $cap $found.MemoryMaxBytes
    Assert-Equal 0L $found.MemorySwapMaxBytes
    Assert-Equal $cg.EventsFile $found.EventsFile
}

Test-Case 'Find-OuterMemoryCgroup rejects unlimited, larger cap, or nonzero swap' {
    $dir = New-TestTempDir 'cg-reject'
    $cap = 4L * 1024 * 1024 * 1024
    $cg1 = New-FakeCgroupTree -Root (Join-Path $dir 't1') -RelPath 'a.scope' -MaxVal 'max' -SwapVal '0'
    Assert-True ($null -eq (Find-OuterMemoryCgroup -CapBytes $cap -ProcCgroupPath $cg1.ProcFile -CgroupRoot (Join-Path $dir 't1')))
    $cg2 = New-FakeCgroupTree -Root (Join-Path $dir 't2') -RelPath 'a.scope' -MaxVal "$(8L * 1024 * 1024 * 1024)" -SwapVal '0'
    Assert-True ($null -eq (Find-OuterMemoryCgroup -CapBytes $cap -ProcCgroupPath $cg2.ProcFile -CgroupRoot (Join-Path $dir 't2')))
    $cg3 = New-FakeCgroupTree -Root (Join-Path $dir 't3') -RelPath 'a.scope' -MaxVal "$cap" -SwapVal 'max'
    Assert-True ($null -eq (Find-OuterMemoryCgroup -CapBytes $cap -ProcCgroupPath $cg3.ProcFile -CgroupRoot (Join-Path $dir 't3')))
    $cg4 = New-FakeCgroupTree -Root (Join-Path $dir 't4') -RelPath 'a.scope' -MaxVal "$cap" -SwapVal '1024'
    Assert-True ($null -eq (Find-OuterMemoryCgroup -CapBytes $cap -ProcCgroupPath $cg4.ProcFile -CgroupRoot (Join-Path $dir 't4')))
}

Test-Case 'Find-OuterMemoryCgroup walks up to an ancestor cgroup with the cap' {
    $dir = New-TestTempDir 'cg-walk'
    $cap = 4L * 1024 * 1024 * 1024
    $parent = New-FakeCgroupTree -Root $dir -RelPath 'user.slice/outer.scope' -MaxVal "$cap" -SwapVal '0'
    $child = New-FakeCgroupTree -Root $dir -RelPath 'user.slice/outer.scope/child' -MaxVal 'max' -SwapVal 'max'
    $found = Find-OuterMemoryCgroup -CapBytes $cap -ProcCgroupPath $child.ProcFile -CgroupRoot $dir
    Assert-True ($null -ne $found)
    Assert-Equal $parent.Dir $found.Dir
}

Test-Case 'Get-CgroupOomKills parses oom_kill and Resolve-LinuxCapMethod picks outer cgroup without calling stile' {
    $dir = New-TestTempDir 'cg-resolve'
    $cap = 4L * 1024 * 1024 * 1024
    $cg = New-FakeCgroupTree -Root $dir -RelPath 'stile.scope' -MaxVal "$cap" -SwapVal '0' -OomKills 5
    Assert-Equal 5 (Get-CgroupOomKills $cg.EventsFile)
    Assert-Equal 0 (Get-CgroupOomKills (Join-Path $dir 'missing.events'))
    $res = Resolve-LinuxCapMethod -CapBytes $cap -ProcCgroupPath $cg.ProcFile -CgroupRoot $dir
    Assert-Equal 'outer cgroup (MemoryMax + MemorySwapMax=0)' $res.Method
    Assert-Equal $cg.EventsFile $res.OuterCgroup.EventsFile
}

Test-Case 'Invoke-Measured finishes fast processes without a 250 ms polling floor' -LinuxOnly 'uses /bin/sh and taskset' {
    $dir = New-TestTempDir 'fast'
    $m = Invoke-Measured -Exe '/bin/sh' -Arguments @('-c', 'exit 0') `
        -StdoutFile (Join-Path $dir 'out.txt') -StderrFile (Join-Path $dir 'err.txt') `
        -KillAfterMs 10000 -Cpus 1 -CapMethod 'outer cgroup (MemoryMax + MemorySwapMax=0)' -IdleSampleSeconds 0
    Assert-Equal 0 $m.ExitCode
    Assert-False $m.StoppedAtLimit
    Assert-True ($m.WallMs -lt 100) "expected WallMs < 100 for instant exit, got $($m.WallMs)"
}

Test-Case 'Invoke-Measured samples RSS every ~250 ms on longer runs and tracks oom_kill delta' -LinuxOnly 'uses /bin/sh and /proc/<pid>/status' {
    $dir = New-TestTempDir 'long-oom'
    $evFile = Join-Path $dir 'memory.events'
    Set-Content -LiteralPath $evFile -Value "low 0`noom_kill 2`n"
    # Baseline oom_kill = 2 stays 2 -> not an OOM kill.
    $m1 = Invoke-Measured -Exe '/bin/sh' -Arguments @('-c', 'sleep 0.6') `
        -StdoutFile (Join-Path $dir 'out1.txt') -StderrFile (Join-Path $dir 'err1.txt') `
        -KillAfterMs 10000 -Cpus 1 -CapMethod 'outer cgroup (MemoryMax + MemorySwapMax=0)' `
        -OuterCgroupEvents $evFile -IdleSampleSeconds 0
    Assert-Equal 0 $m1.ExitCode
    Assert-Equal 0 $m1.OomKills
    Assert-False $m1.HitCap
    Assert-True ($m1.AvgMb -gt 0 -and $m1.PeakMb -gt 0) "expected positive AvgMb/PeakMb, got $($m1.AvgMb)/$($m1.PeakMb)"
    Assert-True ($m1.WallMs -ge 550 -and $m1.WallMs -lt 1000) "expected WallMs around 600 ms, got $($m1.WallMs)"

    # Baseline oom_kill = 2 increments to 3 during the run -> OomKills = 1, HitCap = true.
    $m2 = Invoke-Measured -Exe '/bin/sh' -Arguments @('-c', "sleep 0.15; printf 'low 0\noom_kill 3\n' > '$evFile'") `
        -StdoutFile (Join-Path $dir 'out2.txt') -StderrFile (Join-Path $dir 'err2.txt') `
        -KillAfterMs 10000 -Cpus 1 -CapMethod 'outer cgroup (MemoryMax + MemorySwapMax=0)' `
        -OuterCgroupEvents $evFile -IdleSampleSeconds 0
    Assert-Equal 1 $m2.OomKills
    Assert-True $m2.HitCap
}

Test-Case 'Invoke-Measured stops at KillAfterMs without running the full child duration' -LinuxOnly 'uses /bin/sh' {
    $dir = New-TestTempDir 'kill'
    $m = Invoke-Measured -Exe '/bin/sh' -Arguments @('-c', 'sleep 5') `
        -StdoutFile (Join-Path $dir 'out.txt') -StderrFile (Join-Path $dir 'err.txt') `
        -KillAfterMs 150 -Cpus 1 -CapMethod 'outer cgroup (MemoryMax + MemorySwapMax=0)' -IdleSampleSeconds 0
    Assert-True $m.StoppedAtLimit
    Assert-False $m.HitCap
    # Kill($true) walks /proc on Linux (~150 ms), so total is KillAfterMs + tree-kill, well below sleep 5.
    Assert-True ($m.WallMs -ge 140 -and $m.WallMs -lt 1000) "expected kill around 150 ms (+ tree-kill), got $($m.WallMs)"
}

Test-Case 'Invoke-Measured exits promptly across multiple 25 ms poll ticks without a 250 ms floor' -LinuxOnly 'uses /bin/sh' {
    $dir = New-TestTempDir 'mid-fast'
    $m = Invoke-Measured -Exe '/bin/sh' -Arguments @('-c', 'sleep 0.06') `
        -StdoutFile (Join-Path $dir 'out.txt') -StderrFile (Join-Path $dir 'err.txt') `
        -KillAfterMs 10000 -Cpus 1 -CapMethod 'outer cgroup (MemoryMax + MemorySwapMax=0)' -IdleSampleSeconds 0
    Assert-Equal 0 $m.ExitCode
    Assert-True ($m.WallMs -ge 55 -and $m.WallMs -lt 180) "expected WallMs around 60-90 ms (< 180 ms), got $($m.WallMs)"
}

Test-Case 'compare-hermitcrab -PanGlossOnly under outer cgroup measures fast stub under 100 ms and reports outer cgroup' -LinuxOnly 'tests Linux outer cgroup + taskset end-to-end' {
    $dir = New-TestTempDir 'e2e'
    New-Item -ItemType Directory "$dir/bl", "$dir/out/tools/pangloss-v0.0.0" | Out-Null
    Set-Content "$dir/g.xml" '<g/>'
    Set-Content "$dir/w.txt" "aa`nbb"
    $gHash = (Get-FileHash "$dir/g.xml" -Algorithm SHA256).Hash.ToLowerInvariant()
    $wBytes = [Text.UTF8Encoding]::new($false).GetBytes("aa`nbb`n")
    $wHash = ([BitConverter]::ToString([Security.Cryptography.SHA256]::HashData($wBytes)) -replace '-', '').ToLowerInvariant()
    Set-Content "$dir/bl/m.tsv" "index`tparses`tms`n0`t1`t5`n1`t1`t5"
    $entry = @{
        machineVersion = '3.9.8'; grammar = 'g'; grammarSha256 = $gHash; wordsSha256 = $wHash; wordsTotal = 2; wordsAttempted = 2
        harness = 'h'; date = '2026-12-14'; file = 'm.tsv'
        row = @{
            grammar = 'g'; engine = 'HermitCrab'; version = '3.9.8'; row = 'comparator'; comparator = 'hermitcrab'; cpus = '1'
            words_total = '2'; words_attempted = '2'; words_finished = '2'; words_errored = '0'; wall_ms = '500'; load_ms = '100'; parse_ms = '400'
            exit_code = '0'; final = 'True'; stopped_at_limit = 'False'; avg_mb = '10'; peak_mb = '10'; hit_memory_cap = 'False'
            gc_ms = '0'; parses = '2'; load_before = '0'; load_after = '0'; contested = 'False'; note = ''
        }
    }
    ConvertTo-Json -Depth 6 @{ entries = @($entry) } | Set-Content "$dir/bl/baseline.json"
    ConvertTo-Json @(@{ name = 'g'; project = 'g.xml'; words = 'w.txt'; comparator = 'hermitcrab' }) | Set-Content "$dir/list.json"
    $stub = @"
#!/usr/bin/env bash
out=""
while [ `$# -gt 0 ]; do
  if [ "`$1" = "--out" ]; then out="`$2"; shift 2; else shift; fi
done
printf '0\taa\t1\tok\tx\n1\tbb\t1\tok\tx\n' > "`$out"
printf 'LOADTIME\ttotal_ms=1\n' >&2
exit 0
"@
    $stubPath = "$dir/out/tools/pangloss-v0.0.0/pangloss-linux-x64"
    [IO.File]::WriteAllText($stubPath, ($stub -replace "`r`n", "`n"), [Text.UTF8Encoding]::new($false))
    & chmod +x $stubPath

    $script = Join-Path $PSScriptRoot 'compare-hermitcrab.ps1'
    $run = {
        & pwsh -NoProfile -File $script -Grammars "$dir/list.json" -PanGlossOnly -Baseline "$dir/bl" `
            -MachineVersion 3.9.8 -PanGlossVersion v0.0.0 -TimeLimit 1m -Cpus 1 -OutDir "$dir/out" -MaxForeignCores 99 -MaxLoad 99
    }
    $cap = Find-OuterMemoryCgroup -CapBytes (4L * 1024 * 1024 * 1024)
    if ($null -ne $cap) {
        & $run | Out-Null
    } elseif (Get-Command stile -ErrorAction SilentlyContinue) {
        & stile run --class normal --memory-max 4096M -- pwsh -NoProfile -File $script -Grammars "$dir/list.json" -PanGlossOnly -Baseline "$dir/bl" `
            -MachineVersion 3.9.8 -PanGlossVersion v0.0.0 -TimeLimit 1m -Cpus 1 -OutDir "$dir/out" -MaxForeignCores 99 -MaxLoad 99 | Out-Null
    } else {
        & $run | Out-Null
    }
    Assert-Equal 0 $LASTEXITCODE
    $rows = Import-Csv "$dir/out/results.csv"
    $pg = $rows | Where-Object { $_.engine -eq 'PanGloss' } | Select-Object -First 1
    Assert-True ($null -ne $pg)
    Assert-True ([int64]$pg.wall_ms -lt 100) "expected fast stub wall_ms < 100, got $($pg.wall_ms)"
    if ($null -ne $cap -or (Get-Command stile -ErrorAction SilentlyContinue)) {
        $md = Get-Content -Raw "$dir/out/results.md"
        Assert-True ($md -match [regex]::Escape('outer cgroup (MemoryMax + MemorySwapMax=0)')) "expected outer cgroup in results.md"
    }
}

Test-Case 'compare-hermitcrab -PanGlossOnly handles a baseline entry without a per-word TSV (StrictMode)' -LinuxOnly 'tests Linux stub binary end-to-end' {
    $dir = New-TestTempDir 'no-tsv'
    New-Item -ItemType Directory "$dir/bl", "$dir/out/tools/pangloss-v0.0.0" | Out-Null
    Set-Content "$dir/g.xml" '<g/>'
    Set-Content "$dir/w.txt" "aa`nbb`ncc"
    $gHash = (Get-FileHash "$dir/g.xml" -Algorithm SHA256).Hash.ToLowerInvariant()
    $wBytes = [Text.UTF8Encoding]::new($false).GetBytes("aa`nbb`ncc`n")
    $wHash = ([BitConverter]::ToString([Security.Cryptography.SHA256]::HashData($wBytes)) -replace '-', '').ToLowerInvariant()
    $entry = @{
        machineVersion = '3.8.1'; grammar = 'g'; grammarSha256 = $gHash; wordsSha256 = $wHash; wordsTotal = 3; wordsAttempted = 2
        harness = 'h'; date = '2026-12-14'; file = ''
        row = @{
            grammar = 'g'; engine = 'HermitCrab'; version = '3.8.1'; row = 'comparator'; comparator = 'hermitcrab'; cpus = '1'
            words_total = '3'; words_attempted = '2'; words_finished = '1'; words_errored = '0'; wall_ms = '500'; load_ms = '100'; parse_ms = '400'
            exit_code = '137'; final = 'False'; stopped_at_limit = 'False'; avg_mb = '10'; peak_mb = '10'; hit_memory_cap = 'True'
            gc_ms = '0'; parses = '1'; load_before = '0'; load_after = '0'; contested = 'False'; note = ''
        }
    }
    ConvertTo-Json -Depth 6 @{ entries = @($entry) } | Set-Content "$dir/bl/baseline.json"
    ConvertTo-Json @(@{ name = 'g'; project = 'g.xml'; words = 'w.txt'; comparator = 'hermitcrab' }) | Set-Content "$dir/list.json"
    $stub = @"
#!/usr/bin/env bash
out=""
while [ `$# -gt 0 ]; do
  if [ "`$1" = "--out" ]; then out="`$2"; shift 2; else shift; fi
done
printf '0\taa\t1\tok\tx\n1\tbb\t1\tok\tx\n' > "`$out"
printf 'LOADTIME\ttotal_ms=1\n' >&2
exit 0
"@
    $stubPath = "$dir/out/tools/pangloss-v0.0.0/pangloss-linux-x64"
    [IO.File]::WriteAllText($stubPath, ($stub -replace "`r`n", "`n"), [Text.UTF8Encoding]::new($false))
    & chmod +x $stubPath

    $script = Join-Path $PSScriptRoot 'compare-hermitcrab.ps1'
    & pwsh -NoProfile -File $script -Grammars "$dir/list.json" -PanGlossOnly -Baseline "$dir/bl" `
        -MachineVersion 3.8.1 -PanGlossVersion v0.0.0 -TimeLimit 1m -Cpus 1 -OutDir "$dir/out" -MaxForeignCores 99 -MaxLoad 99 | Out-Null
    Assert-Equal 0 $LASTEXITCODE
    $rows = Import-Csv "$dir/out/results.csv"
    $pg = $rows | Where-Object { $_.engine -eq 'PanGloss' } | Select-Object -First 1
    Assert-True ($null -ne $pg)
    Assert-Equal 'matched' $pg.row
    Assert-True ($pg.note -match 'no word-by-word join') "expected no-join note, got: $($pg.note)"
}

Test-Case 'compare-hermitcrab -PanGlossOnly excludes unfinished and errored baseline words from the join summary' -LinuxOnly 'tests Linux stub binary end-to-end' {
    $dir = New-TestTempDir 'join-status'
    New-Item -ItemType Directory "$dir/bl", "$dir/out/tools/pangloss-v0.0.0" | Out-Null
    Set-Content "$dir/g.xml" '<g/>'
    Set-Content "$dir/w.txt" "aa`nbb`ncc`ndd"
    $gHash = (Get-FileHash "$dir/g.xml" -Algorithm SHA256).Hash.ToLowerInvariant()
    $wBytes = [Text.UTF8Encoding]::new($false).GetBytes("aa`nbb`ncc`ndd`n")
    $wHash = ([BitConverter]::ToString([Security.Cryptography.SHA256]::HashData($wBytes)) -replace '-', '').ToLowerInvariant()
    Set-Content "$dir/bl/m.tsv" "index`tparses`tms`tstatus`n0`t1`t5`tok`n1`t0`t2`tok`n2`t-`t0`tunfinished`n3`t-`t1`terrored"
    $entry = @{
        machineVersion = '3.9.8'; grammar = 'g'; grammarSha256 = $gHash; wordsSha256 = $wHash; wordsTotal = 4; wordsAttempted = 4
        harness = 'h'; date = '2026-12-14'; file = 'm.tsv'
        row = @{
            grammar = 'g'; engine = 'HermitCrab'; version = '3.9.8'; row = 'comparator'; comparator = 'hermitcrab'; cpus = '1'
            words_total = '4'; words_attempted = '4'; words_finished = '2'; words_errored = '1'; wall_ms = '500'; load_ms = '100'; parse_ms = '400'
            exit_code = '0'; final = 'True'; stopped_at_limit = 'True'; avg_mb = '10'; peak_mb = '10'; hit_memory_cap = 'False'
            gc_ms = '0'; parses = '1'; load_before = '0'; load_after = '0'; contested = 'False'; note = ''
        }
    }
    ConvertTo-Json -Depth 6 @{ entries = @($entry) } | Set-Content "$dir/bl/baseline.json"
    ConvertTo-Json @(@{ name = 'g'; project = 'g.xml'; words = 'w.txt'; comparator = 'hermitcrab' }) | Set-Content "$dir/list.json"
    $stub = @"
#!/usr/bin/env bash
out=""
while [ `$# -gt 0 ]; do
  if [ "`$1" = "--out" ]; then out="`$2"; shift 2; else shift; fi
done
printf '0\taa\t1\tok\tx\n1\tbb\t1\tok\t-\n2\tcc\t1\tok\tx\n3\tdd\t1\tok\tx;y\n' > "`$out"
printf 'LOADTIME\ttotal_ms=1\n' >&2
exit 0
"@
    $stubPath = "$dir/out/tools/pangloss-v0.0.0/pangloss-linux-x64"
    [IO.File]::WriteAllText($stubPath, ($stub -replace "`r`n", "`n"), [Text.UTF8Encoding]::new($false))
    & chmod +x $stubPath

    $script = Join-Path $PSScriptRoot 'compare-hermitcrab.ps1'
    & pwsh -NoProfile -File $script -Grammars "$dir/list.json" -PanGlossOnly -Baseline "$dir/bl" `
        -MachineVersion 3.9.8 -PanGlossVersion v0.0.0 -TimeLimit 1m -Cpus 1 -OutDir "$dir/out" -MaxForeignCores 99 -MaxLoad 99 | Out-Null
    Assert-Equal 0 $LASTEXITCODE
    $pg = @(Import-Csv "$dir/out/results.csv") | Where-Object { $_.engine -eq 'PanGloss' -and $_.row -eq 'matched' } | Select-Object -First 1
    Assert-True ($pg.note -match '2 of 4 words finished by both \(Machine unfinished: 1, errored: 1\); same parse count on 2, Machine more on 0, PanGloss more on 0') $pg.note
    $joinLines = @(Get-Content "$dir/out/g/join.tsv")
    Assert-Equal "index`tmachine_status`tmachine_parses`tmachine_ms`tpangloss_status`tpangloss_parses`tpangloss_ms" $joinLines[0]
    Assert-Equal "2`tunfinished`t`t0`tok`t1`t1" $joinLines[3]
    Assert-Equal "3`terrored`t`t1`tok`t2`t1" $joinLines[4]
}

Test-Case 'Invoke-Measured reports the processor time of the process, not its wall time' -LinuxOnly 'uses python3 and /proc/self/stat' {
    $dir = New-TestTempDir 'cpu'
    foreach ($case in @{ code = 'import time; time.sleep(0.6)'; min = 0; max = 300 }, @{ code = "import time`nwhile time.process_time() < 0.8: pass"; min = 780; max = 1200 }) {
        $m = Invoke-Measured -Exe 'python3' -Arguments @('-c', $case.code) -StdoutFile (Join-Path $dir 'o') -StderrFile (Join-Path $dir 'e') `
            -KillAfterMs 30000 -Cpus 1 -CapMethod 'outer cgroup (MemoryMax + MemorySwapMax=0)' -IdleSampleSeconds 0
        Assert-True ($m.CpuMs -ge $case.min -and $m.CpuMs -le $case.max) "CpuMs $($m.CpuMs), wanted $($case.min) to $($case.max)"
    }
}

# A -PanGlossOnly run where Machine stopped after 2 of 4 words, against a stub whose parse-only run reports $Ms of parse
# time and gives the second word the status $Status. Machine had 2 cores and 600 s of parsing.
function Invoke-ParseOnlyStubRun([string]$name, [string]$Status) {
    $dir = New-TestTempDir $name
    New-Item -ItemType Directory "$dir/bl", "$dir/out/tools/pangloss-v0.0.0" | Out-Null
    Set-Content "$dir/g.xml" '<g/>'
    Set-Content "$dir/w.txt" "aa`nbb`ncc`ndd"
    $gHash = (Get-FileHash "$dir/g.xml" -Algorithm SHA256).Hash.ToLowerInvariant()
    $wBytes = [Text.UTF8Encoding]::new($false).GetBytes("aa`nbb`ncc`ndd`n")
    $wHash = ([BitConverter]::ToString([Security.Cryptography.SHA256]::HashData($wBytes)) -replace '-', '').ToLowerInvariant()
    $entry = @{
        machineVersion = '3.8.1'; grammar = 'g'; grammarSha256 = $gHash; wordsSha256 = $wHash; wordsTotal = 4; wordsAttempted = 2
        harness = 'h'; date = '2026-12-14'; file = ''
        row = @{
            grammar = 'g'; engine = 'HermitCrab'; version = '3.8.1'; row = 'comparator'; comparator = 'hermitcrab'; cpus = '2'
            words_total = '4'; words_attempted = '2'; words_finished = '0'; words_errored = '0'; wall_ms = '600100'; load_ms = '100'; parse_ms = '600000'
            exit_code = '0'; final = 'True'; stopped_at_limit = 'True'; avg_mb = '10'; peak_mb = '10'; hit_memory_cap = 'False'
            gc_ms = '0'; parses = '0'; load_before = '0'; load_after = '0'; contested = 'False'; note = ''
        }
    }
    ConvertTo-Json -Depth 6 @{ entries = @($entry) } | Set-Content "$dir/bl/baseline.json"
    ConvertTo-Json @(@{ name = 'g'; project = 'g.xml'; words = 'w.txt'; comparator = 'hermitcrab' }) | Set-Content "$dir/list.json"
    $stub = @"
#!/usr/bin/env python3
import sys, os
a = sys.argv
words = open(a[3]).read().split()
only = a[3].endswith('words-parse-only.txt')
if only: assert a[a.index('--threads') + 1] == '2' and len(os.sched_getaffinity(0)) == 2
status = lambda i: '$Status' if only and i == 1 else 'ok'
with open(a[a.index('--out') + 1], 'w') as f:
    f.write(''.join(f'{i}\t{w}\t1\t{status(i)}\tx\n' for i, w in enumerate(words)))
ms = 1
if only:
    count = os.path.join(os.path.dirname(a[3]), 'n')
    n = int(open(count).read()) if os.path.exists(count) else 0
    open(count, 'w').write(str(n + 1))
    ms = [84, 80, 82, 76, 78][n]
sys.stderr.write('LOADTIME\ttotal_ms=1\n')
sys.stderr.write(f'PARSEELAPSED\tengine=default\telapsed_ms={ms}.000\n')
"@
    $stubPath = "$dir/out/tools/pangloss-v0.0.0/pangloss-linux-x64"
    [IO.File]::WriteAllText($stubPath, ($stub -replace "`r`n", "`n"), [Text.UTF8Encoding]::new($false))
    & chmod +x $stubPath
    & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'compare-hermitcrab.ps1') -Grammars "$dir/list.json" -PanGlossOnly -Baseline "$dir/bl" `
        -MachineVersion 3.8.1 -PanGlossVersion v0.0.0 -TimeLimit 2m -Cpus 2 -OutDir "$dir/out" -MaxForeignCores 99 -MaxLoad 99 | Out-Null
    Assert-Equal 0 $LASTEXITCODE
    $rows = @(Import-Csv "$dir/out/results.csv")
    Assert-Equal 'comparator,matched,parse-only' (($rows | ForEach-Object row) -join ',')
    [pscustomobject]@{ Row = $rows[2]; Cmp = $rows[0]; Words = @(Get-Content "$dir/out/g/words-parse-only.txt"); Md = Get-Content -Raw "$dir/out/results.md" }
}

Test-Case 'the parse-only row is one pass over the tried words with the median of five parse times' -LinuxOnly 'tests Linux stub binary end-to-end' {
    $r = Invoke-ParseOnlyStubRun 'po-ok' 'SKIPPED'
    Assert-Equal 'aa bb' ($r.Words -join ' ')
    Assert-Equal '2' $r.Row.cpus
    Assert-Equal '2' $r.Row.words_total
    Assert-Equal '80' $r.Row.parse_ms
    Assert-Equal '5' $r.Row.runs
    Assert-Equal '0.1' $r.Row.parse_spread
    Assert-True ($r.Md -match 'g: on the same 2 words PanGloss is \*\*at least 7,500') $r.Md
}

Test-Case 'a word PanGloss gave up on claims nothing' -LinuxOnly 'tests Linux stub binary end-to-end' {
    $r = Invoke-ParseOnlyStubRun 'po-cap' 'CAP'
    Assert-Equal '1' $r.Row.words_gave_up
    Assert-True ($r.Md -match 'g: no claim \(PanGloss gave up') $r.Md
}

Test-Case 'Get-ReleaseAssetSha256 reads the digest GitHub records and refuses an asset without one' {
    $hex = 'ab' * 32
    $release = [pscustomobject]@{ tag_name = 'v1.0.0'; assets = @(
            [pscustomobject]@{ name = 'pangloss-linux-x64'; digest = "sha256:$hex" }
            [pscustomobject]@{ name = 'pangloss-win-x64.exe'; digest = $null }) }
    Assert-Equal $hex (Get-ReleaseAssetSha256 $release 'pangloss-linux-x64')
    foreach ($name in 'pangloss-win-x64.exe', 'pangloss-osx-x64') {
        $message = ''
        try { Get-ReleaseAssetSha256 $release $name | Out-Null } catch { $message = "$_" }
        Assert-True ($message -match 'sha256 digest') "expected a refusal for $name, got: $message"
    }
}

Write-TestSummary
