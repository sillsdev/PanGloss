<#
  .DESCRIPTION
  Runs the rust/tools/tests/*.tests.ps1 scripts, each as its own child pwsh process, up to -ThrottleLimit at once,
  prints each script's output and one summary. Name scripts to run only those, for example
  `run-all.ps1 pg-timings admit-gate`; with no name every script runs.

  Where a tmpfs exists (Linux outside CI) all scripts share one temp root in RAM, capped like a test run's
  (_test-tmp.ps1; PANGLOSS_TEST_TMP_CAP_MB), with their cache home in it, and what they send to disk is measured
  through test-write-runner.sh: all scripts together should send at most 2 MB, the release-*.tests.ps1 scripts 10 MB more; more prints a warning. Each run appends the total
  to the run log (_timings.ps1).

  Exit codes: 0 every script passed; 1 a script failed, stopped early or did not report; 46 the temp root had no
  room or passed its cap.

  Usage: pwsh -NoProfile -File rust/tools/tests/run-all.ps1 [name ...] [-ThrottleLimit 4]
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0, ValueFromRemainingArguments = $true)][string[]]$Name = @(),
    [ValidateRange(1, 16)][int]$ThrottleLimit = 4
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\..\_common.ps1"
. "$PSScriptRoot\..\_timings.ps1"

# What the scripts of one run may send to disk before it warns.
$script:ToolTestWriteLimitBytes = 2MB
# Higher for the release scripts: they push in fixture repositories, and a git guard may write state to disk on each push.
$script:ReleaseToolTestWriteLimitBytes = 10MB
$script:ReleaseToolTests = @('release-corpus-check.tests.ps1', 'release-lock-check.tests.ps1', 'release-prepare.tests.ps1', 'release-tag.tests.ps1')

function Get-ToolTestEnvironment {
    <#
      .DESCRIPTION
      Pure: the variables each script gets. With the root in RAM the cache home moves there too, because every pwsh
      start rewrites its startup profile under it; the checker store stays the real one, so no script builds it again in
      RAM. -SccacheDir is passed on only when the machine sets one.
    #>
    param(
        [AllowNull()][string]$Root, [bool]$InRam,
        [string]$CacheHome = $(if ($env:XDG_CACHE_HOME) { $env:XDG_CACHE_HOME } else { Join-Path $HOME '.cache' }),
        [string]$HygieneStore = $env:PANGLOSS_HYGIENE_STORE,
        [string]$SccacheDir = $env:SCCACHE_DIR
    )
    $set = [ordered]@{}
    if (-not $Root) { return $set }
    $set.TMPDIR = $Root
    if (-not $InRam) { return $set }
    $set.XDG_CACHE_HOME = "$Root/cache"
    $set.PANGLOSS_HYGIENE_STORE = if ($HygieneStore) { $HygieneStore } else { "$CacheHome/pangloss/comment-hygiene" }
    if ($SccacheDir) { $set.SCCACHE_DIR = $SccacheDir }
    return $set
}

function Get-ToolTestSccacheDir {
    <# .DESCRIPTION SCCACHE_DIR as a pg.ps1 run would see it: the caller's, else stile's build env, else $null. This process's environment is left as it was. #>
    param([scriptblock]$StileRunner)
    $names = 'SCCACHE_DIR', 'SCCACHE_CACHE_SIZE', 'SCCACHE_SERVER_PORT'
    $saved = @{}
    foreach ($n in $names) { $saved[$n] = [Environment]::GetEnvironmentVariable($n) }
    try {
        if ($StileRunner) { Import-StileSccacheEnv -StileRunner $StileRunner } else { Import-StileSccacheEnv }
        return $env:SCCACHE_DIR
    } catch {
        Write-Host "[run-all] stile gave no sccache folder: $_" -ForegroundColor Yellow
    } finally {
        foreach ($n in $names) { [Environment]::SetEnvironmentVariable($n, $saved[$n]) }
    }
}

function Invoke-ToolTests {
    <#
      .DESCRIPTION
      Runs the scripts and returns { Results; CapProblem; RamProblem; Measured; Seconds }. Each result is
      { File; ExitCode; Seconds; Written; Output }; Written is $null where writes are not measured. Nothing runs, and
      RamProblem says why, when there is no RAM for the temp root. This process's environment is left as it was.
    #>
    param(
        [Parameter(Mandatory)][IO.FileInfo[]]$Files,
        [int]$Throttle = 4,
        [string]$RustRoot = '',
        [long]$Cap = (Get-PgTmpCapBytes),
        [scriptblock]$ResolveChecker = { . (Join-Path $PSScriptRoot '../_comment-hygiene-tool.ps1'); $null = Resolve-HygieneTool },
        [string]$CacheHome = $(if ($env:XDG_CACHE_HOME) { $env:XDG_CACHE_HOME } else { Join-Path $HOME '.cache' }),
        [scriptblock]$StileRunner
    )
    $clock = [Diagnostics.Stopwatch]::StartNew()
    # Built here if it is missing: a script would otherwise build it with its temp files and stable path in RAM.
    if (-not $IsWindows -and $RustRoot -and (Test-Path -LiteralPath (Join-Path $RustRoot 'crates/pg-comment-hygiene'))) {
        try { & $ResolveChecker } catch { Write-Host "[run-all] the comment checker could not be prepared: $_" -ForegroundColor Yellow }
    }
    $entered = Enter-PgRunTempRoot -LeaveProcessEnv -Cap $Cap
    if ($entered.Blocker) { return [PSCustomObject]@{ Results = @(); CapProblem = $null; RamProblem = $entered.Blocker.Message; Measured = $false; Seconds = 0 } }
    # Each script keeps its PanGloss state in a folder of its own.
    $state = Join-Path $(if ($entered.Root) { $entered.Root } else { [IO.Path]::GetTempPath() }) "pg-state-$([guid]::NewGuid().ToString('N'))"
    $guard = if ($entered.InRam) { Start-PgTmpCapGuard -Root $entered.Root -Cap $Cap }
    $peak = $null
    try {
        $sccacheDir = if ($entered.InRam) { Get-ToolTestSccacheDir -StileRunner $StileRunner }
        if ($entered.InRam -and -not $sccacheDir) {
            # sccache's default folder is under the cache home: a link keeps it on the real one without setting SCCACHE_DIR, which would override its config file.
            New-Item -ItemType Directory -Force -Path (Join-Path $entered.Root 'cache'), (Join-Path $CacheHome 'sccache') | Out-Null
            New-Item -ItemType SymbolicLink -Path (Join-Path $entered.Root 'cache/sccache') -Target (Join-Path $CacheHome 'sccache') | Out-Null
        }
        $environment = Get-ToolTestEnvironment -Root $entered.Root -InRam $entered.InRam -CacheHome $CacheHome -SccacheDir $sccacheDir
        $measured = $entered.InRam -and (Test-Path -LiteralPath '/proc/self/io')
        $logRoot = if ($measured) { $entered.Root }
        $runner = Join-Path $PSScriptRoot '../test-write-runner.sh'
        # These bootstrap the native hygiene checker into the shared repo .tmp and target folders, so they run one after another; the slow scripts start first.
        $oneAtATime = @('comment-hygiene.tests.ps1', 'comment-hygiene-cache.tests.ps1', 'lint-gate.tests.ps1')
        $slowFirst = @('release.tests.ps1', 'calibration-pmc.tests.ps1', 'build-slot.tests.ps1')
        $serial = @($Files | Where-Object { $oneAtATime -contains $_.Name })
        $rest = @($Files | Where-Object { $oneAtATime -notcontains $_.Name })
        $items = @(if ($serial) { , $serial }) + @($rest | Where-Object { $slowFirst -contains $_.Name } | ForEach-Object { , @($_) }) + @($rest | Where-Object { $slowFirst -notcontains $_.Name } | ForEach-Object { , @($_) })
        $results = @($items | ForEach-Object -ThrottleLimit $Throttle -Parallel {
            foreach ($file in $_) {
                $sw = [Diagnostics.Stopwatch]::StartNew()
                $own = Join-Path $using:state $file.Name
                New-Item -ItemType Directory -Force -Path $own | Out-Null
                $pwsh = (Get-Process -Id $PID).Path
                $command = @($pwsh, '-NoProfile', '-File', $file.FullName)
                $log = $null
                if ($using:logRoot) {
                    $log = Join-Path $using:logRoot "writes-$($file.Name).tsv"
                    $command = @('bash', $using:runner, 'env', '-u', 'PANGLOSS_TEST_WRITE_LOG') + $command
                }
                $psi = [Diagnostics.ProcessStartInfo]::new($command[0])
                foreach ($a in $command[1..($command.Count - 1)]) { $psi.ArgumentList.Add($a) }
                $psi.RedirectStandardOutput = $true
                $psi.RedirectStandardError = $true
                $psi.UseShellExecute = $false
                $psi.Environment['PANGLOSS_STATE_ROOT'] = $own
                foreach ($entry in ($using:environment).GetEnumerator()) { $psi.Environment[$entry.Key] = $entry.Value }
                if ($log) { $psi.Environment['PANGLOSS_TEST_WRITE_LOG'] = $log }
                $proc = [Diagnostics.Process]::Start($psi)
                $errTask = $proc.StandardError.ReadToEndAsync()
                $out = $proc.StandardOutput.ReadToEnd() + $errTask.GetAwaiter().GetResult()
                $proc.WaitForExit()
                $code = $proc.ExitCode
                $written = $null
                if ($log -and (Test-Path -LiteralPath $log)) {
                    foreach ($line in [IO.File]::ReadAllLines($log)) { if ($line -match '^(\d+)\t') { $written = [long]$Matches[1] } }
                }
                # Exit 0 with no summary line means the script stopped early.
                if ($code -eq 0 -and $out -notmatch '(?m)^\d+ test\(s\), \d+ failed') { $out += "`n$($file.Name) exited 0 without its test summary line: it stopped early."; $code = 1 }
                [PSCustomObject]@{ File = $file.Name; ExitCode = $code; Seconds = [Math]::Round($sw.Elapsed.TotalSeconds, 1); Written = $written; Output = $out }
            }
        })
    } finally {
        $peak = Stop-PgTmpCapGuard $guard
        if ($peak) { Write-Host "[run-all] temp root peak $(Format-PgBytes $peak.Peak) in RAM, cap $(Format-PgBytes $peak.Cap)" -ForegroundColor DarkGray }
        Remove-Item -LiteralPath $state -Recurse -Force -ErrorAction SilentlyContinue
        Remove-PgRunTempRoot -Root $entered.Root -PreviousTmpDir $entered.PreviousTmpDir
    }
    $capProblem = if ($peak -and $peak.Exceeded) { Get-PgCapMessage -Peak $peak.Peak -Cap $peak.Cap }
    return [PSCustomObject]@{ Results = $results; CapProblem = $capProblem; RamProblem = $null; Measured = $measured; Seconds = $clock.Elapsed.TotalSeconds }
}

function Get-ToolTestVerdict {
    <#
      .DESCRIPTION
      Pure: { ExitCode; Detail; Warnings } for one Invoke-ToolTests result. A passed cap fails although the guard
      stopped the scripts by killing them. Writes over the limit, or not measured, only warn.
    #>
    param([Parameter(Mandatory)]$Run, [Parameter(Mandatory)][int]$Expected, [long]$WriteLimit = $script:ToolTestWriteLimitBytes, [long]$ReleaseWriteLimit = $script:ReleaseToolTestWriteLimitBytes)
    $warnings = [Collections.Generic.List[string]]::new()
    $verdict = { param($code, $detail) [PSCustomObject]@{ ExitCode = $code; Detail = $detail; Warnings = @($warnings) } }
    if ($Run.RamProblem) { return & $verdict $script:ExitCodeTestTmpRam $Run.RamProblem }
    $results = @($Run.Results)
    $failed = @($results | Where-Object { $_.ExitCode -ne 0 })
    $names = ($failed | ForEach-Object File) -join ', '
    if ($Run.CapProblem) { return & $verdict $script:ExitCodeTestTmpRam "$($Run.CapProblem)$(if ($names) { " Stopped or failed: $names" })" }
    if ($results.Count -ne $Expected) { return & $verdict 1 "only $($results.Count) of $Expected script(s) reported" }
    if ($Run.Measured) {
        $release = @($results | Where-Object { $_.File -in $script:ReleaseToolTests })
        $others = @($results | Where-Object { $_.File -notin $script:ReleaseToolTests })
        foreach ($group in @(@{ Name = 'tool tests'; Rows = $others; Limit = $WriteLimit }, @{ Name = 'release tool tests'; Rows = $release; Limit = $ReleaseWriteLimit })) {
            $sum = [long]($group.Rows | Measure-Object Written -Sum).Sum
            if ($sum -le $group.Limit) { continue }
            $top = @($group.Rows | Sort-Object Written -Descending | Select-Object -First 3 | ForEach-Object { "$($_.File) $(Format-PgBytes $_.Written)" })
            $warnings.Add("$($group.Name) sent $(Format-PgBytes $sum) to disk, over the $(Format-PgBytes $group.Limit) limit; largest: $($top -join ', ')")
        }
        $unmeasured = @($results | Where-Object { $null -eq $_.Written } | ForEach-Object File)
        if ($unmeasured.Count -gt 0) { $warnings.Add("disk writes were not measured for: $($unmeasured -join ', ')") }
    }
    if ($failed.Count -gt 0) { return & $verdict 1 "$($failed.Count) of $($results.Count) failed: $names" }
    $wrote = if ($Run.Measured) { "wrote $(Format-PgBytes ([long]($results | Measure-Object Written -Sum).Sum)) to disk" } else { 'disk writes not measured here' }
    return & $verdict 0 "$($results.Count) script(s) passed; $wrote"
}

if ($MyInvocation.InvocationName -eq '.') { return }

$all = @(Get-ChildItem -Path $PSScriptRoot -Filter '*.tests.ps1' | Sort-Object Name)
$files = $all
if ($Name) {
    $files = @(foreach ($n in $Name) {
            $hit = $all | Where-Object { $_.Name -in @($n, "$n.tests.ps1") }
            if (-not $hit) { Write-Host "[run-all] no script named $n in $PSScriptRoot" -ForegroundColor Red; exit 2 }
            $hit
        })
}
$run = Invoke-ToolTests -Files $files -Throttle $ThrottleLimit -RustRoot (Join-Path $PSScriptRoot '../..')
foreach ($r in ($run.Results | Sort-Object File)) {
    Write-Host ''
    Write-Host "=== $($r.File) ($($r.Seconds) s) ===" -ForegroundColor Cyan
    Write-Host $r.Output
}
Write-Host ''
Write-Host '===== rust/tools/tests summary =====' -ForegroundColor Cyan
foreach ($r in ($run.Results | Sort-Object File)) {
    Write-Host "  $(if ($r.ExitCode -eq 0) { 'PASS' } else { 'FAIL' })  $($r.File)" -ForegroundColor $(if ($r.ExitCode -eq 0) { 'Green' } else { 'Red' })
}
$verdict = Get-ToolTestVerdict -Run $run -Expected $files.Count
foreach ($warning in $verdict.Warnings) { Write-Host "[run-all] WARNING: $warning" -ForegroundColor Yellow }
$written = if ($run.Measured) { [long]($run.Results | Measure-Object Written -Sum).Sum }
$null = Write-PgTimingRecord -Record (New-PgTimingRecord -Mode 'tool-tests' -RepoRoot (Get-RepoRoot) -ExitCode $verdict.ExitCode -SlotSeconds $null `
    -BuildSeconds 0 -TestSeconds $run.Seconds -TotalSeconds $run.Seconds -TestWriteBytes $written)
Write-Host "$($files.Count) file(s), $(@($run.Results | Where-Object { $_.ExitCode -ne 0 }).Count) failed, $([Math]::Round($run.Seconds, 1)) s: $($verdict.Detail)" -ForegroundColor $(if ($verdict.ExitCode -eq 0) { 'Green' } else { 'Red' })
exit $verdict.ExitCode
