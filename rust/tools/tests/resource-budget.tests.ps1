# Covers memory admission and concurrency budgeting without querying real memory or starting a process.
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

# --- Test-MemoryReserve: the hard spawn gate ---

Test-Case 'plenty of available memory is Ok' {
    $r = Test-MemoryReserve -AvailableGB 40 -MinFreeGB 8
    Assert-True $r.Ok $r.Detail
    Assert-Equal 40 $r.AvailableGB
}

Test-Case 'available memory below the reserve is rejected' {
    $r = Test-MemoryReserve -AvailableGB 3 -MinFreeGB 8
    Assert-False $r.Ok 'a machine under the memory reserve must not start a build'
}

Test-Case 'available memory exactly at the reserve is Ok (>=, not >)' {
    $r = Test-MemoryReserve -AvailableGB 8 -MinFreeGB 8
    Assert-True $r.Ok $r.Detail
}

Test-Case 'unknown available memory does not block the build' {
    # A [double] parameter would coerce $null to 0.0, making "could not measure" indistinguishable from "nothing left".
    $r = Test-MemoryReserve -AvailableGB $null -MinFreeGB 8
    Assert-True $r.Ok 'an unqueryable memory counter must not itself fail the preflight'
    Assert-Equal $null $r.AvailableGB
}

Test-Case 'default reserve is used when -MinFreeGB is not passed' {
    $floor = Get-SpawnFloorGB
    $ok = Test-MemoryReserve -AvailableGB ($floor + 10)
    $notOk = Test-MemoryReserve -AvailableGB ($floor - 1)
    Assert-True $ok.Ok
    Assert-False $notOk.Ok
}

# --- Proportional sizing: a flat threshold is either too low on a big box or blocks a small one. ---

Test-Case 'the reserve scales with installed memory instead of being a flat number' {
    $small = Get-InteractiveReserveGB -TotalGB 16
    $big = Get-InteractiveReserveGB -TotalGB 64
    Assert-True ($small -lt $big) "reserve must scale (16GB machine got $small, 64GB got $big)"
}

Test-Case 'the spawn floor is a flat 2GB regardless of installed memory' {
    # A local model holding tens of GB must not stop a build that needs ~2GB to start.
    $old = $env:PANGLOSS_MIN_FREE_MEM_GB
    try {
        Remove-Item Env:PANGLOSS_MIN_FREE_MEM_GB -ErrorAction SilentlyContinue
        Assert-Equal 2 (Get-SpawnFloorGB -TotalGB 16)
        Assert-Equal 2 (Get-SpawnFloorGB -TotalGB 64)
        Assert-True (Test-MemoryReserve -AvailableGB 3).Ok 'a build with 3GB available must be admitted'
    } finally {
        if ($null -ne $old) { $env:PANGLOSS_MIN_FREE_MEM_GB = $old }
    }
}

Test-Case 'the reserve is clamped at both ends' {
    # Nothing worth reserving on a tiny box; no point hoarding tens of GB on a huge one.
    Assert-Equal $script:InteractiveReserveFloorGB (Get-InteractiveReserveGB -TotalGB 4)
    Assert-Equal $script:InteractiveReserveCeilingGB (Get-InteractiveReserveGB -TotalGB 512)
}

Test-Case 'an unmeasurable machine gets the floor, not the ceiling' {
    # Guessing high would refuse builds on an unmeasurable machine.
    Assert-Equal $script:InteractiveReserveFloorGB (Get-InteractiveReserveGB -TotalGB $null)
}

# --- Get-MemoryProcessBudget: available memory -> a concurrency number ---

Test-Case 'budget subtracts the reserve before dividing' {
    # 40 available - 8 reserve = 32 usable; at 4GB/process that is 8, NOT 10.
    $n = Get-MemoryProcessBudget -AvailableGB 40 -PerProcessGB 4 -ReserveGB 8 -MaxConcurrent 1
    Assert-Equal 8 $n 'the interactive reserve must be withheld, not handed to the build'
}

Test-Case 'budget divides by MaxConcurrent so two slots together stay inside the reserve' {
    $one = Get-MemoryProcessBudget -AvailableGB 40 -PerProcessGB 4 -ReserveGB 8 -MaxConcurrent 1
    $two = Get-MemoryProcessBudget -AvailableGB 40 -PerProcessGB 4 -ReserveGB 8 -MaxConcurrent 2
    Assert-Equal 8 $one
    Assert-Equal 4 $two 'each of two permitted builds must be sized for the case where both run'
}

Test-Case 'budget floors at 1, never 0' {
    # The honest answer past this point is "one at a time"; a 0 would report as a setting meaning "cannot run".
    $n = Get-MemoryProcessBudget -AvailableGB 9 -PerProcessGB 4 -ReserveGB 8 -MaxConcurrent 2
    Assert-Equal 1 $n
}

Test-Case 'budget never goes negative when available is under the reserve' {
    $n = Get-MemoryProcessBudget -AvailableGB 2 -PerProcessGB 4 -ReserveGB 8 -MaxConcurrent 1
    Assert-Equal 1 $n 'usable memory must clamp at 0, not go negative and produce a negative budget'
}

