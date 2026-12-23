# What Linux reads from /proc: a process's identity for the slot ledger and the live build processes gc must not delete under.

function Get-LinuxProcLinkTarget {
    param([Parameter(Mandatory)][string]$Path)
    try {
        return [string](Get-Item -LiteralPath $Path -Force -ErrorAction Stop).LinkTarget
    } catch {
        return ''
    }
}

function Get-LinuxProcessRecord {
    param([Parameter(Mandatory)][int]$ProcessId, [string]$ProcRoot = '/proc')
    $path = Join-Path $ProcRoot "$ProcessId"
    $errorText = ''
    try {
        $stat = [System.IO.File]::ReadAllText((Join-Path $path 'stat'))
        $close = $stat.LastIndexOf(')')
        $open = $stat.IndexOf('(')
        if ($open -lt 0 -or $close -le $open) { throw 'malformed stat record' }
        $name = $stat.Substring($open + 1, $close - $open - 1)
        $fields = @($stat.Substring($close + 1).Trim() -split '\s+')
        if ($fields.Count -lt 20) { throw 'incomplete stat record' }
        $parentProcessId = [int]$fields[1]
        $startTicks = [long]$fields[19]
    } catch {
        return [PSCustomObject]@{
            ProcessId = $ProcessId; ParentProcessId = -1; Name = ''; Argv0 = ''; CommandLine = ''
            Arguments = @(); Cwd = ''; Exe = ''; Uid = $null; StartTicks = $null; IdentityError = $_.Exception.Message
        }
    }

    $uid = $null
    $arguments = @()
    try {
        $status = [System.IO.File]::ReadAllText((Join-Path $path 'status'))
        $uidMatch = [regex]::Match($status, '(?m)^Uid:\s+\d+\s+(\d+)')
        if (-not $uidMatch.Success) { throw 'effective UID is absent from status' }
        $uid = [int]$uidMatch.Groups[1].Value
    } catch {
        $errorText = "effective UID unavailable: $($_.Exception.Message)"
    }

    try {
        $bytes = [System.IO.File]::ReadAllBytes((Join-Path $path 'cmdline'))
        if ($bytes.Length -gt 0) {
            $arguments = @(([System.Text.Encoding]::UTF8.GetString($bytes) -split "`0") | Where-Object { $_.Length -gt 0 })
        }
    } catch {
        $detail = "command line unavailable: $($_.Exception.Message)"
        $errorText = if ($errorText) { "$errorText; $detail" } else { $detail }
    }

    $cwd = Get-LinuxProcLinkTarget -Path (Join-Path $path 'cwd')
    $exe = Get-LinuxProcLinkTarget -Path (Join-Path $path 'exe')
    $argv0 = if ($arguments.Count -gt 0) { [string]$arguments[0] } else { '' }
    return [PSCustomObject]@{
        ProcessId = $ProcessId; ParentProcessId = $parentProcessId; Name = $name; Argv0 = $argv0
        CommandLine = $arguments -join ' '; Arguments = $arguments; Cwd = $cwd; Exe = $exe
        Uid = $uid; StartTicks = $startTicks; IdentityError = $errorText
    }
}

function Get-LinuxEffectiveUid {
    param([string]$ProcRoot = '/proc')
    $status = [System.IO.File]::ReadAllText((Join-Path $ProcRoot 'self/status'))
    $match = [regex]::Match($status, '(?m)^Uid:\s+\d+\s+(\d+)')
    if (-not $match.Success) { throw "cannot read effective UID from $ProcRoot/self/status" }
    return [int]$match.Groups[1].Value
}

function Get-LinuxProcessSnapshot {
    param([string]$ProcRoot = '/proc', [int]$EffectiveUid = -1)
    if (-not (Test-Path -LiteralPath $ProcRoot -PathType Container)) {
        return [PSCustomObject]@{ Processes = @(); Failures = @("cannot enumerate proc root: $ProcRoot is unavailable"); EffectiveUid = $EffectiveUid }
    }
    if ($EffectiveUid -lt 0) {
        try { $EffectiveUid = Get-LinuxEffectiveUid -ProcRoot $ProcRoot } catch {
            return [PSCustomObject]@{ Processes = @(); Failures = @($_.Exception.Message); EffectiveUid = $null }
        }
    }
    $processes = @()
    $failures = @()
    try {
        $entries = @(Get-ChildItem -LiteralPath $ProcRoot -Directory -ErrorAction Stop | Where-Object { $_.Name -match '^\d+$' })
    } catch {
        return [PSCustomObject]@{ Processes = @(); Failures = @("cannot enumerate $ProcRoot`: $($_.Exception.Message)"); EffectiveUid = $EffectiveUid }
    }
    foreach ($entry in $entries) {
        $record = Get-LinuxProcessRecord -ProcessId ([int]$entry.Name) -ProcRoot $ProcRoot
        if ($record.IdentityError -and $record.Name -eq '') {
            if (Test-Path -LiteralPath $entry.FullName) { $failures += "PID $($entry.Name) could not be read: $($record.IdentityError)" }
            continue
        }
        $processes += $record
    }
    return [PSCustomObject]@{ Processes = $processes; Failures = $failures; EffectiveUid = $EffectiveUid }
}

function Get-LinuxGcProcessKind {
    param([Parameter(Mandatory)]$Process)
    $names = @([string]$Process.Name)
    if ($Process.Argv0) { $names += [System.IO.Path]::GetFileName([string]$Process.Argv0) }
    foreach ($name in $names) {
        switch -Regex ($name.ToLowerInvariant()) {
            '^(cargo|rustc|pangloss|cc|cc1|cc1plus|ld|ld\.lld|mold|rust-lld|link|lld)(-[0-9]+)?$' { return $name }
        }
    }
    $text = "$($Process.Argv0) $($Process.CommandLine)"
    if ($text -match '(?i)(?:^|/)target/(?:[^/]+/){1,2}deps/[^\s"'']+-[0-9a-f]{8,}(?:\s|$)' -and
        $text -match '(?i)(--test-threads|--nocapture|--ignored|--exact)') {
        return 'rust-test-binary'
    }
    return $null
}

function Get-LinuxGcTargetRoots {
    param()
    $roots = @()
    foreach ($candidate in @($env:PANGLOSS_SSD_CACHE_ROOT, $env:PANGLOSS_CARGO_CACHE_ROOT, $env:PANGLOSS_TARGET_ROOT)) {
        if (-not $candidate) { continue }
        if (-not [System.IO.Path]::IsPathRooted($candidate)) { throw "Linux managed-target root must be absolute: $candidate" }
        $roots += $candidate
    }
    $seen = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($root in $roots) {
        try {
            $full = [System.IO.Path]::GetFullPath($root)
            if ($full -eq [System.IO.Path]::GetPathRoot($full)) { continue }
            if ($seen.Add($full)) { $full }
        } catch {}
    }
}

function Get-LinuxLiveBuildProcesses {
    param([object[]]$Snapshot = $null)
    if ($null -eq $Snapshot) {
        $census = Get-LinuxProcessSnapshot
        if ($census.Failures.Count -gt 0) { throw "cannot safely inspect Linux build processes: $($census.Failures -join '; ')" }
        $Snapshot = $census.Processes
    }
    return @($Snapshot | Where-Object {
        (Get-LinuxGcProcessKind -Process $_) -or $_.Name -in @('sccache', 'cargo-nextest')
    })
}
