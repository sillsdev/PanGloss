<#
  .DESCRIPTION
  Per-run timing receipts for pg.ps1: one JSON line per run in a per-machine log, so "how long does
  `pg.ps1 -Mode test` take here" is answered from data (median/p90 by mode: rust/tools/pg-timings.ps1).

  Log: ~/.cache/pangloss/timings/pg-runs.jsonl (XDG_CACHE_HOME honoured). PANGLOSS_TIMINGS_LOG=<path>
  redirects it, PANGLOSS_TIMINGS_LOG=off disables it. Fail-safe: every function here swallows its own
  errors, because a measurement aid must never change a run's result.

  Fields: ts (UTC), mode, worktree (slug), head, seed (build-seed restore result for this worktree:
  exact, ancestor, miss; null when unknown; restored-missing-target when pg.ps1 restored a vanished rust/target itself), admit_s, slot_s (build/run slot wait), build_s, test_s,
  total_s, exit. Only runs that reach admission, a slot or the final exit are recorded; early
  usage errors and the non-cargo utility modes that exit before that are not.
#>

function Get-PgTimingsLogPath {
    param([string]$Override = "$env:PANGLOSS_TIMINGS_LOG")
    if ($Override -eq 'off') { return $null }
    if ($Override) { return $Override }
    $cache = if ($env:XDG_CACHE_HOME) { $env:XDG_CACHE_HOME } else { Join-Path $HOME '.cache' }
    return (Join-Path (Join-Path $cache 'pangloss') 'timings/pg-runs.jsonl')
}

function Get-PgSeedRestoreResult {
    <#
      .DESCRIPTION
      The build-seed restore result (exact, ancestor, miss) last logged for this worktree, or $null.
    #>
    param([string]$RepoRoot)
    try {
        $common = (& git -C $RepoRoot rev-parse --path-format=absolute --git-common-dir 2>$null | Out-String).Trim()
        if (-not $common) { return $null }
        $log = Join-Path (Join-Path $common 'pangloss-build-seed') 'restore.log'
        if (-not (Test-Path -LiteralPath $log)) { return $null }
        $mine = @(Get-Content -LiteralPath $log -Tail 400 | Where-Object { $_.EndsWith("`t$RepoRoot") })
        if ($mine.Count -eq 0) { return $null }
        return ($mine[-1] -split "`t")[1]
    } catch { return $null }
}

function New-PgTimingRecord {
    param(
        [string]$Mode, [string]$RepoRoot, [int]$ExitCode, $AdmitSeconds, $SlotSeconds, [int[]]$AdmitJobs = @(),
        [double]$BuildSeconds, [double]$TestSeconds, [double]$TotalSeconds,
        # A seed note for this run (a late restore) wins over the restore.log lookup.
        [string]$SeedOverride = ''
    )
    $head = $null
    try { $head = (& git -C $RepoRoot rev-parse HEAD 2>$null | Out-String).Trim() } catch { }
    [ordered]@{
        ts       = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
        mode     = $Mode
        worktree = if ($RepoRoot) { Split-Path -Leaf $RepoRoot } else { $null }
        head     = if ($head) { $head } else { $null }
        seed     = if ($SeedOverride) { $SeedOverride } else { Get-PgSeedRestoreResult -RepoRoot $RepoRoot }
        admit_s  = $AdmitSeconds
        slot_s   = $SlotSeconds
        admit_jobs = @($AdmitJobs)
        build_s  = [Math]::Round($BuildSeconds, 1)
        test_s   = [Math]::Round($TestSeconds, 1)
        total_s  = [Math]::Round($TotalSeconds, 1)
        exit     = $ExitCode
    }
}

function Write-PgTimingRecord {
    <#
      .DESCRIPTION
      Appends one compact JSON line. Returns $true when written, $false when disabled or failed; never throws.
    #>
    param($Record, [string]$LogPath = (Get-PgTimingsLogPath))
    try {
        if (-not $LogPath) { return $false }
        $dir = Split-Path -Parent $LogPath
        if ($dir) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
        $line = ($Record | ConvertTo-Json -Compress -Depth 4) + "`n"
        # An exclusive open (FileShare.None: a lock on Windows, flock on Linux) serialises concurrent runs, because .NET's Append mode seeks to the end and races without it. A few short retries wait out another writer.
        $bytes = [System.Text.UTF8Encoding]::new($false).GetBytes($line)
        for ($try = 0; $try -lt 12; $try++) {
            try {
                $fs = [System.IO.FileStream]::new($LogPath, [System.IO.FileMode]::Append, [System.IO.FileAccess]::Write, [System.IO.FileShare]::None)
                try { $fs.Write($bytes, 0, $bytes.Length); $fs.Flush() } finally { $fs.Dispose() }
                return $true
            } catch [System.IO.IOException] { Start-Sleep -Milliseconds (10 * ($try + 1)) }
        }
        return $false
    } catch { return $false }
}

function Get-PgTimingSummary {
    <#
      .DESCRIPTION
      Count, median and p90 of total_s by mode (nearest-rank percentile), over rows whose exit is 0 unless
      -IncludeFailed. Unreadable lines are skipped.
    #>
    param([string]$LogPath = (Get-PgTimingsLogPath), [switch]$IncludeFailed, [string]$Mode = '')
    if (-not $LogPath -or -not (Test-Path -LiteralPath $LogPath)) { return @() }
    $rows = foreach ($l in Get-Content -LiteralPath $LogPath) {
        try { $l | ConvertFrom-Json } catch { }
    }
    $rows = @($rows | Where-Object { $_ -and $null -ne $_.total_s -and ($IncludeFailed -or $_.exit -eq 0) -and (-not $Mode -or $_.mode -eq $Mode) })
    $pct = {
        param([double[]]$Sorted, [double]$P)
        if ($Sorted.Count -eq 0) { return $null }
        $rank = [Math]::Max(1, [int][Math]::Ceiling($P * $Sorted.Count))
        $Sorted[$rank - 1]
    }
    foreach ($g in ($rows | Group-Object mode | Sort-Object Name)) {
        $tot = @($g.Group | ForEach-Object { [double]$_.total_s } | Sort-Object)
        $bld = @($g.Group | ForEach-Object { [double]$_.build_s } | Sort-Object)
        $tst = @($g.Group | ForEach-Object { [double]$_.test_s } | Sort-Object)
        [PSCustomObject]@{
            Mode = $g.Name; N = $g.Count
            MedianTotal = (& $pct $tot 0.5); P90Total = (& $pct $tot 0.9)
            MedianBuild = (& $pct $bld 0.5); MedianTest = (& $pct $tst 0.5)
        }
    }
}
