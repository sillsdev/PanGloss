# Linux implementation of the managed-build platform seam, loaded by Import-PanGlossPlatformAdapter; functions use global scope because a dot-source inside that importer function would discard the overrides on return.

function global:Read-LinuxPlatformText {
    param([Parameter(Mandatory)][string]$Path)
    $text = [System.IO.File]::ReadAllText($Path)
    # An empty read is a control that cannot act: name the file here rather than let a downstream mandatory-parameter binding fail.
    if ([string]::IsNullOrEmpty($text)) { throw "$Path read as empty, so this host exposes none of the state it is read for" }
    return $text
}

function global:Convert-LinuxKiBToBytes {
    param([Parameter(Mandatory)][string]$Value, [Parameter(Mandatory)][string]$Field)
    if ($Value -notmatch '^[0-9]+$') { throw "$Field is not an unsigned KiB value" }
    try { $kib = [System.Numerics.BigInteger]::Parse($Value, [Globalization.CultureInfo]::InvariantCulture) } catch { throw "$Field is not numeric" }
    $bytes = $kib * 1024
    if ($bytes -gt [long]::MaxValue) { throw "$Field overflows Int64 after KiB conversion" }
    return [long]$bytes
}

function global:Get-LinuxMemorySnapshot {
    param([string]$MeminfoPath = '/proc/meminfo')
    $text = Read-LinuxPlatformText -Path $MeminfoPath
    $values = @{}
    foreach ($line in ($text -split "`r?`n")) {
        if ($line -match '^([A-Za-z_]+):\s+([0-9]+)\s+kB\s*$') {
            if ($values.ContainsKey($Matches[1])) { throw "duplicate $($Matches[1]) in $MeminfoPath" }
            $values[$Matches[1]] = $Matches[2]
        }
    }
    $fields = @('MemTotal', 'MemAvailable', 'CommitLimit', 'Committed_AS')
    $bytes = @{}
    foreach ($field in $fields) {
        if (-not $values.ContainsKey($field)) { throw "missing $field in $MeminfoPath" }
        $bytes[$field] = Convert-LinuxKiBToBytes -Value ([string]$values[$field]) -Field $field
    }
    return [PSCustomObject]@{
        TotalBytes        = [long]$bytes.MemTotal
        AvailableBytes    = [long]$bytes.MemAvailable
        CommitLimitBytes  = [long]$bytes.CommitLimit
        CommittedBytes    = [long]$bytes.Committed_AS
    }
}

function global:Get-AvailableMemoryGB {
    $snapshot = Get-LinuxMemorySnapshot
    return [math]::Round(([double]$snapshot.AvailableBytes) / 1GB, 1)
}

function global:Get-TotalMemoryGB {
    $snapshot = Get-LinuxMemorySnapshot
    return [math]::Round(([double]$snapshot.TotalBytes) / 1GB, 1)
}

function global:Get-CommitChargeGB {
    $snapshot = Get-LinuxMemorySnapshot
    $limit = [math]::Round(([double]$snapshot.CommitLimitBytes) / 1GB, 1)
    $committed = [math]::Round(([double]$snapshot.CommittedBytes) / 1GB, 1)
    $free = [math]::Round(($limit - $committed), 1)
    return [PSCustomObject]@{
        LimitGB     = $limit
        FreeGB      = $free
        CommittedGB = $committed
        PercentUsed = if ($limit -gt 0) { [int][math]::Round(($committed / $limit) * 100) } else { $null }
    }
}

function global:Get-LinuxFreeSpaceGB {
    param([string]$Path)
    if ([string]::IsNullOrWhiteSpace($Path) -or -not (Test-Path -LiteralPath $Path)) { return $null }
    try {
        $line = & df -Pk -- $Path 2>$null | Select-Object -Last 1
        if ($line -notmatch '^\S+\s+(\d+)\s+(\d+)\s+(\d+)\s+') { return $null }
        return [math]::Round(([double]$Matches[3] * 1KB) / 1GB, 1)
    } catch { return $null }
}

function global:Resolve-LinuxTargetDir {
    param([string]$RustRoot, [scriptblock]$DirectoryCreator = { param([string]$Path) New-Item -ItemType Directory -Force -Path $Path | Out-Null })
    $root = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } elseif ($env:PANGLOSS_SSD_CACHE_ROOT) { $env:PANGLOSS_SSD_CACHE_ROOT } elseif ($env:PANGLOSS_TARGET_ROOT) { $env:PANGLOSS_TARGET_ROOT } elseif ($env:PANGLOSS_CARGO_CACHE_ROOT) { $env:PANGLOSS_CARGO_CACHE_ROOT } else { $null }
    if (-not $root) { return $null }
    if (-not [System.IO.Path]::IsPathRooted($root)) { throw "Linux target root must be an absolute path: $root" }
    # An explicit CARGO_TARGET_DIR is honoured as given, but still created: the ownership marker is written into it next.
    if ($env:CARGO_TARGET_DIR) { & $DirectoryCreator $root; return $root }
    $target = $root.TrimEnd('/') + '/' + (Get-WorktreeSlug -RustRoot $RustRoot)
    & $DirectoryCreator $target
    return $target
}

