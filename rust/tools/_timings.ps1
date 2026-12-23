<#
  .DESCRIPTION
  Per-run timing receipts for pg.ps1: one JSON line per run in a per-machine log, so "how long does
  `pg.ps1 -Mode test` take here" is answered from data (median/p90 by mode: rust/tools/pg-timings.ps1).

  Log: ~/.cache/pangloss/timings/pg-runs.jsonl (XDG_CACHE_HOME honoured). PANGLOSS_TIMINGS_LOG=<path>
  redirects it, PANGLOSS_TIMINGS_LOG=off disables it. Fail-safe: every function here swallows its own
  errors, because a measurement aid must never change a run's result.

  Fields: ts (UTC), mode, worktree (slug), head, seed (build-seed restore result for this worktree:
  exact, ancestor, miss; null when unknown; restored-missing-target when pg.ps1 restored a vanished rust/target itself), slot_s (build/run slot wait), build_s, test_s,
  total_s, exit, packages (the -Package/-p names, comma-joined, or all), and, for a run that reached its
  build step, units (crates and programs rustc compiled), programs (test programs relinked) and new_mb
  (MB of the files in the build folder, rust/target or CARGO_TARGET_DIR, written since the build step began,
  hard-linked copies counted once). new_mb is not the run's SSD writes: it leaves out the sccache server's
  cache, temp files and doctest builds, and a build folder in RAM writes no SSD at all. Another run of the
  same worktree that compiles during this one is counted too. Older lines have none of these fields. Only runs that reach admission, a slot or the final exit are recorded; early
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

function Get-PgBuildOutput {
    <#
      .DESCRIPTION
      What Cargo built in -TargetDir since -SinceUtc: { units; programs; new_mb }, or $null when it cannot
      tell. Cargo rewrites <profile>/.fingerprint/<pkg>-<hash>/invoked.timestamp each time it runs rustc for
      a unit, so only those are looked at unless something was compiled; then one pass over the folder sizes
      the new files.
    #>
    param([string]$TargetDir, [datetime]$SinceUtc)
    try {
        # File times come from a coarser clock than UtcNow and can read a few milliseconds early.
        $since = $SinceUtc.AddMilliseconds(-50)
        # One spelling, or the profile roots below do not match the walked paths. Cargo runs in rust/, so a relative folder starts there.
        $TargetDir = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath($TargetDir, (Split-Path $PSScriptRoot)))
        $units = 0
        $testHashes = [System.Collections.Generic.HashSet[string]]::new()
        $profiles = [System.Collections.Generic.List[string]]::new()
        if ([IO.Directory]::Exists($TargetDir)) {
            # <target>/<profile>, or <target>/<triple>/<profile> for a cross build.
            foreach ($d in [IO.Directory]::GetDirectories($TargetDir)) {
                foreach ($p in @($d) + [IO.Directory]::GetDirectories($d)) {
                    if ([IO.Directory]::Exists("$p/.fingerprint")) { $profiles.Add($p) }
                }
            }
        }
        foreach ($p in $profiles) {
            foreach ($unit in [IO.Directory]::GetDirectories("$p/.fingerprint")) {
                # A missing file reads as 1601, so it is never new.
                if ([IO.File]::GetLastWriteTimeUtc("$unit/invoked.timestamp") -lt $since) { continue }
                $units++
                if ([IO.Directory]::GetFiles($unit, 'test-*').Length) { $null = $testHashes.Add($unit.Substring($unit.Length - 16)) }
            }
        }
        $programs = 0
        $bytes = [long]0
        if ($units) {
            $opts = [IO.EnumerationOptions]::new()
            $opts.RecurseSubdirectories = $true
            # The default also skips hidden entries, which on Linux is every dot name, .fingerprint included.
            $opts.AttributesToSkip = [IO.FileAttributes]::ReparsePoint
            $roots = [System.Collections.Generic.HashSet[string]]::new([string[]]$profiles)
            foreach ($f in [IO.DirectoryInfo]::new($TargetDir).EnumerateFiles('*', $opts)) {
                if ($f.LastWriteTimeUtc -lt $since) { continue }
                # Cargo hard-links finished programs to the profile root, examples/<name> and build-script-build.
                $parent = $f.DirectoryName
                if ($roots.Contains($parent) -or $f.BaseName -eq 'build-script-build') { continue }
                $hashed = $f.BaseName -match '-([0-9a-f]{16})$'
                $hash = if ($hashed) { $Matches[1] } else { '' }
                $folder = [IO.Path]::GetFileName($parent)
                if ($folder -eq 'examples' -and -not $hashed) { continue }
                $bytes += $f.Length
                if ($hashed -and $f.Extension -in @('', '.exe') -and $folder -in @('deps', 'examples') -and $testHashes.Contains($hash)) { $programs++ }
            }
        }
        return [PSCustomObject]@{ units = $units; programs = $programs; new_mb = [Math]::Round($bytes / 1MB, 1) }
    } catch { return $null }
}

