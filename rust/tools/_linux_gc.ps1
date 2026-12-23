# What the slot ledger reads about a Linux process from /proc.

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
