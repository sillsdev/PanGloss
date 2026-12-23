<#
  .DESCRIPTION
  Covers: finding, building and caching the C# conformance driver (rust/tools/_common.ps1 and
  _conformance-driver.ps1), which oracle-conformance.ps1 runs.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

Test-Case 'default Machine checkouts carry no drive letters off Windows and the miss names platform paths' {
    $previousCheckouts = $env:PANGLOSS_MACHINE_CHECKOUTS
    try {
        $env:PANGLOSS_MACHINE_CHECKOUTS = $null
        $defaults = @(Get-DefaultMachineCheckouts)
        Assert-True ($defaults.Count -ge 1) 'at least one default checkout'
        if (-not $IsWindows) {
            Assert-True (-not ($defaults -match '^[A-Za-z]:\\')) "no drive-letter default on this platform: $defaults"
            $miss = Find-PinMatchedConformanceDriver -PinCommit ('0' * 40)
            Assert-False $miss.Ok 'no driver for an unknown pin'
            Assert-True ($miss.Detail -notmatch '\\') "the miss detail uses no backslashes: $($miss.Detail)"
        }
    } finally { $env:PANGLOSS_MACHINE_CHECKOUTS = $previousCheckouts }
}

Test-Case 'default Machine checkout is the main clone sibling from a worktree, including a nested branch dir' {
    if ($IsWindows) { return }  # the Windows list is fixed paths
    $temp = New-TestTempDir -Prefix 'pg-machine-default'
    try {
        $clone = Join-Path $temp 'PanGloss'
        New-Item -ItemType Directory -Force -Path $clone | Out-Null
        & git -C $clone init --quiet
        & git -C $clone -c user.name=t -c user.email=t@t commit --quiet --allow-empty -m x
        $expected = Join-Path $temp 'machine'
        Assert-Equal $expected @(Get-DefaultMachineCheckouts -RepoRoot $clone)[0] 'main clone'
        $flat = Join-Path (Join-Path $temp 'PanGloss.worktrees') 'wt'
        $nested = Join-Path (Join-Path (Join-Path $temp 'PanGloss.worktrees') 'fix') 'foo'
        & git -C $clone worktree add --quiet -b wt1 $flat
        & git -C $clone worktree add --quiet -b fix/foo $nested
        Assert-Equal $expected @(Get-DefaultMachineCheckouts -RepoRoot $flat)[0] 'flat worktree'
        Assert-Equal $expected @(Get-DefaultMachineCheckouts -RepoRoot $nested)[0] 'nested worktree'
    } finally { Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue }
}

