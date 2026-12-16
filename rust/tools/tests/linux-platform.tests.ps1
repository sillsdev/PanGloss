<#
  .DESCRIPTION
  Contract tests for the Linux managed-build adapter. These tests deliberately use the adapter's
  injected readers and process callback: they are runnable on Windows, never inspect this machine's
  cgroup or cache, and never start Cargo. The functions named below are the platform seam that
  _common.ps1 must provide when it dispatches at load time on Linux.

  This file is intentionally red until the Linux adapter exists. A missing function is a useful
  failure here; adding a Windows fallback would make the contract pass without proving Linux.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

# Runs on Windows too: uses the same importer with an explicit Linux platform for pure fixture tests, never dot-sourcing the adapter or letting the Windows implementation stand in.
$toolRoot = Split-Path $PSScriptRoot -Parent
$commonPath = Join-Path $toolRoot '_common.ps1'
$linuxImporter = Get-Command Import-PanGlossPlatformAdapter -CommandType Function -ErrorAction SilentlyContinue
$linuxAdapterImportResult = $null
$linuxAdapterImportError = ''
if ($linuxImporter) {
    try {
        $linuxAdapterImportResult = Import-PanGlossPlatformAdapter -Platform Linux -ToolRoot $toolRoot
    } catch {
        $linuxAdapterImportError = $_.Exception.Message
    }
}

function Assert-Throws {
    param(
        [Parameter(Mandatory)][scriptblock]$Body,
        [string]$Message = 'expected the operation to throw',
        [string]$CommandName = ''
    )
    if ($CommandName -and $null -eq (Get-Command $CommandName -CommandType Function -ErrorAction SilentlyContinue)) {
        throw "missing contract function: $CommandName"
    }
    $threw = $false
    try { & $Body } catch { $threw = $true }
    if (-not $threw) { throw $Message }
}

function New-FixtureFile {
    param([Parameter(Mandatory)][string]$Root, [Parameter(Mandatory)][string]$Name, [Parameter(Mandatory)][string]$Text)
    $path = Join-Path $Root $Name
    Set-Content -LiteralPath $path -Value $Text -NoNewline -Encoding utf8
    return $path
}

function Assert-LinuxAdapterReady {
    if (-not $linuxImporter) {
        throw 'missing contract importer: _common.ps1 must expose Import-PanGlossPlatformAdapter'
    }
    if ($linuxAdapterImportError) {
        throw "Linux adapter import failed: $linuxAdapterImportError"
    }
    if ($null -eq $linuxAdapterImportResult) {
        throw 'Linux adapter importer returned no marker'
    }
    Assert-Equal 'Linux' $linuxAdapterImportResult.Platform 'the importer must return the Linux adapter marker'
    foreach ($name in @('Get-AvailableMemoryGB', 'Get-TotalMemoryGB', 'Get-CommitChargeGB', 'Invoke-ManagedProcess')) {
        Assert-Contains -Haystack @($linuxAdapterImportResult.Overrides) -Needle $name `
            "the Linux adapter must override the actual shared seam $name"
        Assert-True ($null -ne (Get-Command $name -CommandType Function -ErrorAction SilentlyContinue)) `
            "the imported Linux adapter must expose $name"
    }
}

$fixtureRoot = New-TestTempDir -Prefix 'pg-linux-platform'

