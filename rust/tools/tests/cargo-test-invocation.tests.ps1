. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

function Get-LegacyCargoTestInvocation {
    param(
        [string]$Mode,
        [bool]$UseNextest,
        [bool]$DebugProfile,
        [int]$TestThreads,
        [string]$Package = '',
        [string]$TestTarget = '',
        [string]$Filter = '',
        [bool]$FailFast = $false,
        [string]$HarnessModule = '',
        [string[]]$ExtraArgs = @()
    )

    $args = @()
    switch ($Mode) {
        'quick' {
            if ($UseNextest) {
                $args += @('nextest', 'run', '--lib', '--bins', '--test-threads', "$TestThreads")
                if (-not $DebugProfile) { $args += @('--cargo-profile', 'pg-test-opt') }
            } else {
                $args += @('test', '--lib', '--bins')
                if (-not $DebugProfile) { $args += @('--profile', 'pg-test-opt') }
            }
        }
        'test' {
            if ($UseNextest) {
                $args += @('nextest', 'run', '--test-threads', "$TestThreads")
                if (-not $DebugProfile) { $args += @('--cargo-profile', 'pg-test-opt') }
            } else {
                $args += 'test'
                if (-not $DebugProfile) { $args += @('--profile', 'pg-test-opt') }
            }
        }
        'corpus-test' {
            if ($UseNextest) {
                $args += @('nextest', 'run', '--run-ignored', 'all', '--test-threads', "$TestThreads")
                if (-not $DebugProfile) { $args += @('--cargo-profile', 'pg-test-opt') }
            } else {
                $args += 'test'
                if (-not $DebugProfile) { $args += @('--profile', 'pg-test-opt') }
            }
        }
        'conformance-test' {
            if ($UseNextest) {
                $args += @('nextest', 'run', '--test-threads', "$TestThreads")
                if (-not $DebugProfile) { $args += @('--cargo-profile', 'pg-test-opt') }
            } else {
                $args += 'test'
                if (-not $DebugProfile) { $args += @('--profile', 'pg-test-opt') }
            }
        }
    }

    $args += '--locked'
    if ($Package) { $args += @('-p', $Package) }
    if ($TestTarget) { $args += @('--test', $TestTarget) }

    if (-not $UseNextest -and -not $FailFast -and $ExtraArgs -notcontains '--no-fail-fast') { $args += '--no-fail-fast' }
    if ($UseNextest) {
        if ((-not $FailFast) -and ($ExtraArgs -notcontains '--no-fail-fast')) { $args += '--no-fail-fast' }
        if ($HarnessModule) {
            $expr = "test(/^$HarnessModule`::/)"
            if ($Filter) { $expr += " & test($Filter)" }
            $args += @('-E', $expr)
        } elseif ($Filter) {
            $args += $Filter
        }
        if (($Mode -eq 'corpus-test') -and ($ExtraArgs -notcontains '--no-capture')) { $args += '--no-capture' }
    } else {
        $trailing = @()
        if ($Filter) { $trailing += $Filter } elseif ($HarnessModule) { $trailing += "$HarnessModule`::" }
        if ($Mode -in @('quick', 'test', 'corpus-test', 'conformance-test')) { $trailing += @('--test-threads', "$TestThreads") }
        if ($Mode -eq 'corpus-test') { $trailing += @('--nocapture', '--include-ignored') }
        if ($trailing.Count -gt 0) { $args += @('--') + $trailing }
    }
    if ($ExtraArgs) { $args += $ExtraArgs }

    [PSCustomObject]@{
        CargoArgs   = @($args)
        RunnerLabel = if ($UseNextest) { 'nextest' } else { 'cargo test' }
    }
}