Test-Case 'unknown available memory yields no opinion (null), not a fabricated cap' {
    $n = Get-MemoryProcessBudget -AvailableGB $null -PerProcessGB 4 -ReserveGB 8 -MaxConcurrent 1
    Assert-Equal $null $n 'an unmeasurable machine must not silently clamp concurrency'
}

Test-Case 'a nonsensical per-process allowance yields no opinion rather than a divide-by-zero' {
    Assert-Equal $null (Get-MemoryProcessBudget -AvailableGB 40 -PerProcessGB 0 -ReserveGB 8)
    Assert-Equal $null (Get-MemoryProcessBudget -AvailableGB 40 -PerProcessGB -1 -ReserveGB 8)
}

# --- Get-MemoryPerProcessGB: fat-LTO linking is the outlier that took the machine down ---

Test-Case 'fat-LTO builds assume a heavier per-job allowance than thin-LTO ones' {
    $thin = Get-MemoryPerProcessGB
    $fat = Get-MemoryPerProcessGB -FatLto
    Assert-True ($fat -gt $thin) "fat-LTO linking holds a whole dependency graph's IR in one address space; it must not be sized like a per-crate codegen (thin=$thin fat=$fat)"
}

Test-Case 'the fat-LTO allowance actually narrows concurrency where the thin one would not' {
    $thinN = Get-MemoryProcessBudget -AvailableGB 36 -PerProcessGB (Get-MemoryPerProcessGB) -ReserveGB 8 -MaxConcurrent 1
    $fatN = Get-MemoryProcessBudget -AvailableGB 36 -PerProcessGB (Get-MemoryPerProcessGB -FatLto) -ReserveGB 8 -MaxConcurrent 1
    Assert-True ($fatN -lt $thinN) "the fat-LTO allowance must bind sooner than the thin one (thin=$thinN fat=$fatN)"
}

Test-Case 'an idle machine is NOT throttled: the gate costs nothing when memory is free' {
    # Memory is injected and sized from this host's cores-only cap, so the verdict cannot depend on the WSL memory cap or on load.
    $cpu = Get-CargoJobBudget -MaxConcurrent 2
    $reserve = Get-InteractiveReserveGB -TotalGB 64
    foreach ($perProc in @((Get-MemoryPerProcessGB), (Get-MemoryPerProcessGB -FatLto), $script:MemoryPerTestProcessGB)) {
        $idle = $reserve + $perProc * 2 * $cpu
        $n = Get-MemoryProcessBudget -AvailableGB $idle -PerProcessGB $perProc -ReserveGB $reserve -MaxConcurrent 2
        $r = Resolve-ConcurrencyBudget -CpuBudget $cpu -MemoryBudget $n
        Assert-Equal 'cpu' $r.Bound "with ${idle}GB available, a ${perProc}GB/process budget must not narrow the cores-only cap (cpu=$cpu memory=$n)"
    }
}

Test-Case 'a machine under real pressure IS throttled below the cores-only cap' {
    # The half that does the protecting: same budgets, but most memory is already spoken for by something else.
    $cpu = Get-CargoJobBudget -MaxConcurrent 2
    # Pressure is relative to this machine's cores: leave room for one process fewer than they allow.
    if ($cpu -le 1) { throw "cores-only cap is $cpu, so no memory pressure can bind below it; this host cannot exercise the case" }
    $reserve = Get-InteractiveReserveGB -TotalGB 64
    foreach ($perProc in @((Get-MemoryPerProcessGB), (Get-MemoryPerProcessGB -FatLto), $script:MemoryPerTestProcessGB)) {
        $available = $reserve + $perProc * 2 * ($cpu - 1)
        $n = Get-MemoryProcessBudget -AvailableGB $available -PerProcessGB $perProc -ReserveGB $reserve -MaxConcurrent 2
        $r = Resolve-ConcurrencyBudget -CpuBudget $cpu -MemoryBudget $n
        Assert-Equal 'memory' $r.Bound "with only ${available}GB available, a ${perProc}GB/process budget must bind before the cores-only cap (cpu=$cpu memory=$n)"
    }
}

Test-Case 'test processes are assumed heavier than a thin-LTO compile job' {
    # A test process here can be a whole grammar compile; a rustc under thin LTO cannot.
    Assert-True ($script:MemoryPerTestProcessGB -gt $script:MemoryPerCompileJobGB)
}

# --- Resolve-ConcurrencyBudget: which constraint won, and does the record say so ---

Test-Case 'the lower of the cpu and memory budgets wins, and reports memory as the binder' {
    $r = Resolve-ConcurrencyBudget -CpuBudget 7 -MemoryBudget 3
    Assert-Equal 3 $r.Value
    Assert-Equal 'memory' $r.Bound
}

Test-Case 'a roomy machine stays cpu-bound' {
    $r = Resolve-ConcurrencyBudget -CpuBudget 7 -MemoryBudget 20
    Assert-Equal 7 $r.Value
    Assert-Equal 'cpu' $r.Bound
}