Test-Case 'pin-matched driver is found through Join-Path paths in a pin-named worktree' {
    $temp = New-TestTempDir -Prefix 'pg-pin-driver-neutral'
    $previousCheckouts = $env:PANGLOSS_MACHINE_CHECKOUTS
    try {
        $checkout = Join-Path $temp 'machine'
        New-Item -ItemType Directory -Force -Path $checkout | Out-Null
        & git -C $checkout init --quiet
        & git -C $checkout -c user.name=t -c user.email=t@t commit --quiet --allow-empty -m pin
        $pin = (& git -C $checkout rev-parse HEAD).Trim()
        $wt = Join-Path (Join-Path $checkout '.worktrees') "pin-$pin"
        & git -C $checkout worktree add --quiet --detach $wt $pin
        $exe = [IO.Path]::Combine($wt, 'src', 'SIL.Machine.Morphology.HermitCrab.Conformance', 'bin', 'Release', 'net10.0', $(if ($IsWindows) { 'hc-conformance.exe' } else { 'hc-conformance' }))
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $exe) | Out-Null
        Set-Content -LiteralPath $exe -Value 'driver'
        [IO.File]::SetLastWriteTimeUtc($exe, [DateTime]::UtcNow.AddMinutes(1))
        $env:PANGLOSS_MACHINE_CHECKOUTS = $checkout
        $found = Find-PinMatchedConformanceDriver -PinCommit $pin
        Assert-True $found.Ok $found.Detail
        Assert-Equal ([IO.Path]::GetFullPath($exe)) $found.ExePath
    } finally {
        $env:PANGLOSS_MACHINE_CHECKOUTS = $previousCheckouts
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'pin-matched driver rejects a canonical wrong-HEAD candidate and accepts a matching worktree' {
    $temp = New-TestTempDir -Prefix 'pg-pin-driver-test'
    $previousCheckouts = $env:PANGLOSS_MACHINE_CHECKOUTS
    try {
        $checkout = Join-Path $temp 'machine'
        New-Item -ItemType Directory -Force -Path $checkout | Out-Null
        & git init --quiet $checkout
        Assert-Equal 0 $LASTEXITCODE 'initialize the temporary Machine checkout'
        & git -C $checkout config user.name 'PanGloss Test'
        Assert-Equal 0 $LASTEXITCODE 'configure the temporary Git identity'
        & git -C $checkout config user.email 'pangloss-test@example.invalid'
        Assert-Equal 0 $LASTEXITCODE 'configure the temporary Git identity'
        New-Item -ItemType Directory -Force -Path (Join-Path $checkout 'src') | Out-Null
        Set-Content -LiteralPath (Join-Path $checkout 'src\source.cs') -Value 'class Source { }'
        & git -C $checkout add src/source.cs
        Assert-Equal 0 $LASTEXITCODE 'stage the temporary source'
        & git -C $checkout commit --quiet -m 'pin commit'
        Assert-Equal 0 $LASTEXITCODE 'commit the requested pin'
        $pinCommit = (& git -C $checkout rev-parse HEAD).Trim()
        Assert-Equal 0 $LASTEXITCODE 'read the requested pin'

        Set-Content -LiteralPath (Join-Path $checkout 'src\source.cs') -Value 'class Source { int Changed; }'
        & git -C $checkout commit --all --quiet -m 'different driver commit'
        Assert-Equal 0 $LASTEXITCODE 'commit a different driver revision'
        $wrongCommit = (& git -C $checkout rev-parse HEAD).Trim()
        Assert-Equal 0 $LASTEXITCODE 'read the different revision'

        $canonical = Join-Path $checkout ".worktrees\pin-$pinCommit"
        & git -C $checkout worktree add --quiet --detach $canonical $wrongCommit
        Assert-Equal 0 $LASTEXITCODE 'create the misleading canonical candidate'
        $canonicalExe = Join-Path $canonical 'src\SIL.Machine.Morphology.HermitCrab.Conformance\bin\Release\net10.0\hc-conformance.exe'
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $canonicalExe) | Out-Null
        Set-Content -LiteralPath $canonicalExe -Value 'wrong-head driver'
        [IO.File]::SetLastWriteTimeUtc($canonicalExe, [DateTime]::UtcNow.AddMinutes(1))

        $env:PANGLOSS_MACHINE_CHECKOUTS = $checkout
        $wrongOnly = Find-PinMatchedConformanceDriver -PinCommit $pinCommit
        Assert-False $wrongOnly.Ok 'the pin-named directory must not admit a binary from another HEAD'

        $matching = Join-Path $temp 'matching-worktree'
        & git -C $checkout worktree add --quiet --detach $matching $pinCommit
        Assert-Equal 0 $LASTEXITCODE 'create a matching registered worktree'
        $matchingExe = Join-Path $matching 'src\SIL.Machine.Morphology.HermitCrab.Conformance\bin\Release\net10.0\hc-conformance.exe'
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $matchingExe) | Out-Null
        Set-Content -LiteralPath $matchingExe -Value 'matching driver'
        [IO.File]::SetLastWriteTimeUtc($matchingExe, [DateTime]::UtcNow.AddMinutes(1))

        $withMatching = Find-PinMatchedConformanceDriver -PinCommit $pinCommit
        Assert-True $withMatching.Ok 'a registered worktree at the requested pin must remain usable'
        Assert-Equal ([IO.Path]::GetFullPath($matchingExe)) $withMatching.ExePath 'the wrong-HEAD candidate must be skipped'

        & git -C $checkout worktree remove --force $canonical
        Assert-Equal 0 $LASTEXITCODE 'remove the mismatched worktree'
        & git -C $checkout worktree remove --force $matching
        Assert-Equal 0 $LASTEXITCODE 'remove the matching worktree'
        & git -C $checkout checkout --quiet --detach $pinCommit
        Assert-Equal 0 $LASTEXITCODE 'move the checkout itself to the requested pin'
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $canonicalExe) | Out-Null
        Set-Content -LiteralPath $canonicalExe -Value 'not a worktree driver'
        [IO.File]::SetLastWriteTimeUtc($canonicalExe, [DateTime]::UtcNow.AddMinutes(1))
        $notWorktree = Find-PinMatchedConformanceDriver -PinCommit $pinCommit
        Assert-False $notWorktree.Ok 'a plain pin-named directory must not inherit its parent checkout HEAD'
    } finally {
        $env:PANGLOSS_MACHINE_CHECKOUTS = $previousCheckouts
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'pin-matched driver accepts the platform binary name and a miss names every name it searched' {
    $temp = New-TestTempDir -Prefix 'pg-pin-driver-name-test'
    $previousCheckouts = $env:PANGLOSS_MACHINE_CHECKOUTS
    try {
        $checkout = Join-Path $temp 'machine'
        New-Item -ItemType Directory -Force -Path (Join-Path $checkout 'src') | Out-Null
        & git init --quiet $checkout
        Assert-Equal 0 $LASTEXITCODE 'initialize the temporary Machine checkout'
        & git -C $checkout config user.name 'PanGloss Test'
        & git -C $checkout config user.email 'pangloss-test@example.invalid'
        Set-Content -LiteralPath (Join-Path $checkout 'src\source.cs') -Value 'class Source { }'
        & git -C $checkout add src/source.cs
        & git -C $checkout commit --quiet -m 'pin commit'
        Assert-Equal 0 $LASTEXITCODE 'commit the requested pin'
        $pinCommit = (& git -C $checkout rev-parse HEAD).Trim()
        $env:PANGLOSS_MACHINE_CHECKOUTS = $checkout
        $binDir = Join-Path $checkout 'src\SIL.Machine.Morphology.HermitCrab.Conformance\bin\Release\net10.0'

        $missing = Find-PinMatchedConformanceDriver -PinCommit $pinCommit
        Assert-False $missing.Ok 'no stub exists yet'
        Assert-True ($missing.Detail -match [regex]::Escape('hc-conformance.exe')) 'the miss names the .exe it searched for'
        Assert-True ($missing.Detail -match [regex]::Escape($checkout)) 'the build failure names the whole single checkout, not its first character'
        if ($IsLinux -or $IsMacOS) {
            Assert-True ($missing.Detail -match 'hc-conformance or hc-conformance\.exe') 'the miss names the native name it searched for'
            Assert-True ($missing.Detail -match [regex]::Escape((Join-Path $binDir 'hc-conformance'))) 'the miss lists the native-name path it probed'
        }

        New-Item -ItemType Directory -Force -Path $binDir | Out-Null
        $nativeName = if ($IsLinux -or $IsMacOS) { 'hc-conformance' } else { 'hc-conformance.exe' }
        $stub = Join-Path $binDir $nativeName
        Set-Content -LiteralPath $stub -Value 'platform-named driver'
        [IO.File]::SetLastWriteTimeUtc($stub, [DateTime]::UtcNow.AddMinutes(1))
        $found = Find-PinMatchedConformanceDriver -PinCommit $pinCommit
        Assert-True $found.Ok "a driver named $nativeName at the pin must be found"
        Assert-Equal ([IO.Path]::GetFullPath($stub)) $found.ExePath 'the platform-named stub is the one returned'
    } finally {
        $env:PANGLOSS_MACHINE_CHECKOUTS = $previousCheckouts
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'pin-matched driver is found after an earlier candidate directory failed its git probe' {
    $temp = New-TestTempDir -Prefix 'pg-pin-driver-stale-exit-test'
    $previousCheckouts = $env:PANGLOSS_MACHINE_CHECKOUTS
    try {
        $checkout = Join-Path $temp 'machine'
        New-Item -ItemType Directory -Force -Path (Join-Path $checkout 'src') | Out-Null
        & git init --quiet $checkout
        & git -C $checkout config user.name 'PanGloss Test'
        & git -C $checkout config user.email 'pangloss-test@example.invalid'
        Set-Content -LiteralPath (Join-Path $checkout 'src\source.cs') -Value 'class Source { }'
        & git -C $checkout add src/source.cs
        & git -C $checkout commit --quiet -m 'pin commit'
        Assert-Equal 0 $LASTEXITCODE 'commit the requested pin'
        $pinCommit = (& git -C $checkout rev-parse HEAD).Trim()
        $nativeName = if ($IsLinux -or $IsMacOS) { 'hc-conformance' } else { 'hc-conformance.exe' }
        $relative = 'src\SIL.Machine.Morphology.HermitCrab.Conformance\bin\Release\net10.0'

        # The first checkout is not a git repository, so git exits non-zero for its pin-named stub before the real one is probed.
        $plain = Join-Path $temp 'plain'
        $plainBin = Join-Path (Join-Path $plain ".worktrees\pin-$pinCommit") $relative
        New-Item -ItemType Directory -Force -Path $plainBin | Out-Null
        $realBin = Join-Path $checkout $relative
        New-Item -ItemType Directory -Force -Path $realBin | Out-Null
        foreach ($stub in (Join-Path $plainBin $nativeName), (Join-Path $realBin $nativeName)) {
            Set-Content -LiteralPath $stub -Value 'driver'
            [IO.File]::SetLastWriteTimeUtc($stub, [DateTime]::UtcNow.AddMinutes(1))
        }

        $env:PANGLOSS_MACHINE_CHECKOUTS = "$plain;$checkout"
        $found = Find-PinMatchedConformanceDriver -PinCommit $pinCommit
        Assert-True $found.Ok 'a failed git probe of an earlier candidate must not reject the matching worktree'
        Assert-Equal ([IO.Path]::GetFullPath((Join-Path $realBin $nativeName))) $found.ExePath 'the registered checkout at the pin is the one returned'
    } finally {
        $env:PANGLOSS_MACHINE_CHECKOUTS = $previousCheckouts
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'driver cache builds from a submodule export, survives bin cleanup, and rebuilds stale metadata' {
    $temp = New-TestTempDir -Prefix 'pg-driver-cache'
    $previousCheckouts = $env:PANGLOSS_MACHINE_CHECKOUTS
    $previousCache = $env:PANGLOSS_CONFORMANCE_DRIVER_CACHE
    $publisher = ${function:Invoke-ConformanceDriverPublish}
    try {
        $upstream = Join-Path $temp 'upstream'
        $repo = Join-Path $temp 'super'
        $project = 'src/SIL.Machine.Morphology.HermitCrab.Conformance/driver.csproj'
        New-Item -ItemType Directory -Force -Path (Split-Path (Join-Path $upstream $project)), $repo | Out-Null
        Set-Content (Join-Path $upstream $project) '<Project />'
        & git -C $upstream init --quiet
        & git -C $upstream add .
        & git -C $upstream -c user.name=t -c user.email=t@t commit --quiet -m pin
        $pin = (& git -C $upstream rev-parse HEAD).Trim()
        & git -C $repo init --quiet
        & git -C $repo -c protocol.file.allow=always submodule add --quiet $upstream machine
        Assert-Equal 0 $LASTEXITCODE 'create a real submodule source'
        $env:PANGLOSS_MACHINE_CHECKOUTS = Join-Path $temp 'absent'
        $env:PANGLOSS_CONFORMANCE_DRIVER_CACHE = Join-Path $temp 'cache'
        $script:publishCount = 0
        function Invoke-ConformanceDriverPublish {
            param($Project, $Output, $Jobs)
            Assert-Equal 4 $Jobs
            Assert-True (Test-Path $Project) 'export includes the project'
            Assert-False ($Project.StartsWith($repo)) 'never build inside a registered source'
            $script:publishCount++
            Set-Content (Join-Path $Output @(Get-ConformanceDriverFileNames)[0]) 'published driver'
            Set-Content (Join-Path $Output 'dependency.dll') 'dependency'
        }
        $first = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-True $first.Ok $first.Detail
        Assert-Equal 1 $script:publishCount 'cache miss publishes once'
        Assert-True (Test-Path (Join-Path (Split-Path $first.ExePath) 'dependency.dll')) 'whole publish output retained'
        Assert-False (Test-Path (Join-Path $repo 'machine/src/SIL.Machine.Morphology.HermitCrab.Conformance/bin')) 'no source bin created'
        $second = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-True $second.Ok $second.Detail
        Assert-Equal 1 $script:publishCount 'cache hit does not publish'
        foreach ($field in 'Pin', 'SourceTree', 'Platform', 'Overrides') {
            $manifestPath = Join-Path (Split-Path $first.ExePath) 'source.json'
            $manifest = Get-Content $manifestPath -Raw | ConvertFrom-Json
            $manifest.$field = 'stale'
            $manifest | ConvertTo-Json | Set-Content $manifestPath
            $rebuilt = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
            Assert-True $rebuilt.Ok $rebuilt.Detail
        }
        Assert-Equal 5 $script:publishCount 'wrong pin, source hash, platform and overrides each rebuild'
        Remove-Item $first.ExePath
        Assert-True (Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo).Ok 'missing apphost rebuilds'
        Assert-Equal 6 $script:publishCount
        Remove-Item $env:PANGLOSS_CONFORMANCE_DRIVER_CACHE -Recurse -Force
        Set-Content (Join-Path $repo "machine/$project") 'dirty'
        $dirty = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-False $dirty.Ok 'dirty submodule cannot supply a build'
        Assert-Equal 6 $script:publishCount 'dirty source never invokes publisher'
        & git -C (Join-Path $repo 'machine') checkout -- $project
        function Invoke-ConformanceDriverPublish { param($Project, $Output, $Jobs) throw 'synthetic build error' }
        $failed = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-False $failed.Ok 'failed publish is never admitted'
        Assert-True ($failed.Detail -match 'synthetic build error') 'failure explains the publish error'
        Assert-False (Test-Path (Join-Path $env:PANGLOSS_CONFORMANCE_DRIVER_CACHE "$pin/source.json")) 'failure publishes no manifest'
        function Invoke-ConformanceDriverPublish { param($Project, $Output, $Jobs) }
        $empty = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-False $empty.Ok 'zero-exit publish without an apphost cannot succeed'
        Assert-True ($empty.Detail -match 'no conformance apphost') 'missing output is named'
        $bin = Join-Path $repo 'machine/src/SIL.Machine.Morphology.HermitCrab.Conformance/bin/Release/net10.0'
        New-Item -ItemType Directory -Force -Path $bin | Out-Null
        $exe = Join-Path $bin @(Get-ConformanceDriverFileNames)[0]
        Set-Content $exe 'prebuilt submodule driver'
        [IO.File]::SetLastWriteTimeUtc($exe, [DateTime]::UtcNow.AddMinutes(1))
        $prebuilt = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-True $prebuilt.Ok $prebuilt.Detail
        Assert-Equal ([IO.Path]::GetFullPath($exe)) $prebuilt.ExePath 'a prebuilt submodule driver is discoverable'
        [IO.File]::SetLastWriteTimeUtc($exe, [DateTime]::UnixEpoch)
        $stale = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-False $stale.Ok 'an older-than-HEAD submodule binary is refused'
        Assert-True ($stale.Detail -match 'older than its HEAD') 'stale binary is identified'
        [IO.File]::SetLastWriteTimeUtc($exe, [DateTime]::UtcNow.AddMinutes(1))
        Set-Content (Join-Path $repo "machine/$project") 'dirty'
        $dirtyBinary = Find-PinMatchedConformanceDriver -PinCommit $pin -RepoRoot $repo
        Assert-False $dirtyBinary.Ok 'a dirty submodule binary is refused'
    } finally {
        ${function:Invoke-ConformanceDriverPublish} = $publisher
        $env:PANGLOSS_MACHINE_CHECKOUTS = $previousCheckouts
        $env:PANGLOSS_CONFORMANCE_DRIVER_CACHE = $previousCache
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test-Case 'driver publish limits jobs, suppresses build-time suite fetch, and restores its environment on failure' {
    $savedEnter = ${function:Enter-ResourceSlot}
    $savedExit = ${function:Exit-ResourceSlot}
    $savedMemory = ${function:Test-MemoryReserve}
    $savedSuite = $env:HC_CONFORMANCE_SUITE
    try {
        function Enter-ResourceSlot { param($Pool, $MaxConcurrent, $TimeoutSeconds) return 'test-slot' }
        function Exit-ResourceSlot { param($Slot) $script:releasedDriverSlot = $Slot }
        function Test-MemoryReserve { param($AvailableGB) return @{ Ok = $true } }
        function dotnet {
            Assert-Contains $args '-maxcpucount:4' 'dotnet receives the job limit'
            Assert-True ([bool]($args -match '^-p:CustomAfterMicrosoftCommonTargets=.+conformance-driver-overrides\.targets$')) 'dotnet receives the package override'
            Assert-True ([bool]$env:HC_CONFORMANCE_SUITE) 'build never tries to clone the fixture suite'
            $global:LASTEXITCODE = 1
            'synthetic publish failure'
        }
        $env:HC_CONFORMANCE_SUITE = $null
        $script:releasedDriverSlot = $null
        $message = ''
        try { Invoke-ConformanceDriverPublish -Project 'driver.csproj' -Output 'unused' -Jobs 4 }
        catch { $message = $_.Exception.Message }
        Assert-True ($message -match 'synthetic publish failure') 'failed dotnet invocation is reported'
        Assert-Equal 'test-slot' $script:releasedDriverSlot 'failed publish releases its build slot'
        Assert-False ([bool]$env:HC_CONFORMANCE_SUITE) 'temporary suite override is removed'
    } finally {
        ${function:Enter-ResourceSlot} = $savedEnter
        ${function:Exit-ResourceSlot} = $savedExit
        ${function:Test-MemoryReserve} = $savedMemory
        $env:HC_CONFORMANCE_SUITE = $savedSuite
        Remove-Item function:dotnet -ErrorAction SilentlyContinue
    }
}

Write-TestSummary