Test-Case 'shared cargo test invocation preserves the current argument arrays across the mode matrix' {
    $modes = @('quick', 'test', 'corpus-test', 'conformance-test')
    $cases = 0
    foreach ($mode in $modes) {
        foreach ($useNextest in @($false, $true)) {
            foreach ($debugProfile in @($false, $true)) {
                foreach ($filter in @('', 'needle')) {
                    foreach ($testTarget in @('', 'target')) {
                        foreach ($harnessModule in @('', 'module')) {
                            $expected = Get-LegacyCargoTestInvocation -Mode $mode -UseNextest $useNextest `
                                -DebugProfile $debugProfile -TestThreads 3 -Package 'pg-foma' -TestTarget $testTarget `
                                -Filter $filter -HarnessModule $harnessModule
                            $actual = Get-CargoTestInvocation -Mode $mode -UseNextest $useNextest `
                                -DebugProfile $debugProfile -TestThreads 3 -Package 'pg-foma' -TestTarget $testTarget `
                                -Filter $filter -HarnessModule $harnessModule
                            Assert-Equal ($expected.CargoArgs -join "`0") ($actual.CargoArgs -join "`0") "$mode nextest=$useNextest debug=$debugProfile filter=[$filter] target=[$testTarget] harness=[$harnessModule]"
                            Assert-Equal $expected.RunnerLabel $actual.RunnerLabel "$mode runner label"
                            $cases++
                        }
                    }
                }
            }
        }
    }

    foreach ($case in @(
        @{ Mode = 'test'; UseNextest = $true; DebugProfile = $false; FailFast = $true; ExtraArgs = @('--no-fail-fast') }
        @{ Mode = 'corpus-test'; UseNextest = $true; DebugProfile = $true; ExtraArgs = @('--no-capture') }
        @{ Mode = 'corpus-test'; UseNextest = $false; DebugProfile = $false; Filter = 'needle' }
        @{ Mode = 'conformance-test'; UseNextest = $false; DebugProfile = $true; Package = ''; TestTarget = 'target'; HarnessModule = 'module' }
    )) {
        $expected = Get-LegacyCargoTestInvocation @case -TestThreads 1
        $actual = Get-CargoTestInvocation @case -TestThreads 1
        Assert-Equal ($expected.CargoArgs -join "`0") ($actual.CargoArgs -join "`0") "edge case $($case.Mode)"
        Assert-Equal $expected.RunnerLabel $actual.RunnerLabel "edge runner label $($case.Mode)"
    }
    Assert-Equal 128 $cases 'the mode × runner × profile × filter × target × harness matrix must be complete'
}

Test-Case 'both runners report all failures by default, with cargo flag before the harness separator' {
    foreach ($mode in @('quick', 'test', 'corpus-test', 'conformance-test')) {
        foreach ($nextest in @($false, $true)) {
            $inv = Get-CargoTestInvocation -Mode $mode -UseNextest:$nextest -DebugProfile:$false -TestThreads 1 -Package pg-parse
            Assert-Contains $inv.CargoArgs '--no-fail-fast' "$mode runner=$nextest must continue after a failure"
            if (-not $nextest) {
                Assert-True ([array]::IndexOf($inv.CargoArgs, '--no-fail-fast') -lt [array]::IndexOf($inv.CargoArgs, '--')) 'Cargo must receive the flag, not libtest'
            }
            $fast = Get-CargoTestInvocation -Mode $mode -UseNextest:$nextest -DebugProfile:$false -TestThreads 1 -Package pg-parse -FailFast:$true
            Assert-False ($fast.CargoArgs -contains '--no-fail-fast') '-FailFast explicitly requests early termination'
        }
    }
}

Test-Case 'ordinary test scope honors default-members and explicit workspace is opt-in' {
    $ordinary = Get-CargoTestInvocation -Mode test -UseNextest:$false -DebugProfile:$false -TestThreads 1
    Assert-False ($ordinary.CargoArgs -contains '--workspace') 'default members define the ordinary solution'
    $all = Get-CargoTestInvocation -Mode test -UseNextest:$false -DebugProfile:$false -TestThreads 1 -ExtraArgs @('--workspace')
    Assert-Contains $all.CargoArgs '--workspace' 'explicit lab-wide scope remains available'
}