function New-PgTimingRecord {
    param(
        [string]$Mode, [string]$RepoRoot, [int]$ExitCode, $SlotSeconds,
        [double]$BuildSeconds, [double]$TestSeconds, [double]$TotalSeconds,
        # A seed note for this run (a late restore) wins over the restore.log lookup.
        [string]$SeedOverride = '',
        [string[]]$Packages = @(),
        # Get-PgBuildOutput's result; $null leaves its three fields out of the record.
        $Output = $null,
        # Bytes the test processes sent to disk; $null where not measured.
        $TestWriteBytes = $null
    )
    $head = $null
    try { $head = (& git -C $RepoRoot rev-parse HEAD 2>$null | Out-String).Trim() } catch { }
    $rec = [ordered]@{
        ts       = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
        mode     = $Mode
        worktree = if ($RepoRoot) { Split-Path -Leaf $RepoRoot } else { $null }
        head     = if ($head) { $head } else { $null }
        seed     = if ($SeedOverride) { $SeedOverride } else { Get-PgSeedRestoreResult -RepoRoot $RepoRoot }
        slot_s   = $SlotSeconds
        build_s  = [Math]::Round($BuildSeconds, 1)
        test_s   = [Math]::Round($TestSeconds, 1)
        total_s  = [Math]::Round($TotalSeconds, 1)
        exit     = $ExitCode
        packages = if ($Packages) { $Packages -join ',' } else { 'all' }
    }
    if ($Output) {
        $rec.units = $Output.units
        $rec.programs = $Output.programs
        $rec.new_mb = $Output.new_mb
    }
    if ($null -ne $TestWriteBytes) { $rec.test_write_bytes = [long]$TestWriteBytes }
    $rec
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
      Count, median and p90 of total_s by mode and package selection (nearest-rank percentile), over rows whose
      exit is 0 unless -IncludeFailed. Unreadable lines are skipped. A median of a field that no row in the
      group carries is $null.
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
    $median = {
        param($Group, [string]$Field)
        $values = @($Group | ForEach-Object { if ($null -ne $_.$Field) { [double]$_.$Field } } | Sort-Object)
        & $pct $values 0.5
    }
    foreach ($g in ($rows | Group-Object mode, packages | Sort-Object Name)) {
        $tot = @($g.Group | ForEach-Object { [double]$_.total_s } | Sort-Object)
        $bld = @($g.Group | ForEach-Object { [double]$_.build_s } | Sort-Object)
        $tst = @($g.Group | ForEach-Object { [double]$_.test_s } | Sort-Object)
        [PSCustomObject]@{
            Mode = $g.Group[0].mode; Packages = $g.Group[0].packages; N = $g.Count
            MedianTotal = (& $pct $tot 0.5); P90Total = (& $pct $tot 0.9)
            MedianBuild = (& $pct $bld 0.5); MedianTest = (& $pct $tst 0.5)
            MedianUnits = (& $median $g.Group 'units'); MedianPrograms = (& $median $g.Group 'programs')
            MedianNewMb = (& $median $g.Group 'new_mb')
        }
    }
}