function global:Use-LinuxSccache {
    param(
        [scriptblock]$CommandResolver,
        [scriptblock]$DirectoryCreator = { param([string]$Path) New-Item -ItemType Directory -Force -Path $Path | Out-Null }
    )
    $sccacheExe = Resolve-SccacheExecutable -CommandResolver $CommandResolver
    if (-not $sccacheExe) { return $false }
    $oldWrapper = $env:RUSTC_WRAPPER
    $oldDir = $env:SCCACHE_DIR
    $oldSize = $env:SCCACHE_CACHE_SIZE
    $oldIdle = $env:SCCACHE_IDLE_TIMEOUT
    try {
        $env:RUSTC_WRAPPER = $sccacheExe
        # Whichever pg.ps1 first starts the shared daemon sets its environment: pin the idle timeout with the dir and size (the size comes from stile, see Import-StileSccacheEnv).
        if (-not $env:SCCACHE_IDLE_TIMEOUT) { $env:SCCACHE_IDLE_TIMEOUT = '0' }
        if (-not $env:SCCACHE_DIR -and $env:PANGLOSS_CARGO_CACHE_ROOT) {
            if (-not [System.IO.Path]::IsPathRooted($env:PANGLOSS_CARGO_CACHE_ROOT)) { throw "PANGLOSS_CARGO_CACHE_ROOT must be an absolute path: $($env:PANGLOSS_CARGO_CACHE_ROOT)" }
            $env:SCCACHE_DIR = $env:PANGLOSS_CARGO_CACHE_ROOT.TrimEnd('/') + '/sccache'
        }
        if ($env:SCCACHE_DIR) {
            if (-not [System.IO.Path]::IsPathRooted($env:SCCACHE_DIR)) { throw "SCCACHE_DIR must be an absolute path: $($env:SCCACHE_DIR)" }
            & $DirectoryCreator $env:SCCACHE_DIR
        }
        return $true
    } catch {
        # Put back exactly what the caller had (a caller-set SCCACHE_DIR stays theirs, an unset one stays unset).
        foreach ($pair in @(@('RUSTC_WRAPPER', $oldWrapper), @('SCCACHE_DIR', $oldDir), @('SCCACHE_CACHE_SIZE', $oldSize), @('SCCACHE_IDLE_TIMEOUT', $oldIdle))) {
            [Environment]::SetEnvironmentVariable($pair[0], $pair[1])
        }
        throw
    }
}

function global:Invoke-LinuxDirectProcess {
    param(
        [string]$Exe,
        [string[]]$CmdArgs,
        [string]$WorkingDirectory,
        [string]$CaptureStdoutPath = '',
        [ValidateSet('Idle', 'BelowNormal', 'Normal')][string]$Priority = 'BelowNormal',
        [scriptblock]$ProcessInvoker = $null
    )
    if ($ProcessInvoker) { return (& $ProcessInvoker $Exe @($CmdArgs) $WorkingDirectory) }
    $oldLocation = Get-Location
    # Set by Initialize-StableNamespace: cargo runs with the worktree mounted at a stable path (docs in AGENTS.md).
    $ns = $global:PgStableNs
    $fromStable = $null
    if ($ns -and $Exe -eq 'cargo') {
        $wrapped = New-StableNamespaceCommand -Exe $Exe -CmdArgs $CmdArgs -WorkingDirectory $WorkingDirectory `
            -RepoRoot $ns.RepoRoot -StableRoot $ns.StableRoot -CargoTargetDir "$env:CARGO_TARGET_DIR"
        $Exe = $wrapped.Exe; $CmdArgs = $wrapped.CmdArgs
        $fromStable = { param($l) ([string]$l).Replace($ns.StableRoot, $ns.RepoRoot) }
    }
    try {
        Set-Location -LiteralPath $WorkingDirectory
        if ($CaptureStdoutPath) {
            & $Exe @($CmdArgs) > $CaptureStdoutPath
        } elseif ($fromStable) {
            & $Exe @($CmdArgs) | ForEach-Object { [Console]::Out.WriteLine((& $fromStable $_)) }
        } else {
            & $Exe @($CmdArgs) | ForEach-Object { [Console]::Out.WriteLine([string]$_) }
        }
        return [int]$LASTEXITCODE
    } finally {
        Set-Location -LiteralPath $oldLocation
    }
}

function global:Invoke-ManagedProcess {
    param(
        [Parameter(Mandatory)][string]$Exe,
        [string[]]$CmdArgs = @(),
        [string]$WorkingDirectory,
        [string]$CaptureStdoutPath = '',
        [ValidateSet('Idle', 'BelowNormal', 'Normal')][string]$Priority = 'BelowNormal',
        [scriptblock]$ProcessInvoker = $null
    )
    return Invoke-LinuxDirectProcess -Exe $Exe -CmdArgs $CmdArgs -WorkingDirectory $WorkingDirectory `
        -CaptureStdoutPath $CaptureStdoutPath -Priority $Priority -ProcessInvoker $ProcessInvoker
}