Test-Case 'plain cargo test sends extra Cargo flags before the runner separator' {
    $cargoFlags = Get-CargoTestInvocation -Mode test -UseNextest:$false -DebugProfile:$false `
        -TestThreads 2 -Package pg-cli -Filter readiness_measurement `
        -ExtraArgs @('--features', 'pg-cli/foma-tools')
    $separator = [array]::IndexOf($cargoFlags.CargoArgs, '--')
    $feature = [array]::IndexOf($cargoFlags.CargoArgs, '--features')
    Assert-True ($feature -ge 0 -and $feature -lt $separator) 'Cargo must receive the feature before libtest args'

    $runnerFlags = Get-CargoTestInvocation -Mode test -UseNextest:$false -DebugProfile:$false `
        -TestThreads 2 -Package pg-cli -Filter readiness_measurement `
        -ExtraArgs @('--features', 'pg-cli/foma-tools', '--', '--nocapture')
    $separator = [array]::IndexOf($runnerFlags.CargoArgs, '--')
    $feature = [array]::IndexOf($runnerFlags.CargoArgs, '--features')
    $nocapture = [array]::IndexOf($runnerFlags.CargoArgs, '--nocapture')
    Assert-True ($feature -ge 0 -and $feature -lt $separator) 'Cargo feature must remain before the runner separator'
    Assert-True ($nocapture -gt $separator) 'libtest flags must follow the runner separator'
}

Test-Case 'nextest maps libtest ignored flags to --run-ignored and plain cargo test keeps them' {
    $only = Get-CargoTestInvocation -Mode test -UseNextest:$true -DebugProfile:$false -TestThreads 1 -ExtraArgs @('--', '--ignored')
    $i = [array]::IndexOf($only.CargoArgs, '--run-ignored')
    Assert-True ($i -ge 0 -and $only.CargoArgs[$i + 1] -eq 'ignored-only') '--ignored selects ignored-only'
    Assert-False ($only.CargoArgs -contains '--ignored') 'the libtest spelling must not reach nextest'
    Assert-False ($only.CargoArgs -contains '--') 'an emptied runner separator is dropped'
    $all = Get-CargoTestInvocation -Mode test -UseNextest:$true -DebugProfile:$false -TestThreads 1 -ExtraArgs @('--include-ignored')
    $i = [array]::IndexOf($all.CargoArgs, '--run-ignored')
    Assert-True ($i -ge 0 -and $all.CargoArgs[$i + 1] -eq 'all') '--include-ignored selects all'
    $corpus = Get-CargoTestInvocation -Mode corpus-test -UseNextest:$true -DebugProfile:$false -TestThreads 1 -ExtraArgs @('--include-ignored')
    Assert-Equal 1 @($corpus.CargoArgs | Where-Object { $_ -eq '--run-ignored' }).Count 'corpus-test already runs ignored; no duplicate'
    $plain = Get-CargoTestInvocation -Mode test -UseNextest:$false -DebugProfile:$false -TestThreads 1 -ExtraArgs @('--', '--ignored')
    Assert-Contains $plain.CargoArgs '--ignored' 'plain cargo test passes --ignored to libtest'
}

Test-Case 'both runners are locked' {
    foreach ($nextest in @($false, $true)) {
        $inv = Get-CargoTestInvocation -Mode test -UseNextest:$nextest -DebugProfile:$false -TestThreads 1
        Assert-Contains $inv.CargoArgs '--locked' "runner nextest=$nextest"
    }
}