try {
    Test-Case 'Linux adapter override manifest matches its defined functions' {
        $adapterText = Get-Content -LiteralPath (Join-Path $toolRoot '_platform_linux.ps1') -Raw
        $defined = @(
            [regex]::Matches($adapterText, '(?m)^\s*function global:(?<Name>[A-Za-z][\w-]*)\s*\{') |
                ForEach-Object { $_.Groups['Name'].Value } | Sort-Object -Unique
        )
        $declared = @($linuxAdapterImportResult.Overrides | Sort-Object -Unique)
        Assert-Equal ($defined -join ',') ($declared -join ',') 'the importer manifest must list exactly the adapter functions'
    }

    Test-Case 'Linux platform adapter exposes every injected contract seam' {
        Assert-LinuxAdapterReady
        foreach ($name in @(
            'Get-LinuxMemorySnapshot',
            'Get-LinuxHostCgroupPreflight',
            'Enter-ResourceSlot',
            'Exit-ResourceSlot',
            'Invoke-ManagedProcess'
        )) {
            Assert-True ($null -ne (Get-Command $name -CommandType Function -ErrorAction SilentlyContinue)) `
                "_common.ps1 must expose $name before the Linux tests can run"
        }
    }

    # --- /proc/meminfo: checked KiB-to-byte conversion, with no live host query. ---

    $meminfoPath = New-FixtureFile -Root $fixtureRoot -Name 'meminfo' -Text @'
MemTotal:       4096 kB
MemAvailable:   1024 kB
CommitLimit:    8192 kB
Committed_AS:   2048 kB
'@

    Test-Case 'Linux memory snapshot converts total, available, and commit values from checked KiB' {
        Assert-LinuxAdapterReady
        $r = Get-LinuxMemorySnapshot -MeminfoPath $meminfoPath
        Assert-Equal ([long]4194304) $r.TotalBytes 'MemTotal must be converted from KiB to bytes'
        Assert-Equal ([long]1048576) $r.AvailableBytes 'MemAvailable must be converted from KiB to bytes'
        Assert-Equal ([long]8388608) $r.CommitLimitBytes 'CommitLimit must be converted from KiB to bytes'
        Assert-Equal ([long]2097152) $r.CommittedBytes 'Committed_AS must be converted from KiB to bytes'
    }

    Test-Case 'Linux memory snapshot rejects malformed or overflowing KiB values' {
        Assert-LinuxAdapterReady
        $required = @(
            @{ Name = 'MemTotal'; Value = 'not-a-number kB' },
            @{ Name = 'MemAvailable'; Value = 'not-a-number kB' },
            @{ Name = 'CommitLimit'; Value = 'not-a-number kB' },
            @{ Name = 'Committed_AS'; Value = 'not-a-number kB' }
        )
        foreach ($badField in $required) {
            $lines = @(
                "MemTotal:       $(if ($badField.Name -eq 'MemTotal') { $badField.Value } else { '4096 kB' })",
                "MemAvailable:   $(if ($badField.Name -eq 'MemAvailable') { $badField.Value } else { '1024 kB' })",
                "CommitLimit:    $(if ($badField.Name -eq 'CommitLimit') { $badField.Value } else { '8192 kB' })",
                "Committed_AS:   $(if ($badField.Name -eq 'Committed_AS') { $badField.Value } else { '2048 kB' })"
            )
            $bad = New-FixtureFile -Root $fixtureRoot -Name "meminfo-bad-$($badField.Name)" -Text ($lines -join "`n")
            Assert-Throws { Get-LinuxMemorySnapshot -MeminfoPath $bad } -CommandName 'Get-LinuxMemorySnapshot' `
                -Message "$($badField.Name) malformed value must fail closed"
        }

        $overflow = New-FixtureFile -Root $fixtureRoot -Name 'meminfo-overflow' -Text @"
MemTotal:       $([long]::MaxValue) kB
MemAvailable:   1024 kB
CommitLimit:    8192 kB
Committed_AS:   2048 kB
"@
        Assert-Throws { Get-LinuxMemorySnapshot -MeminfoPath $overflow } -CommandName 'Get-LinuxMemorySnapshot' `
            -Message 'a KiB-to-byte multiplication overflow must fail closed'

        $duplicate = New-FixtureFile -Root $fixtureRoot -Name 'meminfo-duplicate' -Text @'
MemTotal:       4096 kB
MemTotal:       8192 kB
MemAvailable:   1024 kB
CommitLimit:    8192 kB
Committed_AS:   2048 kB
'@
        Assert-Throws { Get-LinuxMemorySnapshot -MeminfoPath $duplicate } -CommandName 'Get-LinuxMemorySnapshot' `
            -Message 'duplicate required meminfo fields must fail closed'
    }

    # --- Host cgroup proof: all input comes through an injected file reader. ---

    $selfCgroup = "0::/delegated/supervisor`n"
    # The second record is the most-specific visible mount: a correct mapper uses its mountpoint plus the suffix below /delegated, never the raw hierarchy path.
    $mountInfo = @'
36 29 0:32 / /a/very/long/cgroup/mountpoint rw,nosuid,nodev,noexec,relatime - cgroup2 cgroup rw
37 29 0:33 /delegated /cg\040d rw,nosuid,nodev,noexec,relatime - cgroup2 cgroup rw
'@

    function New-Reader {
        param([hashtable]$Files)
        return {
            param([string]$Path)
            if (-not $Files.ContainsKey($Path)) { throw "fixture has no file: $Path" }
            if ($Files[$Path] -is [System.Exception]) { throw $Files[$Path] }
            return [string]$Files[$Path]
        }.GetNewClosure()
    }

    $validCgroupFiles = @{
        '/cg d/memory.max' = "8388608`n"
        '/cg d/supervisor/memory.max' = "4194304`n"
        '/cg d/supervisor/worker/memory.max' = "max`n"
    }

    Test-Case 'Linux cgroup preflight maps the most-specific mount and reports the finite ancestor cap' {
        Assert-LinuxAdapterReady
        $r = Get-LinuxHostCgroupPreflight -SelfCgroupText "0::/delegated/supervisor/worker`n" -MountInfoText $mountInfo `
            -ReadFile (New-Reader -Files $validCgroupFiles)
        Assert-True $r.Ok $r.Detail
        Assert-Equal ([long]4194304) $r.EffectiveMemoryCapBytes `
            'the wrapper must report the minimum finite cap from mapped visible ancestors'
    }

    Test-Case 'Linux unified cgroup parsing preserves colons in membership paths' {
        Assert-LinuxAdapterReady
        $membership = Read-LinuxUnifiedMembership -Text "0::/svc/tenant:blue/leaf`n"
        Assert-Equal '/svc/tenant:blue/leaf' $membership 'only the first two cgroup delimiters may be structural'
    }

    Test-Case 'Linux cgroup preflight accepts an unbounded leaf when an ancestor is finite' {
        Assert-LinuxAdapterReady
        $files = @{} + $validCgroupFiles
        $files['/cg d/supervisor/memory.max'] = "max`n"
        $r = Get-LinuxHostCgroupPreflight -SelfCgroupText "0::/delegated/supervisor/worker`n" -MountInfoText $mountInfo `
            -ReadFile (New-Reader -Files $files)
        Assert-True $r.Ok $r.Detail
        Assert-Equal ([long]8388608) $r.EffectiveMemoryCapBytes `
            'a finite parent cap bounds a leaf whose memory.max is max'
    }

    Test-Case 'Linux memory seams use the checked snapshot and preserve shared return shapes' {
        Assert-LinuxAdapterReady
        $snapshotFn = (Get-Command Get-LinuxMemorySnapshot -CommandType Function).ScriptBlock
        try {
            Set-Item Function:\global:Get-LinuxMemorySnapshot -Value {
                [PSCustomObject]@{
                    TotalBytes = [long]8GB; AvailableBytes = [long]3GB
                    CommitLimitBytes = [long]10GB; CommittedBytes = [long]4GB
                }
            }
            Assert-Equal 3.0 (Get-AvailableMemoryGB) 'Linux available memory must be reported in the shared GB shape'
            Assert-Equal 8.0 (Get-TotalMemoryGB) 'Linux total memory must be reported in the shared GB shape'
            $commit = Get-CommitChargeGB
            Assert-Equal 10.0 $commit.LimitGB
            Assert-Equal 6.0 $commit.FreeGB
            Assert-Equal 4.0 $commit.CommittedGB
            Assert-Equal 40 $commit.PercentUsed
        } finally {
            Set-Item Function:\global:Get-LinuxMemorySnapshot -Value $snapshotFn
        }
    }

    Test-Case 'Linux pg preflight is ordered before rustfmt and has a distinct refusal code' {
        $pgText = Get-Content -LiteralPath (Join-Path $toolRoot 'pg.ps1') -Raw
        $commonText = Get-Content -LiteralPath $commonPath -Raw
        $proofAt = $pgText.IndexOf('$linuxHostProof = Get-LinuxHostCgroupPreflight', [StringComparison]::Ordinal)
        $fmtAt = $pgText.IndexOf('Invoke-RustFmt -RustRoot $rustRoot', [StringComparison]::Ordinal)
        Assert-True ($proofAt -ge 0 -and $fmtAt -gt $proofAt) 'Linux host proof must be established before any rustfmt invocation'
        Assert-True $commonText.Contains('ExitCodeLinuxHostContainment') 'Linux host containment must have its own exit code'
        Assert-True $pgText.Contains('-HostCgroupProof $linuxHostProof') `
            'the validated proof must be passed through the preflight/report seam'
    }

    Test-Case 'Linux process seam is the actual Invoke-ManagedProcess path and preflights before launch' {
        Assert-LinuxAdapterReady
        $calls = [System.Collections.Generic.List[object]]::new()
        $runner = {
            param([string]$Executable, [string[]]$Arguments, [string]$WorkingDirectory)
            [void]$calls.Add([PSCustomObject]@{ Executable = $Executable; Arguments = @($Arguments); WorkingDirectory = $WorkingDirectory })
            return 23
        }.GetNewClosure()
        $code = Invoke-ManagedProcess -Exe 'cargo' -CmdArgs @('build') -WorkingDirectory $fixtureRoot `
            -SelfCgroupText "0::/delegated/supervisor/worker`n" -MountInfoText $mountInfo `
            -ReadFile (New-Reader -Files $validCgroupFiles) -ProcessInvoker $runner
        Assert-Equal 23 $code 'Linux direct process invocation must preserve the injected exit code'
        Assert-Equal 1 $calls.Count 'Linux direct process invocation must launch exactly once'
        Assert-Equal 'cargo' $calls[0].Executable
        Assert-Equal $fixtureRoot $calls[0].WorkingDirectory
    }

    Test-Case 'Linux process seam accepts the direct launch contract' {
        Assert-LinuxAdapterReady
        $calls = [System.Collections.Generic.List[object]]::new()
        $runner = {
            param([string]$Executable, [string[]]$Arguments, [string]$WorkingDirectory)
            [void]$calls.Add($Executable)
            return 29
        }.GetNewClosure()
        $code = Invoke-ManagedProcess -Exe 'cargo' -CmdArgs @('run') -WorkingDirectory $fixtureRoot `
            -SelfCgroupText "0::/delegated/supervisor/worker`n" `
            -MountInfoText $mountInfo -ReadFile (New-Reader -Files $validCgroupFiles) -ProcessInvoker $runner
        Assert-Equal 29 $code 'the direct process seam must preserve the injected exit code'
        Assert-Equal 1 $calls.Count
    }

    Test-Case 'Linux cgroup preflight chooses a finite leaf cap below its ancestors' {
        Assert-LinuxAdapterReady
        $files = @{} + $validCgroupFiles
        $files['/cg d/supervisor/worker/memory.max'] = "2097152`n"
        $r = Get-LinuxHostCgroupPreflight -SelfCgroupText "0::/delegated/supervisor/worker`n" -MountInfoText $mountInfo `
            -ReadFile (New-Reader -Files $files)
        Assert-True $r.Ok $r.Detail
        Assert-Equal ([long]2097152) $r.EffectiveMemoryCapBytes `
            'the lowest finite cap must win even when the leaf is lower than its ancestors'
    }

    Test-Case 'Linux cgroup preflight rejects a missing leaf memory.max' {
        Assert-LinuxAdapterReady
        $files = @{} + $validCgroupFiles
        $files.Remove('/cg d/supervisor/worker/memory.max')
        $r = Get-LinuxHostCgroupPreflight -SelfCgroupText "0::/delegated/supervisor/worker`n" -MountInfoText $mountInfo `
            -ReadFile (New-Reader -Files $files)
        Assert-False $r.Ok 'a missing current cgroup memory.max must fail closed'
    }

    Test-Case 'Linux cgroup preflight accepts a valid completely unbounded visible ancestor chain' {
        Assert-LinuxAdapterReady
        $files = @{} + $validCgroupFiles
        $files['/cg d/memory.max'] = "max`n"
        $files['/cg d/supervisor/memory.max'] = "max`n"
        $r = Get-LinuxHostCgroupPreflight -SelfCgroupText "0::/delegated/supervisor/worker`n" -MountInfoText $mountInfo `
            -ReadFile (New-Reader -Files $files)
        Assert-True $r.Ok $r.Detail
        Assert-False $r.MemoryBounded 'a valid unbounded hierarchy must not claim a memory cap'
        Assert-Equal $null $r.EffectiveMemoryCapBytes 'an unbounded hierarchy must expose no effective cap'
        Assert-True ($r.Detail -match 'unbounded') "the preflight must report the unbounded state: $($r.Detail)"
    }

    Test-Case 'Linux cgroup preflight rejects malformed or unreadable cgroup data' {
        Assert-LinuxAdapterReady
        $malformed = Get-LinuxHostCgroupPreflight -SelfCgroupText 'not a cgroup record' `
            -MountInfoText $mountInfo -ReadFile (New-Reader -Files $validCgroupFiles)
        Assert-False $malformed.Ok 'malformed /proc/self/cgroup must fail closed'
        Assert-True ($malformed.Detail -match 'malformed /proc/self/cgroup record') `
            "malformed membership must retain its diagnostic: $($malformed.Detail)"

        $unreadable = @{} + $validCgroupFiles
        $unreadable['/cg d/supervisor/memory.max'] = [System.IO.IOException]::new('permission denied')
        $r = Get-LinuxHostCgroupPreflight -SelfCgroupText "0::/delegated/supervisor/worker`n" -MountInfoText $mountInfo `
            -ReadFile (New-Reader -Files $unreadable)
        Assert-False $r.Ok 'an unreadable ancestor memory.max must fail closed'
        Assert-True ($r.Detail -match 'could not read .*/memory\.max.*permission denied') `
            "an unreadable memory.max must retain its path and cause: $($r.Detail)"

        $malformedCap = @{} + $validCgroupFiles
        $malformedCap['/cg d/supervisor/memory.max'] = "not-a-number`n"
        $r = Get-LinuxHostCgroupPreflight -SelfCgroupText "0::/delegated/supervisor/worker`n" -MountInfoText $mountInfo `
            -ReadFile (New-Reader -Files $malformedCap)
        Assert-False $r.Ok 'a malformed ancestor memory.max must fail closed'
        Assert-True ($r.Detail -match 'malformed memory\.max at .*/memory\.max') `
            "a malformed memory.max must retain its path and cause: $($r.Detail)"
    }

    Test-Case 'Linux cgroup preflight rejects ambiguous or absent cgroup2 mount mapping' {
        Assert-LinuxAdapterReady
        $ambiguous = @'
36 29 0:32 / /sys/fs/cgroup rw - cgroup2 cgroup rw
37 29 0:33 / /sys/fs/cgroup2 rw - cgroup2 cgroup rw
'@
        $r = Get-LinuxHostCgroupPreflight -SelfCgroupText $selfCgroup -MountInfoText $ambiguous `
            -ReadFile (New-Reader -Files $validCgroupFiles)
        Assert-False $r.Ok 'tied cgroup2 mount mappings must fail closed'

        $absent = Get-LinuxHostCgroupPreflight -SelfCgroupText $selfCgroup `
            -MountInfoText '35 29 0:31 / /sys/fs/cgroup rw - tmpfs tmpfs rw' `
            -ReadFile (New-Reader -Files $validCgroupFiles)
        Assert-False $absent.Ok 'without a cgroup2 mount the host is not proven bounded'
    }

    # The production call site passes no text at all, so every test above it exercises a path pg.ps1 never takes.
    Test-Case 'Linux cgroup preflight reads /proc itself when no membership text is injected' {
        Assert-LinuxAdapterReady
        $readerFn = (Get-Command Read-LinuxPlatformText -CommandType Function).ScriptBlock
        try {
            Set-Item Function:\global:Read-LinuxPlatformText -Value {
                param([Parameter(Mandatory)][string]$Path)
                switch ($Path) {
                    '/proc/self/cgroup' { return "0::/delegated/supervisor/worker`n" }
                    '/proc/self/mountinfo' { return $mountInfo }
                    default { throw "unexpected platform read: $Path" }
                }
            }.GetNewClosure()
            $r = Get-LinuxHostCgroupPreflight -ReadFile (New-Reader -Files $validCgroupFiles)
            Assert-True $r.Ok $r.Detail
            Assert-Equal ([long]4194304) $r.EffectiveMemoryCapBytes `
                'the uninjected production path must reach the same cap as the injected one'
        } finally {
            Set-Item Function:\global:Read-LinuxPlatformText -Value $readerFn
        }
    }

    Test-Case 'Linux platform text reads name the file when it comes back empty' {
        Assert-LinuxAdapterReady
        $empty = Join-Path $fixtureRoot 'empty-proc-file'
        [System.IO.File]::WriteAllText($empty, '')
        $message = ''
        try { Read-LinuxPlatformText -Path $empty } catch { $message = $_.Exception.Message }
        Assert-True ($message -like "*$empty*" -and $message -like '*empty*') `
            "an empty read must name the file and the condition, not fail downstream parameter binding: $message"
    }

    Test-Case 'Linux cgroup preflight accepts a root-mounted hierarchy whose root cgroup has no memory.max' {
        Assert-LinuxAdapterReady
        # What an Actions runner actually presents: one cgroup2 mount rooted at '/', and a finite cap on the service unit.
        $rootMount = '36 29 0:32 / /sys/fs/cgroup rw,nosuid,nodev,noexec,relatime - cgroup2 cgroup rw'
        $files = @{
            '/sys/fs/cgroup/system.slice/memory.max' = "max`n"
            '/sys/fs/cgroup/system.slice/unit.service/memory.max' = "6442450944`n"
            '/sys/fs/cgroup/system.slice/unit.service/supervisor/memory.max' = "max`n"
        }
        $r = Get-LinuxHostCgroupPreflight -SelfCgroupText "0::/system.slice/unit.service/supervisor`n" `
            -MountInfoText $rootMount -ReadFile (New-Reader -Files $files)
        Assert-True $r.Ok $r.Detail
        Assert-Equal ([long]6442450944) $r.EffectiveMemoryCapBytes `
            'the finite unit cap must bound the run even though the root cgroup exposes no memory.max'
    }

    Test-Case 'Linux resource slots honor MaxConcurrent and release through the shared seam' {
        Assert-LinuxAdapterReady
        $script:BuildSlotMutexPrefix = "Global\PanGlossLinuxTestSlot$PID-"
        $slotA = Enter-ResourceSlot -Pool 'build' -MaxConcurrent 2 -TimeoutSeconds 1
        Assert-True ($null -ne $slotA) 'the first resource slot must be acquired'
        Assert-Equal 2 $slotA.Mutexes.Count 'the resource token must contain the requested pool width'
        $slotB = $null
        $slotC = $null
        try {
            $slotB = Enter-ResourceSlot -Pool 'build' -MaxConcurrent 2 -TimeoutSeconds 1
            Assert-True ($null -ne $slotB) 'MaxConcurrent=2 must permit two independently held tokens'
            Exit-ResourceSlot -Slot $slotA
            $slotC = Enter-ResourceSlot -Pool 'build' -MaxConcurrent 2 -TimeoutSeconds 1
            Assert-True ($null -ne $slotC) 'releasing one token must permit reacquisition'
        } finally {
            Exit-ResourceSlot -Slot $slotA
            Exit-ResourceSlot -Slot $slotB
            Exit-ResourceSlot -Slot $slotC
        }
    }

    Test-Case 'Exit-ResourceSlot tolerates null and repeated release on the Linux token' {
        Assert-LinuxAdapterReady
        $script:BuildSlotMutexPrefix = "Global\PanGlossLinuxRepeatSlot$PID-"
        Exit-ResourceSlot -Slot $null
        $slot = Enter-ResourceSlot -Pool 'build' -MaxConcurrent 1 -TimeoutSeconds 1
        Assert-True ($null -ne $slot)
        Exit-ResourceSlot -Slot $slot
        Exit-ResourceSlot -Slot $slot
    }

    Test-Case 'Linux adapter provides safe path and cache seams without Windows drive defaults' {
        Assert-LinuxAdapterReady
        foreach ($name in @('Get-FreeSpaceGB', 'Resolve-TargetDir', 'Use-Sccache')) {
            Assert-True ($null -ne (Get-Command $name -CommandType Function -ErrorAction SilentlyContinue)) "shared platform seam must expose $name"
        }
        $linuxTarget = '/var/tmp/pangloss-fixture-target'
        $oldTarget = $env:CARGO_TARGET_DIR
        $oldSccache = $env:SCCACHE_DIR
        $oldTargetRoot = $env:PANGLOSS_TARGET_ROOT
        $oldCacheRoot = $env:PANGLOSS_CARGO_CACHE_ROOT
        $oldSsdRoot = $env:PANGLOSS_SSD_CACHE_ROOT
        $oldWrapper = $env:RUSTC_WRAPPER
        $oldCacheSize = $env:SCCACHE_CACHE_SIZE
        try {
            $env:CARGO_TARGET_DIR = $linuxTarget
            $explicitCreated = [System.Collections.Generic.List[string]]::new()
            $resolved = Resolve-TargetDir -RustRoot '/srv/pangloss/rust' -DirectoryCreator { param([string]$Path) [void]$explicitCreated.Add($Path) }
            Assert-Equal $linuxTarget $resolved 'explicit Linux target root must be preserved'
            Assert-Equal $linuxTarget ($explicitCreated -join ',') 'an explicit CARGO_TARGET_DIR must be created before the ownership marker is written into it'
            Assert-False ($resolved -match '^[A-Za-z]:[\\/]') 'Linux target must not acquire a Windows drive literal'
            $env:SCCACHE_DIR = '/var/tmp/pangloss-fixture-cache'
            $space = Get-FreeSpaceGB -Path $fixtureRoot
            Assert-True ($null -eq $space -or $space -is [double] -or $space -is [decimal] -or $space -is [int]) 'Linux free-space seam must return a number or unavailable result'
            $env:RUSTC_WRAPPER = ''
            [void](Use-Sccache -StileRunner { $null } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { param([string]$Path) })
            Assert-False ($env:SCCACHE_DIR -match '^[A-Za-z]:[\\/]') 'Linux cache root must not default to a Windows drive literal'
            $env:CARGO_TARGET_DIR = $null
            $env:PANGLOSS_TARGET_ROOT = $null
            $env:PANGLOSS_SSD_CACHE_ROOT = $null
            $env:PANGLOSS_CARGO_CACHE_ROOT = $null
            $env:SCCACHE_DIR = $null
            $defaultTarget = Resolve-TargetDir -RustRoot '/srv/pangloss/rust'
            Assert-True ($null -eq $defaultTarget -or ($defaultTarget.StartsWith('/') -and $defaultTarget -notmatch '^[A-Za-z]:[\\/]')) 'Linux default target must be null or a canonical non-Windows absolute path'
            $useParams = (Get-Command Use-Sccache -CommandType Function).Parameters
            Assert-True ($useParams.ContainsKey('CommandResolver') -and $useParams.ContainsKey('DirectoryCreator')) 'Use-Sccache must expose injected command and directory seams for pure tests'
            $resolveParams = (Get-Command Resolve-TargetDir -CommandType Function).Parameters
            Assert-True $resolveParams.ContainsKey('DirectoryCreator') 'Resolve-TargetDir must expose an injected directory seam for pure tests'
            $created = [System.Collections.Generic.List[string]]::new()
            $env:PANGLOSS_CARGO_CACHE_ROOT = '/var/tmp/pangloss-explicit-cache'
            $env:SCCACHE_DIR = $null
            $targetCreated = [System.Collections.Generic.List[string]]::new()
            $fallback = Resolve-TargetDir -RustRoot '/srv/pangloss/rust' -DirectoryCreator { param([string]$Path) [void]$targetCreated.Add($Path) }
            Assert-True ($fallback.StartsWith('/var/tmp/pangloss-explicit-cache/') -and $fallback -notmatch '^[A-Za-z]:[\\/]') 'explicit Linux cargo cache root must provide a non-Windows target fallback'
            Assert-Equal 1 $targetCreated.Count 'target fallback must use the injected creator exactly once'
            [void](Use-Sccache -StileRunner { $null } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { param([string]$Path) [void]$created.Add($Path) })
            Assert-True ($created.Count -eq 1 -and $created[0].StartsWith('/') -and $created[0] -notmatch '^[A-Za-z]:[\\/]') 'explicit Linux cache root must produce a non-Windows sccache directory'
            Assert-True ($created.Count -eq 0 -or ($created[0].StartsWith('/') -and $created[0] -notmatch '^[A-Za-z]:[\\/]')) 'Linux default sccache root must not be a Windows drive path'
            $env:PANGLOSS_CARGO_CACHE_ROOT = $null
            $env:SCCACHE_DIR = $null
            $oldHome = $env:HOME; $oldXdg = $env:XDG_CACHE_HOME
            try {
                $env:XDG_CACHE_HOME = $null; $env:HOME = '/home/fixture'
                [void](Use-Sccache -StileRunner { $null } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { param([string]$Path) })
                Assert-True ([string]::IsNullOrEmpty($env:SCCACHE_DIR)) 'with no cache root and no stile SCCACHE_DIR stays unset (sccache default)'
                Assert-True ([string]::IsNullOrEmpty($env:SCCACHE_CACHE_SIZE)) 'with no stile SCCACHE_CACHE_SIZE stays unset (sccache default)'
                $oldPort = $env:SCCACHE_SERVER_PORT
                try {
                    $env:SCCACHE_SERVER_PORT = $null
                    $stileText = "export FOO='1'`nexport SCCACHE_SERVER_PORT='4226'`nexport SCCACHE_DIR='/home/fixture/.cache/sccache'`nexport SCCACHE_CACHE_SIZE='10G'`n"
                    [void](Use-Sccache -StileRunner { $stileText } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { param([string]$Path) })
                    Assert-Equal '/home/fixture/.cache/sccache' $env:SCCACHE_DIR 'with stile, SCCACHE_DIR comes from stile build-env'
                    Assert-Equal '10G' $env:SCCACHE_CACHE_SIZE 'with stile, SCCACHE_CACHE_SIZE comes from stile build-env'
                    Assert-Equal '4226' $env:SCCACHE_SERVER_PORT 'with stile, SCCACHE_SERVER_PORT comes from stile build-env'
                    $env:SCCACHE_DIR = '/var/tmp/caller-dir'; $env:SCCACHE_CACHE_SIZE = $null
                    [void](Use-Sccache -StileRunner { $stileText } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { param([string]$Path) })
                    Assert-Equal '/var/tmp/caller-dir' $env:SCCACHE_DIR 'a caller SCCACHE_DIR beats stile build-env'
                    Assert-Equal '10G' $env:SCCACHE_CACHE_SIZE 'stile fills an unset SCCACHE_CACHE_SIZE'
                    Assert-Throws { Import-StileSccacheEnv -StileRunner { "export SCCACHE_DIR='/x'`n" } } 'a stile build-env without the cap must fail loudly'
                } finally { $env:SCCACHE_SERVER_PORT = $oldPort }
            } finally { $env:HOME = $oldHome; $env:XDG_CACHE_HOME = $oldXdg }
            $env:SCCACHE_CACHE_SIZE = $null
            $env:RUSTC_WRAPPER = ''
            $env:SCCACHE_DIR = '/var/tmp/original-sccache'
            $env:SCCACHE_CACHE_SIZE = '17G'
            Assert-Throws { Use-Sccache -StileRunner { $null } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { throw 'creator fixture failure' } } 'sccache directory creation failure must fail closed'
            Assert-True ([string]::IsNullOrEmpty($env:RUSTC_WRAPPER)) 'failed sccache setup must restore RUSTC_WRAPPER'
            Assert-Equal '/var/tmp/original-sccache' $env:SCCACHE_DIR 'failed sccache setup must restore SCCACHE_DIR'
            Assert-Equal '17G' $env:SCCACHE_CACHE_SIZE 'failed sccache setup must restore SCCACHE_CACHE_SIZE'
        } finally {
            $env:CARGO_TARGET_DIR = $oldTarget
            $env:SCCACHE_DIR = $oldSccache
            $env:PANGLOSS_TARGET_ROOT = $oldTargetRoot
            $env:PANGLOSS_CARGO_CACHE_ROOT = $oldCacheRoot
            $env:PANGLOSS_SSD_CACHE_ROOT = $oldSsdRoot
            $env:RUSTC_WRAPPER = $oldWrapper
            $env:SCCACHE_CACHE_SIZE = $oldCacheSize
        }
    }

    Test-Case 'RUSTC_WRAPPER is the absolute sccache path the gate probes use, never a bare name' {
        Assert-LinuxAdapterReady
        $oldW = $env:RUSTC_WRAPPER; $oldD = $env:SCCACHE_DIR; $oldS = $env:SCCACHE_CACHE_SIZE; $oldExe = $script:SccacheExe
        try {
            $env:SCCACHE_DIR = '/var/tmp/pangloss-fixture-cache'; $env:SCCACHE_CACHE_SIZE = '20G'
            $env:RUSTC_WRAPPER = ''
            [void](Use-Sccache -StileRunner { $null } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { param([string]$Path) })
            Assert-Equal '/opt/fake/bin/sccache' $env:RUSTC_WRAPPER 'the cargo wrapper is the resolved absolute path'
            Assert-Equal '/opt/fake/bin/sccache' (Get-SccacheExe) 'the gate probes run the same file'
            $env:RUSTC_WRAPPER = ''
            [void](Use-Sccache -CommandResolver { [PSCustomObject]@{ Source = '/opt/obj/sccache' } } -DirectoryCreator { param([string]$Path) })
            Assert-Equal '/opt/obj/sccache' $env:RUSTC_WRAPPER 'a command object resolves to its Source'
            $env:RUSTC_WRAPPER = ''
            Assert-True (-not (Use-Sccache -CommandResolver { $null } -DirectoryCreator { param([string]$Path) })) 'a missing sccache returns false'
            Assert-Throws { Use-Sccache -CommandResolver { 'sccache' } -DirectoryCreator { param([string]$Path) } } 'a relative resolution is refused'
            $env:RUSTC_WRAPPER = '/home/u/bin/sccache'
            Assert-Equal '/home/u/bin/sccache' (Resolve-SccacheExecutable -CommandResolver { '/other/sccache' }) 'a caller-set absolute sccache wrapper is respected'
            foreach ($bad in 'sccache', 'sccache.exe', '/usr/bin/other-wrapper', 'fixture-wrapper') {
                $env:RUSTC_WRAPPER = $bad
                $msg = ''
                try { [void](Use-Sccache -StileRunner { $null } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { param([string]$Path) }) } catch { $msg = $_.Exception.Message }
                Assert-True ($msg -match 'not an absolute path to sccache' -and $msg -match 'unset RUSTC_WRAPPER') "caller wrapper '$bad' is refused with a hint"
                Assert-Equal $bad $env:RUSTC_WRAPPER 'a refused setup leaves the caller wrapper as it was'
            }
        } finally { $env:RUSTC_WRAPPER = $oldW; $env:SCCACHE_DIR = $oldD; $env:SCCACHE_CACHE_SIZE = $oldS; $script:SccacheExe = $oldExe }
        $text = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../_common.ps1')
        Assert-False ($text -match "RUSTC_WRAPPER = 'sccache'") 'no code may set the wrapper to the bare name'
        Assert-False ($text -match '& sccache ') 'no probe may run the bare name'
    }

    Test-Case 'a missing, 9p-targeted or unhealthy sccache is a blocker with a fix, never a silent fallback' {
        Assert-LinuxAdapterReady
        Assert-True ($null -ne (Get-Command Get-SccacheBlocker -CommandType Function -ErrorAction SilentlyContinue)) '_common.ps1 must expose Get-SccacheBlocker'
        $nineP = Get-SccacheBlocker -TargetDir '/mnt/g/pg714/A' -Platform Linux
        Assert-True ($nineP.Message -match 'CARGO_TARGET_DIR' -and $nineP.Code -eq 32) 'a 9p target must exit 32 with the move-it fix'
        $missing = Get-SccacheBlocker -TargetDir '/home/u/target' -Installed $false -Platform Linux
        Assert-True ($missing.Code -eq 31 -and $missing.Message -match 'my-skills#8' -and $missing.Message -match 'PANGLOSS_SCCACHE=off') 'a missing sccache must exit 31 with the install hint and the explicit opt-out'
        Assert-True ($null -eq (Get-SccacheBlocker -TargetDir '/home/u/target' -Installed $false -Platform Windows)) 'the require rule is Linux only' 'a /mnt/<drive> target must block the build'
        Assert-True ($null -eq (Get-SccacheBlocker -TargetDir '/home/u/target' -Platform Linux)) 'an ext4 target raises no blocker'
        Assert-True ($null -eq (Get-SccacheBlocker -TargetDir '/mntx/target' -Platform Linux)) 'only /mnt/<drive>/ paths count as 9p'
        $bad = [PSCustomObject]@{ State = 'broken'; Ok = $false; Detail = 'show-stats exited 1' }
        $unhealthy = Get-SccacheBlocker -TargetDir '/home/u/target' -Health $bad -Platform Linux
        Assert-True ($unhealthy.Code -eq 13 -and $unhealthy.Message -match 'unhealthy.*Fix:') 'an unhealthy probe must exit 13 with a fix' 'an unhealthy probe must block the build'
        $good = [PSCustomObject]@{ State = 'ok'; Ok = $true; Detail = '' }
        Assert-True ($null -eq (Get-SccacheBlocker -TargetDir '/home/u/target' -Health $good -Platform Linux)) 'a healthy probe raises no blocker'
        $pgText = Get-Content -LiteralPath (Join-Path $toolRoot 'pg.ps1') -Raw
        Assert-True ($pgText -match 'Get-SccacheBlocker[\s\S]*exit \$sccacheBlocker\.Code') 'pg.ps1 must exit with the blocker code'
        Assert-True ($pgText -match "PANGLOSS_SCCACHE -eq 'off'") 'PANGLOSS_SCCACHE=off must be the explicit, echoed opt-out'
        Assert-False ($pgText -match 'Remove-Item Env:RUSTC_WRAPPER') 'pg.ps1 must not fall back to a plain build'
        Assert-True ($pgText -match 'Get-SccacheBlocker -TargetDir \$targetDir -Installed \$sccacheOnPath') 'a missing sccache must reach the blocker check'
    }

    Test-Case 'a daemon on the wrong cache dir or a non-local cache is misconfigured; earlier errors warn; growth during a run fails' {
        $stats = { param($loc, $w, $r) "Compile requests 10`nCache hits 4`nCache hits rate 40.00 %`nCache read errors $r`nCache write errors $w`nCache location $loc`nCache size 1 GiB`nMax cache size 20 GiB`n" }
        $good = Test-SccacheHealth -ExpectedDir '/home/u/.cache/sccache' -StatsText (& $stats 'Local disk: "/home/u/.cache/sccache"' 0 0)
        Assert-True ($good.Ok -and $good.State -eq 'healthy' -and $good.Detail -match 'hit rate 40') 'a local disk cache at the expected dir with no errors is healthy'
        $wrongDir = Test-SccacheHealth -ExpectedDir '/home/u/.cache/sccache' -StatsText (& $stats 'Local disk: "/mnt/g/pg714/sccache"' 1271 240)
        Assert-False $wrongDir.Ok 'the daemon left on the 9p dir must fail'
        Assert-Equal 'misconfigured' $wrongDir.State
        Assert-True ($wrongDir.Detail -match "/mnt/g/pg714/sccache" -and $wrongDir.Detail -match 'sccache --stop-server' -and $wrongDir.Detail -match 'SCCACHE_DIR=/home/u/.cache/sccache') 'names the wrong dir, the error count and the fix command'
        $old = Test-SccacheHealth -ExpectedDir '/home/u/.cache/sccache' -StatsText (& $stats 'Local disk: "/home/u/.cache/sccache"' 3 2)
        Assert-True ($old.Ok -and $old.Warning -match '3 cache write errors and 2 read errors' -and $old.Warning -match 'sccache --stop-server') 'errors from before the run warn with the fix and do not fail'
        $counts = Get-SccacheErrorCounts -StatsText (& $stats 'Local disk: "/x"' 7 4)
        Assert-True ($counts.Write -eq 7 -and $counts.Read -eq 4) 'the baseline reader parses both counters'
        $pgText0 = Get-Content -LiteralPath (Join-Path $toolRoot 'pg.ps1') -Raw
        Assert-True ($pgText0 -match 'Get-SccacheErrorCounts[\s\S]*sccacheErrorsNow\.Write -gt \$sccacheErrorBaseline\.Write[\s\S]*\$code = \$script:ExitCodeCacheUnavailable') 'pg.ps1 fails the run when the counters grow'
        $remote = Test-SccacheHealth -ExpectedDir '/home/u/.cache/sccache' -StatsText (& $stats 'S3, bucket: Bucket(name=b)' 0 0)
        Assert-True (-not $remote.Ok -and $remote.Detail -match 'not a local disk cache') 'a remote cache is refused'
        $blocker = Get-SccacheBlocker -TargetDir '/home/u/target' -Health $wrongDir -Platform Linux
        Assert-True ($blocker.Code -eq 13 -and $blocker.Message -match 'misconfigured' -and $blocker.Message -notmatch 'check SCCACHE_DIR permissions') 'pg.ps1 exits 13 with the daemon fix, not the generic hint'
    }

    Test-Case 'sccache honours the caller SCCACHE_SERVER_PORT port validated, Windows-escaped and differently spelled dirs match, a client that cannot run rustc is refused' {
        $oldPort = $env:SCCACHE_SERVER_PORT
        try {
            $env:SCCACHE_SERVER_PORT = $null
            Assert-Equal 4226 (Get-SccacheServerPort) 'unset means sccache own default, which pg.ps1 never writes'
            $env:SCCACHE_SERVER_PORT = '4326'
            Assert-Equal 4326 (Get-SccacheServerPort) 'a caller port is used as given'
            foreach ($bad in @('abc', '0', '70000')) {
                $env:SCCACHE_SERVER_PORT = $bad
                Assert-Throws { Get-SccacheServerPort } "SCCACHE_SERVER_PORT=$bad must fail loudly"
                Assert-Throws { Use-Sccache -StileRunner { $null } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { param([string]$Path) } } "Use-Sccache must refuse SCCACHE_SERVER_PORT=$bad"
            }
            $env:SCCACHE_SERVER_PORT = '4326'
            $win = "Compile requests 4`nCache location Local disk: `"H:\\cargo-build-cache\\sccache`"`n"
            $h = Test-SccacheHealth -ExpectedDir 'H:\cargo-build-cache\sccache' -WindowsPaths -StatsText $win
            Assert-True ($h.Ok -and $h.Detail -match 'port 4326') 'the Windows debug-escaped cache path equals the expected dir and the summary names the port'
            $wrong = Test-SccacheHealth -ExpectedDir 'H:\cargo-build-cache\sccache' -WindowsPaths -StatsText "Cache location Local disk: `"/home/johnm/.cache/sccache`"`n"
            Assert-True ((-not $wrong.Ok) -and $wrong.Detail -match 'SCCACHE_SERVER_PORT=4326') 'a wrong-dir daemon is refused and the fix names the configured port'
            # Best-effort probe: the counter of the configured server must move.
            $n = [ref]4
            $statsMoves = { $t = "Compile requests $($n.Value)`n"; [PSCustomObject]@{ Exit = 0; Text = $t } }.GetNewClosure()
            $probeMoves = { $n.Value++; [PSCustomObject]@{ Exit = 0; Text = 'rustc 1.0' } }.GetNewClosure()
            $ok = Test-SccacheCompileRoundTrip -Stats $statsMoves -Probe $probeMoves
            Assert-True ($ok.Ok -and $ok.Port -eq 4326 -and $ok.Detail -match '4 -> 5') 'a client that moves the configured counter passes'
            $static = { [PSCustomObject]@{ Exit = 0; Text = "Compile requests 4`n" } }
            $quiet = { [PSCustomObject]@{ Exit = 0; Text = 'rustc 1.0' } }
            $other = Test-SccacheCompileRoundTrip -Stats $static -Probe $quiet
            Assert-True ((-not $other.Ok) -and $other.Detail -match 'port 4326' -and $other.Detail -match 'PANGLOSS_SCCACHE=off' -and $other.Detail -match 'Fix:') 'a probe that does not move the counter is refused with the port and a fix naming both opt-outs'
            $failing = { [PSCustomObject]@{ Exit = 2; Text = 'sccache: error: failed to execute compile' } }
            $fail = Test-SccacheCompileRoundTrip -Stats $static -Probe $failing
            Assert-True ((-not $fail.Ok) -and $fail.Detail -match 'port 4326' -and $fail.Detail -match 'failed to execute compile') 'a failing client is refused with its error and the port'
            $blocker = Get-SccacheBlocker -TargetDir 'H:\t' -Health $wrong -Platform Windows
            Assert-True ($blocker.Code -eq 13) 'a daemon on the wrong dir blocks the build on Windows too'
            Assert-True ($null -eq (Get-SccacheBlocker -TargetDir 'H:\t' -Platform Windows)) 'Windows without a health result is still not blocked'
            $none = Get-SccachePortBlocker -Listening { param($p) $false }
            Assert-True ($none.Code -eq 13 -and $none.Message -match '127.0.0.1:4326' -and $none.Message -match 'sccache --start-server' -and $none.Message -match 'PANGLOSS_SCCACHE=off') 'a named port with no server listening is an exit-13 blocker that never lets a client auto-start one'
            Assert-True ($null -eq (Get-SccachePortBlocker -Listening { param($p) $true })) 'a listening server passes the port check'
            $env:SCCACHE_SERVER_PORT = $null
            Assert-True ($null -eq (Get-SccachePortBlocker -Listening { param($p) $false })) 'with the port unset pg.ps1 keeps starting the default daemon'
            $env:SCCACHE_SERVER_PORT = '4326'
            $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0); $listener.Start()
            try {
                $lp = $listener.LocalEndpoint.Port
                Assert-True (Test-SccachePortListening -Port $lp) 'the live probe sees a listening socket'
            } finally { $listener.Stop() }
            Assert-False (Test-SccachePortListening -Port $lp -TimeoutMs 300) 'the live probe sees a closed port and starts nothing'
            $pgText = Get-Content -LiteralPath (Join-Path $toolRoot 'pg.ps1') -Raw
            Assert-True ($pgText -match 'Push-Location \$rustRoot\s*\n\s*try \{ \$sccacheRoundTrip = Test-SccacheCompileRoundTrip -Probe[^\n]*\} finally \{ Pop-Location \}') 'the probe runs from the rust root so the toolchain pin applies'
            Assert-True ($pgText -match 'Test-SccacheCompileRoundTrip -Probe \{ Invoke-SccacheCargoProbe') 'pg.ps1 probes through a cargo child spawned like every build'
            Assert-True ($pgText -match 'Get-SccachePortBlocker[\s\S]*Test-SccacheHealth') 'the port check runs before the health probe (which would auto-start a server)'
            Assert-True ($pgText -match 'try \{ \$usedSccache = Use-Sccache \}\s*\n\s*catch \{ \$sccacheBlocker = [^\n]*ExitCodeCacheUnavailable') 'a malformed port becomes an exit-13 blocker, not an unhandled throw'
            $env:SCCACHE_SERVER_PORT = 'abc'
            $caught = $null; try { Use-Sccache -StileRunner { $null } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { param([string]$Path) } } catch { $caught = $_.Exception.Message }
            Assert-True ($caught -match 'SCCACHE_SERVER_PORT' -and $caught -match 'Fix:') 'the malformed-port message carries the hint pg.ps1 turns into exit 13'
            $env:SCCACHE_SERVER_PORT = '4326'
            foreach ($form in @('H:/cargo-build-cache/sccache', 'h:\Cargo-Build-Cache\SCCACHE\', 'H:\\cargo-build-cache\\sccache')) {
                Assert-Equal (ConvertTo-SccacheComparablePath 'H:\cargo-build-cache\sccache' -Windows) (ConvertTo-SccacheComparablePath $form -Windows) "Windows spelling '$form' must compare equal"
            }
            Assert-Equal (ConvertTo-SccacheComparablePath '\\\\srv\\share\\c' -Windows) (ConvertTo-SccacheComparablePath '\\srv\share\c' -Windows) 'an escaped UNC path keeps its leading double backslash'
            Assert-True ((ConvertTo-SccacheComparablePath 'H:\other' -Windows) -ne (ConvertTo-SccacheComparablePath 'H:\cargo-build-cache\sccache' -Windows)) 'different dirs stay different'
            $linuxWrong = Test-SccacheHealth -ExpectedDir 'H:\cargo-build-cache\sccache' -WindowsPaths -StatsText "Cache location Local disk: `\"/home/johnm/.cache/sccache`\"`n"
            Assert-True ((-not $linuxWrong.Ok) -and $linuxWrong.State -eq 'misconfigured') 'a Linux-path daemon answering a Windows client is misconfigured'
            Assert-Equal 13 (Get-SccacheBlocker -TargetDir 'H:\t' -Health $linuxWrong -Platform Windows).Code 'and it blocks on Windows'
            Assert-True ($pgText -match 'Test-SccacheCompileRoundTrip[\s\S]*\$sccacheBlocker = ') 'pg.ps1 turns a failed round trip into a blocker'
            Assert-False ($pgText -match 'SCCACHE_SERVER_PORT\s*=') 'pg.ps1 never writes SCCACHE_SERVER_PORT'
        } finally { $env:SCCACHE_SERVER_PORT = $oldPort }
    }

    Test-Case 'Use-Sccache keeps a caller-set SCCACHE_DIR and SCCACHE_SERVER_PORT, on success and on failure' {
        Assert-LinuxAdapterReady
        $o = @{ d = $env:SCCACHE_DIR; p = $env:SCCACHE_SERVER_PORT; r = $env:PANGLOSS_CARGO_CACHE_ROOT; w = $env:RUSTC_WRAPPER }
        try {
            $env:SCCACHE_DIR = '/var/tmp/caller-sccache'; $env:SCCACHE_SERVER_PORT = '4326'; $env:PANGLOSS_CARGO_CACHE_ROOT = '/var/tmp/other-root'
            [void](Use-Sccache -StileRunner { $null } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { param([string]$Path) })
            Assert-Equal '/var/tmp/caller-sccache' $env:SCCACHE_DIR 'a caller SCCACHE_DIR beats PANGLOSS_CARGO_CACHE_ROOT and every default'
            Assert-Equal '4326' $env:SCCACHE_SERVER_PORT 'SCCACHE_SERVER_PORT is never touched'
            Assert-Throws { Use-Sccache -StileRunner { $null } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { throw 'fixture failure' } } 'a failing setup throws'
            Assert-Equal '/var/tmp/caller-sccache' $env:SCCACHE_DIR 'a failed setup leaves the caller SCCACHE_DIR'
            Assert-Equal '4326' $env:SCCACHE_SERVER_PORT 'a failed setup leaves the port'
            $env:SCCACHE_DIR = $null
            Assert-Throws { Use-Sccache -StileRunner { $null } -CommandResolver { '/opt/fake/bin/sccache' } -DirectoryCreator { throw 'fixture failure' } } 'a failing setup throws'
            Assert-True ([string]::IsNullOrEmpty($env:SCCACHE_DIR)) 'a failed setup leaves an unset SCCACHE_DIR unset'
            $src = Get-Content -LiteralPath (Join-Path $toolRoot '_platform_linux.ps1') -Raw
            Assert-False ($src -match '(?m)^\s*\$env:SCCACHE_DIR\s*=\s*\$old') 'no unconditional SCCACHE_DIR assignment remains in the Linux adapter'
        } finally { $env:SCCACHE_DIR = $o.d; $env:SCCACHE_SERVER_PORT = $o.p; $env:PANGLOSS_CARGO_CACHE_ROOT = $o.r; $env:RUSTC_WRAPPER = $o.w }
    }

    Test-Case 'Finite host cgroup proof report names host-owned scheduling without Windows priority claims' {
        Assert-LinuxAdapterReady
        $proof = [PSCustomObject]@{ Ok = $true; MemoryBounded = $true; EffectiveMemoryCapBytes = 4194304; Detail = 'fixture host cgroup' }
        $base = [PSCustomObject]@{ Checked = $true; Ok = $true; Detail = 'fixture'; Expected = ''; Actual = '' }
        $sccache = [PSCustomObject]@{ Ok = $true; Detail = 'fixture' }
        $disk = [PSCustomObject]@{ Ok = $true; Detail = 'fixture' }
        $memory = [PSCustomObject]@{ Ok = $true; Detail = 'fixture memory' }
        $repoForReport = Split-Path (Split-Path $toolRoot -Parent) -Parent
        $originalHolders = (Get-Command Get-SlotHolders -CommandType Function).ScriptBlock
        try {
            Set-Item Function:\script:Get-SlotHolders -Value { @() }
            $text = (Write-Preflight -Mode build -Profile debug -RepoRoot $repoForReport -TargetDir '/var/tmp/target' -BaseCheck $base -SccacheHealth $sccache -FreeGB 1 -DiskCheck $disk -MemoryCheck $memory -MaxConcurrent 2 -Priority BelowNormal -HostCgroupProof $proof *>&1 | Out-String)
        } finally {
            Set-Item Function:\script:Get-SlotHolders -Value $originalHolders
        }
        Assert-True ($text -match 'host-service-owned|unapplied') 'Linux host proof report must say scheduling priority is host-service-owned/unapplied'
        Assert-False ($text -match 'event-2004') 'Linux host proof report must not claim Windows event enforcement anywhere'
    }

    Test-Case 'Unbounded host cgroup proof retains native memory reports and inherited priority' {
        Assert-LinuxAdapterReady
        $proof = [PSCustomObject]@{
            Ok = $true; MemoryBounded = $false; EffectiveMemoryCapBytes = $null
            Detail = 'valid cgroup ancestry is unbounded'
        }
        $base = [PSCustomObject]@{ Checked = $true; Ok = $true; Detail = 'fixture'; Expected = ''; Actual = '' }
        $sccache = [PSCustomObject]@{ Ok = $true; Detail = 'fixture' }
        $disk = [PSCustomObject]@{ Ok = $true; Detail = 'fixture' }
        $memory = [PSCustomObject]@{ Ok = $true; Detail = '3GB available (>= 1GB reserve)' }
        $repoForReport = Split-Path (Split-Path $toolRoot -Parent) -Parent
        $originalHolders = (Get-Command Get-SlotHolders -CommandType Function).ScriptBlock
        $originalTotal = (Get-Command Get-TotalMemoryGB -CommandType Function).ScriptBlock
        $originalCommit = (Get-Command Get-CommitChargeGB -CommandType Function).ScriptBlock
        $memoryReads = [System.Collections.Generic.List[string]]::new()
        try {
            Set-Item Function:\script:Get-SlotHolders -Value { @() }
            Set-Item Function:\global:Get-TotalMemoryGB -Value {
                [void]$memoryReads.Add('total')
                return 16.0
            }.GetNewClosure()
            Set-Item Function:\global:Get-CommitChargeGB -Value {
                [void]$memoryReads.Add('commit')
                return [PSCustomObject]@{
                    CommittedGB = 4.0; LimitGB = 16.0; PercentUsed = 25; FreeGB = 12.0
                }
            }.GetNewClosure()
            $text = (Write-Preflight -Mode check -Profile test -RepoRoot $repoForReport -TargetDir '/var/tmp/target' `
                -BaseCheck $base -SccacheHealth $sccache -FreeGB 1 -DiskCheck $disk -MemoryCheck $memory `
                -MaxConcurrent 2 -Jobs 2 -Priority BelowNormal -HostCgroupProof $proof *>&1 | Out-String)
        } finally {
            Set-Item Function:\script:Get-SlotHolders -Value $originalHolders
            Set-Item Function:\global:Get-TotalMemoryGB -Value $originalTotal
            Set-Item Function:\global:Get-CommitChargeGB -Value $originalCommit
        }
        Assert-True ($memoryReads.Contains('total')) 'unbounded proof must preserve native total-memory observation'
        Assert-True ($memoryReads.Contains('commit')) 'unbounded proof must preserve native commit-charge observation'
        Assert-True ($text -match '3GB available \(>= 1GB reserve\) of 16GB total') `
            'preflight must show available and total native memory for an unbounded scope'
        Assert-True ($text -match 'commit charge: 4GB of 16GB limit \(25% used, 12GB uncommitted\)') `
            'preflight must show native commit charge for an unbounded scope'
        Assert-True ($text -match 'host cgroup: unbounded .*valid cgroup ancestry is unbounded') `
            'preflight must report the validated but unbounded cgroup state'
        Assert-True ($text -match 'build priority: BelowNormal \(inherited by rustc/link\.exe') `
            'an unbounded scope must retain inherited low-priority reporting'
        Assert-False ($text -match 'host-service-owned') 'an unbounded scope must not claim the host owns a cap'
    }

    Test-Case 'Unsupported platforms refuse early and Linux gc uses its proc adapter' {
        $common = Get-Content (Join-Path $toolRoot '_common.ps1') -Raw
        $pg = Get-Content (Join-Path $toolRoot 'pg.ps1') -Raw
        $unsupportedAt = $pg.IndexOf('if (-not $IsWindows -and -not $IsLinux)', [StringComparison]::Ordinal)
        $repoAt = $pg.IndexOf('$repoRoot = Get-RepoRoot', [StringComparison]::Ordinal)
        Assert-True ($unsupportedAt -ge 0 -and $unsupportedAt -lt $repoAt) 'unsupported platforms must refuse before repository/path work'
        $resolveAt = $pg.IndexOf('Resolve-TargetDir', [StringComparison]::Ordinal)
        $preflightAt = $pg.IndexOf('Write-Preflight', [StringComparison]::Ordinal)
        Assert-True ($unsupportedAt -lt $resolveAt -and $unsupportedAt -lt $preflightAt) 'unsupported refusal must precede target resolution and preflight'
        Assert-True ($pg.IndexOf('ExitCodeUnsupportedPlatform', $unsupportedAt, [StringComparison]::Ordinal) -ge 0) 'unsupported platforms need a distinct refusal exit code'
        Assert-True ($pg.IndexOf('unsupported platform', $unsupportedAt, [StringComparison]::Ordinal) -ge 0) 'unsupported platform refusal must provide an actionable message'
        $gcAt = $pg.LastIndexOf('if ($Mode -eq ''gc'')', [StringComparison]::Ordinal)
        $linuxProofAt = $pg.LastIndexOf('if ($IsLinux -and $Mode -notin @(''gc'', ''new-worktree'', ''remove-worktree''))', [StringComparison]::Ordinal)
        Assert-True ($gcAt -ge 0 -and $linuxProofAt -ge 0 -and $gcAt -gt $linuxProofAt) 'gc must remain after the explicit Linux containment-preflight exclusion'
        Assert-True ($pg.IndexOf('if ($IsLinux -and $Mode -eq ''gc'')', [StringComparison]::Ordinal) -lt 0) 'Linux gc must not retain an unconditional early refusal branch'
        Assert-True ($pg.IndexOf('ExitCodeLinuxGcUnsupported', [StringComparison]::Ordinal) -lt 0) 'Linux gc must not retain its unconditional unsupported exit'
        Assert-True ($common.IndexOf('ExitCodeGcUnsafe', [StringComparison]::Ordinal) -ge 0) 'Linux gc must retain a refusal code for incomplete ownership evidence'
        Assert-True ($pg.IndexOf('Get-LinuxProcessSnapshot', $gcAt, [StringComparison]::Ordinal) -gt $gcAt) 'Linux gc must use the /proc process census'
        Assert-True ($pg.IndexOf('Remove-LinuxOrphanedBuildProcesses', $gcAt, [StringComparison]::Ordinal) -gt $gcAt) 'Linux gc must run the ownership-aware orphan selector'
        Assert-True ($pg.IndexOf('Get-LinuxAgedBuildSlotRefusals', $gcAt, [StringComparison]::Ordinal) -gt $gcAt) 'Linux gc must report aged live slot records rather than terminate their holders'
    }

    Test-Case 'Linux direct process branch captures child cwd stdout and exit code' {
        Assert-LinuxAdapterReady
        $workingDirectory = Join-Path $fixtureRoot 'direct-process'
        $capture = Join-Path $fixtureRoot 'direct-process.out'
        New-Item -ItemType Directory -Force -Path $workingDirectory | Out-Null
        $code = Invoke-ManagedProcess -Exe 'pwsh' -CmdArgs @('-NoProfile', '-Command', "Write-Output (Get-Location).Path; Write-Output 'linux-fixture'; exit 23") -WorkingDirectory $workingDirectory -CaptureStdoutPath $capture -SelfCgroupText "0::/delegated/supervisor/worker`n" -MountInfoText $mountInfo -ReadFile (New-Reader -Files $validCgroupFiles)
        Assert-Equal 23 $code 'direct Linux process must preserve child exit code'
        $output = Get-Content -LiteralPath $capture -Raw
        Assert-True ($output -match [regex]::Escape($workingDirectory)) 'direct process must run in the requested cwd'
        Assert-True ($output -match 'linux-fixture') 'direct process stdout must be captured'
    }

    Test-Case 'Linux direct process streams stdout without corrupting its returned exit code' {
        $code = Invoke-ManagedProcess -Exe 'pwsh' -CmdArgs @('-NoProfile', '-Command', "Write-Output 'linux-uncaptured-fixture'; exit 23") -WorkingDirectory $fixtureRoot -SelfCgroupText "0::/delegated/supervisor/worker`n" -MountInfoText $mountInfo -ReadFile (New-Reader -Files $validCgroupFiles)
        Assert-Equal 1 @($code).Count 'child stdout must not be returned as exit-code data'
        Assert-Equal 23 $code 'an uncaptured child failure must remain a numeric failure'
    }

    Test-Case 'Linux direct process streams stdout while returning a scalar failing exit code' {
        Assert-LinuxAdapterReady
        $driver = Join-Path $fixtureRoot 'direct-process-visible-output.ps1'
        $outputPath = Join-Path $fixtureRoot 'direct-process-visible-output.out'
        Set-Content -LiteralPath $driver -Encoding utf8 -Value @'
. $args[0]
$null = Import-PanGlossPlatformAdapter -Platform Linux -ToolRoot $args[1]
$proof = [PSCustomObject]@{ Ok = $true; Detail = 'fixture proof' }
$code = Invoke-ManagedProcess -Exe 'pwsh' -CmdArgs @('-NoProfile', '-Command', "Write-Output 'linux-visible-marker'; exit 23") `
    -WorkingDirectory (Get-Location).Path -HostCgroupProof $proof
[Console]::Out.WriteLine("RESULT_TYPE=$($code.GetType().FullName)")
[Console]::Out.WriteLine("RESULT=$code")
'@
        $process = Start-Process -FilePath 'pwsh' -PassThru -NoNewWindow -Wait -RedirectStandardOutput $outputPath `
            -ArgumentList @('-NoProfile', '-File', $driver, $commonPath, $toolRoot)
        $output = Get-Content -LiteralPath $outputPath -Raw
        Assert-Equal 0 $process.ExitCode 'the driver must report its assertions through captured stdout'
        Assert-True ($output -match '(?m)^linux-visible-marker\s*$') 'child stdout must remain visible to the host'
        Assert-True ($output -match '(?m)^RESULT_TYPE=System\.Int32\s*$') 'the wrapper result must be a scalar integer'
        Assert-True ($output -match '(?m)^RESULT=23\s*$') 'the scalar result must preserve the child failure exit code'
    }

    Test-Case 'pg.ps1 -Mode run binds and forwards its live HostCgroupProof to the Linux process seam' {
        if (-not $IsLinux) { return }
        $pgPath = Join-Path $toolRoot 'pg.ps1'
        $capture = Join-Path $fixtureRoot 'pg-run-proof-child.out'
        $wrapperOutput = Join-Path $fixtureRoot 'pg-run-proof-wrapper.out'
        $wrapperError = Join-Path $fixtureRoot 'pg-run-proof-wrapper.err'
        $process = Start-Process -FilePath 'pwsh' -PassThru -NoNewWindow -Wait `
            -RedirectStandardOutput $wrapperOutput -RedirectStandardError $wrapperError `
            -ArgumentList @('-NoProfile', '-File', $pgPath, '-Mode', 'run', '-NoSccache', '-Exe', '/bin/echo',
                '-RunCaptureStdout', $capture, 'linux-wrapper-proof-marker')
        $output = (Get-Content -LiteralPath $wrapperOutput -Raw) + (Get-Content -LiteralPath $wrapperError -Raw)
        Assert-Equal 0 $process.ExitCode "the actual pg.ps1 run wrapper must complete without a parameter-binding failure: $output"
        Assert-True ($output -match 'host cgroup preflight:') 'the wrapper must pass its validated HostCgroupProof into the Linux managed-process seam'
        Assert-Equal "linux-wrapper-proof-marker`n" (Get-Content -LiteralPath $capture -Raw) 'the child must receive the positional argument and run'
    }

    Test-Case 'Linux resource-slot exclusion is shared with an independent pwsh process' {
        Assert-LinuxAdapterReady
        $prefix = "Global\PanGlossLinuxCrossProcessSlot$PID-"
        $holderScript = Join-Path $fixtureRoot 'linux-slot-holder.ps1'
        $probeScript = Join-Path $fixtureRoot 'linux-slot-probe.ps1'
        $readyPath = Join-Path $fixtureRoot 'linux-slot-holder.ready'
        $holderOut = Join-Path $fixtureRoot 'linux-slot-holder.out'
        $probeOut = Join-Path $fixtureRoot 'linux-slot-probe.out'
        Set-Content -LiteralPath $holderScript -Encoding utf8 -Value @'
param([string]$Common, [string]$ToolRoot, [string]$Prefix, [string]$ReadyPath)
. $Common
$import = Import-PanGlossPlatformAdapter -Platform Linux -ToolRoot $ToolRoot
$script:BuildSlotMutexPrefix = $Prefix
$slot = Enter-ResourceSlot -Pool 'build' -MaxConcurrent 1 -TimeoutSeconds 5
if ($null -eq $slot) { exit 2 }
Set-Content -LiteralPath $ReadyPath -Value 'held' -NoNewline
Start-Sleep -Seconds 120
Exit-ResourceSlot -Slot $slot
'@
        Set-Content -LiteralPath $probeScript -Encoding utf8 -Value @'
param([string]$Common, [string]$ToolRoot, [string]$Prefix)
. $Common
$import = Import-PanGlossPlatformAdapter -Platform Linux -ToolRoot $ToolRoot
$script:BuildSlotMutexPrefix = $Prefix
$slot = Enter-ResourceSlot -Pool 'build' -MaxConcurrent 1 -TimeoutSeconds 1
if ($null -eq $slot) { 'DENIED'; exit 0 }
Exit-ResourceSlot -Slot $slot
'ACQUIRED'
exit 1
'@
        $holder = $null
        $probe = $null
        try {
            $holder = Start-Process -FilePath 'pwsh' -PassThru -NoNewWindow -RedirectStandardOutput $holderOut `
                -ArgumentList @('-NoProfile', '-File', $holderScript, $commonPath, $toolRoot, $prefix, $readyPath)
            # A cold pwsh start plus adapter import takes seconds on a loaded host; poll for the marker up to a generous deadline.
            $readyDeadline = [DateTime]::UtcNow.AddSeconds(90)
            while (-not (Test-Path -LiteralPath $readyPath) -and [DateTime]::UtcNow -lt $readyDeadline) {
                Start-Sleep -Milliseconds 50
                if ($holder.HasExited) { throw "slot holder exited early: $(Get-Content -LiteralPath $holderOut -Raw)" }
            }
            Assert-True (Test-Path -LiteralPath $readyPath) 'child process never reported its held slot'

            $probe = Start-Process -FilePath 'pwsh' -PassThru -NoNewWindow -RedirectStandardOutput $probeOut `
                -ArgumentList @('-NoProfile', '-File', $probeScript, $commonPath, $toolRoot, $prefix)
            $probe.WaitForExit(60000) | Out-Null
            Assert-True $probe.HasExited "the probe must return within its slot timeout (output: $(if (Test-Path $probeOut) { Get-Content -LiteralPath $probeOut -Raw } else { '<none>' }))"
            Assert-Equal 0 $probe.ExitCode 'an independent process must be denied while the holder owns the slot'
            Assert-True ((Get-Content -LiteralPath $probeOut -Raw) -match '(?m)^DENIED\s*$') 'the probe must report denial after the shared wait diagnostic'
        } finally {
            if ($probe -and -not $probe.HasExited) { Stop-Process -Id $probe.Id -Force -ErrorAction SilentlyContinue }
            if ($holder -and -not $holder.HasExited) { Stop-Process -Id $holder.Id -Force -ErrorAction SilentlyContinue }
            if ($probe) { $probe.WaitForExit(10000) | Out-Null }
            if ($holder) { $holder.WaitForExit(10000) | Out-Null }
        }

        $probe = Start-Process -FilePath 'pwsh' -PassThru -NoNewWindow -RedirectStandardOutput $probeOut `
            -ArgumentList @('-NoProfile', '-File', $probeScript, $commonPath, $toolRoot, $prefix)
        try {
            $probe.WaitForExit(60000) | Out-Null
            Assert-True $probe.HasExited 'the released-slot probe must return'
            Assert-Equal 1 $probe.ExitCode 'a released cross-process slot must be acquirable'
            Assert-True ((Get-Content -LiteralPath $probeOut -Raw) -match '(?m)^ACQUIRED\s*$') 'the released probe must report acquisition after the shared wait diagnostic'
        } finally {
            if ($probe -and -not $probe.HasExited) { Stop-Process -Id $probe.Id -Force -ErrorAction SilentlyContinue }
            if ($probe) { $probe.WaitForExit(10000) | Out-Null }
        }
    }

    Test-Case 'Linux managed process seam preserves working directory and exit code' {
        Assert-LinuxAdapterReady
        $calls = [System.Collections.Generic.List[object]]::new()
        $workingDirectory = Join-Path $fixtureRoot 'working-directory'
        New-Item -ItemType Directory -Force -Path $workingDirectory | Out-Null
        $runner = {
            param([string]$Executable, [string[]]$Arguments, [string]$WorkingDirectory)
            [void]$calls.Add([PSCustomObject]@{
                Executable = $Executable
                Arguments = @($Arguments)
                WorkingDirectory = $WorkingDirectory
            })
            return 37
        }.GetNewClosure()
        $code = Invoke-ManagedProcess -Exe 'cargo' -CmdArgs @('test', '--package', 'fixture') `
            -WorkingDirectory $workingDirectory -SelfCgroupText "0::/delegated/supervisor/worker`n" `
            -MountInfoText $mountInfo -ReadFile (New-Reader -Files $validCgroupFiles) -ProcessInvoker $runner
        Assert-Equal 37 $code 'the adapter must return the injected process exit code unchanged'
        Assert-Equal 1 $calls.Count 'exactly one process must be launched'
        Assert-Equal 'cargo' $calls[0].Executable
        Assert-Equal $workingDirectory $calls[0].WorkingDirectory
        Assert-Equal 'test' $calls[0].Arguments[0]
    }

    Test-Case 'Linux managed process refuses before the process seam when cgroup evidence is malformed' {
        Assert-LinuxAdapterReady
        $called = @{ Value = $false }
        $runner = {
            param([string]$Executable, [string[]]$Arguments, [string]$WorkingDirectory)
            $called.Value = $true
            return 0
        }.GetNewClosure()
        $invalidFiles = @{} + $validCgroupFiles
        $invalidFiles['/cg d/supervisor/worker/memory.max'] = "not-a-number`n"
        $threw = $false
        $detail = ''
        try {
            Invoke-ManagedProcess -Exe 'cargo' -CmdArgs @('build') -WorkingDirectory $fixtureRoot `
                -SelfCgroupText "0::/delegated/supervisor/worker`n" -MountInfoText $mountInfo `
                -ReadFile (New-Reader -Files $invalidFiles) -ProcessInvoker $runner
        } catch {
            $threw = $true
            $detail = $_.Exception.Message
        }
        Assert-True $threw 'malformed cgroup evidence must refuse before process launch'
        Assert-True ($detail -match 'malformed memory\.max at .*/memory\.max') `
            "the refusal must preserve the malformed memory.max diagnostic: $detail"
        Assert-False $called.Value 'the process must never be called after a failed host proof'
    }
} finally {
    Remove-Item -LiteralPath $fixtureRoot -Recurse -Force -ErrorAction SilentlyContinue
}

Write-TestSummary