Test-Case 'equal budgets are reported as cpu-bound, not memory-bound' {
    # Strictly-less-than, so an incidental tie does not claim memory forced a number it did not.
    $r = Resolve-ConcurrencyBudget -CpuBudget 7 -MemoryBudget 7
    Assert-Equal 7 $r.Value
    Assert-Equal 'cpu' $r.Bound
}

Test-Case 'unmeasurable memory falls back to the cpu budget rather than to 1' {
    $r = Resolve-ConcurrencyBudget -CpuBudget 7 -MemoryBudget $null
    Assert-Equal 7 $r.Value
    Assert-Equal 'cpu' $r.Bound
}

Test-Case 'an explicit override is never narrowed by either budget' {
    # An explicit -Jobs/-TestThreads means the operator knows better; overriding it would make the printed number a lie.
    $r = Resolve-ConcurrencyBudget -CpuBudget 16 -MemoryBudget 2 -Explicit
    Assert-Equal 16 $r.Value
    Assert-Equal 'explicit' $r.Bound
}

Test-Case 'the run pool is reserved out of the build job budget, not handed out twice' {
    # Both pools draw on ONE core budget, so a build sized as if the run pool did not exist oversubscribes the machine.
    $withRuns = Get-CargoJobBudget -MaxConcurrent 2 -RunSlots 4 -RunThreadsPerSlot 1
    $withoutRuns = Get-CargoJobBudget -MaxConcurrent 2 -RunSlots 0
    Assert-True ($withRuns -le $withoutRuns) "reserving a run pool must never RAISE the build budget ($withRuns vs $withoutRuns)"
    if ([Environment]::ProcessorCount -ge 12) {
        Assert-True ($withRuns -lt $withoutRuns) "on a machine with cores to spare the reserve must actually bite ($withRuns vs $withoutRuns)"
    }
}

Test-Case 'Get-PgDefaultJobs accounts for concurrent build slots, run slots, and null memory' {
    $oldMin = $env:PANGLOSS_MIN_FREE_MEM_GB
    try {
        $env:PANGLOSS_MIN_FREE_MEM_GB = '2'
        $single = Get-PgDefaultJobs -AvailableMemGB 64 -PerJobMemGB 1.5 -MaxConcurrent 1 -RunSlots 0
        $shared = Get-PgDefaultJobs -AvailableMemGB 64 -PerJobMemGB 1.5 -MaxConcurrent 2 -RunSlots 4
        Assert-True ($shared -le $single) "shared slots must never raise default jobs ($shared vs $single)"
        if ([Environment]::ProcessorCount -ge 12) {
            Assert-True ($shared -lt $single) "shared slots must narrow default jobs ($shared vs $single)"
        }
        # Reserve=2GB, Available=6.5GB -> usable=4.5GB: MaxConcurrent=1 allows 3 (clamped >=2 by CPU), MaxConcurrent=2 allows 1.
        $memSingle = Get-PgDefaultJobs -AvailableMemGB 6.5 -PerJobMemGB 1.5 -MaxConcurrent 1 -RunSlots 0
        $memShared = Get-PgDefaultJobs -AvailableMemGB 6.5 -PerJobMemGB 1.5 -MaxConcurrent 2 -RunSlots 4
        Assert-True ($memShared -lt $memSingle) "memory-bound shared slots must narrow default jobs ($memShared vs $memSingle)"
        $nullMem = Get-PgDefaultJobs -AvailableMemGB $null -PerJobMemGB 1.5 -MaxConcurrent 2 -RunSlots 4
        Assert-Equal (Get-CargoJobBudget -MaxConcurrent 2 -RunSlots 4) $nullMem 'null available memory falls back to cpu budget'
    } finally { $env:PANGLOSS_MIN_FREE_MEM_GB = $oldMin }
    $pg = Get-Content -Raw "$PSScriptRoot\..\pg.ps1"
    Assert-True ($pg -match 'Get-PgDefaultJobs -AvailableMemGB \$availableMemGB -PerJobMemGB \$perJobMemGB -MaxConcurrent \$MaxConcurrent -RunSlots \$runSlots') 'pg.ps1 passes slot widths'
}


Test-Case 'low memory has its own exit code, distinct from low disk' {
    Assert-Equal 17 $script:ExitCodeLowMemory
    Assert-True ($script:ExitCodeLowMemory -ne $script:ExitCodeLowDisk) 'two failures with different recoveries must not share a code'
}

Test-Case 'Get-AvailableMemoryGB answers with a plausible number or null, and never throws' {
    # The one test that touches the real machine; asserts only the contract, not any particular value.
    $avail = Get-AvailableMemoryGB
    $total = Get-TotalMemoryGB
    if ($null -ne $avail) {
        Assert-True ($avail -gt 0) "available memory must be positive when measurable (got $avail)"
        if ($null -ne $total) {
            Assert-True ($avail -le $total) "available ($avail GB) cannot exceed installed ($total GB)"
        }
    }
}
Write-TestSummary