Test-Case 'the doctest companion run keeps scope and drops nextest-only flags' {
    $doc = Get-DoctestInvocation -DebugProfile:$false -TestThreads 2 -Package pg-ffi -Filter needle `
        -ExtraArgs @('--run-ignored', 'all', '--features', 'x')
    Assert-Equal 'test|--doc|--locked|--profile|pg-test-opt|-p|pg-ffi|--features|x|--no-fail-fast|--|needle|--test-threads|2' ($doc -join '|') 'doctest args'
}

Test-Case 'the compile-only form inserts --no-run after the runner subcommand and keeps every other argument' {
    $nextest = Get-CargoTestInvocation -Mode test -UseNextest $true -DebugProfile $false -TestThreads 2 -Package pg-parse -Filter needle
    $co = @(Get-CompileOnlyArgs -CargoArgs $nextest.CargoArgs)
    Assert-Equal 'nextest|run|--no-run' ($co[0..2] -join '|') 'nextest: --no-run follows `nextest run`'
    Assert-True (@($nextest.CargoArgs) -contains '--no-fail-fast') 'the run invocation carries --no-fail-fast'
    Assert-False ($co -contains '--no-fail-fast') 'nextest rejects --no-run with --no-fail-fast, so the compile form drops it'
    Assert-Equal ((@($nextest.CargoArgs) | Where-Object { $_ -ne '--no-fail-fast' }) -join ' ') ((@($co | Where-Object { $_ -ne '--no-run' })) -join ' ') 'nothing else changes'
    $plain = Get-CargoTestInvocation -Mode test -UseNextest $false -DebugProfile $false -TestThreads 2 -Package pg-parse -Filter needle
    $cp = @(Get-CompileOnlyArgs -CargoArgs $plain.CargoArgs)
    Assert-Equal 'test|--no-run' ($cp[0..1] -join '|') 'cargo test: --no-run follows `test`'
    Assert-True ([array]::IndexOf($cp, '--no-run') -lt [array]::IndexOf($cp, '--')) '--no-run must precede the libtest separator'
    $threw = $false
    try { $null = Get-CompileOnlyArgs -CargoArgs @('build', '--release') } catch { $threw = $true }
    Assert-True $threw 'a non-test invocation must be refused, not passed through'
}

Test-Case 'pg.ps1 releases the build slot between compiling and running tests' {
    $pg = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\pg.ps1')
    Assert-True ($pg -match '(?s)Get-CompileOnlyArgs.*?Exit-ResourceSlot -Slot \$sem.*?Enter-ResourceSlot -Pool ''run''.*?Invoke-ManagedProcess @invokeArgs') 'compile, release the build slot, take a run slot, then run'
}

$docWs = @(
    [PSCustomObject]@{ Name = 'pg-cli'; HasDoctests = $false },
    [PSCustomObject]@{ Name = 'pg-core'; HasDoctests = $true },
    [PSCustomObject]@{ Name = 'pg-ffi'; HasDoctests = $true }
)

Test-Case 'doctests are skipped when --package=<bin-only> is in ExtraArgs' {
    $doc = Get-DoctestInvocation -DebugProfile:$false -TestThreads 2 -ExtraArgs @('--package=pg-cli') -WorkspacePackages $docWs
    Assert-True ($null -eq $doc) 'no library package remains'
}

Test-Case 'doctests are skipped for -p <bin-only> in ExtraArgs' {
    $doc = Get-DoctestInvocation -DebugProfile:$false -TestThreads 2 -ExtraArgs @('-p', 'pg-cli') -WorkspacePackages $docWs
    Assert-True ($null -eq $doc) 'no library package remains'
}

Test-Case 'a mixed lib and bin package set keeps only the libraries' {
    $doc = Get-DoctestInvocation -DebugProfile:$true -TestThreads 2 -Package pg-core `
        -ExtraArgs @('-p', 'pg-cli', '--package=pg-ffi') -WorkspacePackages $docWs
    Assert-Equal 'test|--doc|--locked|-p|pg-core|-p|pg-ffi|--no-fail-fast|--|--test-threads|2' ($doc -join '|') 'libs only, no duplicates'
}

Test-Case 'an unscoped call with workspace packages runs every doctest' {
    $doc = Get-DoctestInvocation -DebugProfile:$true -TestThreads 2 -WorkspacePackages $docWs
    Assert-Equal 'test|--doc|--locked|--no-fail-fast|--|--test-threads|2' ($doc -join '|') 'no -p'
}

Test-Case '--package <bin-only> as separate tokens is skipped' {
    $doc = Get-DoctestInvocation -DebugProfile:$true -TestThreads 2 -ExtraArgs @('--package', 'pg-cli') -WorkspacePackages $docWs
    Assert-True ($null -eq $doc) 'skipped'
}

Test-Case '-p after -- is not a package scope' {
    $doc = Get-DoctestInvocation -DebugProfile:$true -TestThreads 2 -ExtraArgs @('--', '-p', 'pg-cli') -WorkspacePackages $docWs
    Assert-Equal 'test|--doc|--locked|--no-fail-fast|--|--test-threads|2' ($doc -join '|') 'unscoped'
}

Test-Case 'a glob or name@version spec passes through unfiltered' {
    $doc = Get-DoctestInvocation -DebugProfile:$true -TestThreads 2 -ExtraArgs @('-p', 'pg-*', '--package=pg-core@0.1.0', '-p', 'pg-cli') -WorkspacePackages $docWs
    Assert-Equal 'test|--doc|--locked|-p|pg-*|-p|pg-core@0.1.0|--no-fail-fast|--|--test-threads|2' ($doc -join '|') 'specs kept, bin-only dropped'
}

Test-Case '--workspace with a bin-only -p still runs the library doctests' {
    $doc = Get-DoctestInvocation -DebugProfile:$true -TestThreads 2 -ExtraArgs @('--workspace', '-p', 'pg-cli') -WorkspacePackages $docWs
    Assert-Equal 'test|--doc|--locked|--workspace|--no-fail-fast|--|--test-threads|2' ($doc -join '|') 'workspace kept, bin-only dropped'
}

Test-Case 'doctests drop pkg/feature entries of a bin-only package they no longer select' {
    $ws = @(
        [PSCustomObject]@{ Name = 'pg-cli'; HasDoctests = $false },
        [PSCustomObject]@{ Name = 'pg-foma'; HasDoctests = $true }
    )
    $doc = Get-DoctestInvocation -DebugProfile:$false -TestThreads 2 -WorkspacePackages $ws `
        -ExtraArgs @('--package=pg-foma', '--package=pg-cli', '--features', 'pg-cli/foma-tools', '--profile', 'ci')
    Assert-Equal 'test|--doc|--locked|--profile|pg-test-opt|-p|pg-foma|--no-fail-fast|--|--test-threads|2' ($doc -join '|') 'qualified feature of the dropped pg-cli must not reach cargo'
    $mixed = Get-DoctestInvocation -DebugProfile:$false -TestThreads 2 -WorkspacePackages $ws `
        -ExtraArgs @('--package=pg-foma', '--package=pg-cli', '--features', 'pg-cli/foma-tools,pg-foma/examples')
    Assert-Contains $mixed 'pg-foma/examples' 'features of selected packages stay'
    Assert-False (($mixed -join ' ') -match 'pg-cli/') 'dropped package features are removed'
}

Test-Case 'a package whose library turns doctests off is left out of the doctest run, by its manifest setting' {
    $rust = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
    $packages = @(Get-WorkspacePackages -RustRoot $rust -RepoRoot (Split-Path -Parent $rust))
    Assert-False ($packages | Where-Object Name -eq 'pg-ffi').HasDoctests 'pg-ffi sets doctest = false'
    Assert-True ($packages | Where-Object Name -eq 'pg-grammar').HasDoctests 'a library with the default keeps them'
}

$parseTestsRoot = Join-Path $PSScriptRoot '../../crates/pg-parse/tests'
Test-Case 'an absorbed test-file stem resolves to its harness and module' {
    $r = Resolve-HarnessTestTarget -TestsDir $parseTestsRoot -TestTarget 'csharp_port_affix_process'
    Assert-True ($null -ne $r) 'an absorbed stem must resolve'
    Assert-Equal 'integration::csharp_port_affix_process' $r.Module
    Assert-Equal 'lib' $r.Target 'src/lib.rs mounts the pg-parse harness'
    $cargo = Get-CargoTestInvocation -Mode test -UseNextest $true -DebugProfile $false -TestThreads 2 -Package pg-parse -TestTarget $r.Target -HarnessModule $r.Module
    Assert-Contains $cargo.CargoArgs '--lib'
}

Test-Case 'a stem of an integration-test harness resolves to that target' {
    $r = Resolve-HarnessTestTarget -TestsDir (Join-Path $PSScriptRoot '../../crates/pg-grammar/tests') -TestTarget 'merge_msas'
    Assert-Equal 'merge_msas' $r.Module
    Assert-True (Test-Path (Join-Path $PSScriptRoot "../../crates/pg-grammar/tests/harnesses/$($r.Target).rs")) 'the resolved target must be a harness'
    Assert-Equal $null (Resolve-HarnessTestTarget -TestsDir $parseTestsRoot -TestTarget 'no_such_test_file') 'an unabsorbed stem stays itself'
}

Write-TestSummary
