<#
  .DESCRIPTION
  Runs every rust/tools/tests/*.tests.ps1 file as its own child pwsh process (each one calls
  `exit` via Write-TestSummary, which would otherwise tear down this aggregator too) and prints
  one overall pass/fail summary. Non-zero exit if any file failed.

  -ThrottleLimit N runs up to N files at once (default 1: serial, output streams live). Each file
  already runs in its own process and keeps its state in its own temp directories, so files do not
  share state; with N > 1 each file's output is held and printed whole, in name order, when it ends.

  Usage: pwsh -NoProfile -File rust/tools/tests/run-all.ps1 [-ThrottleLimit 4]
#>
[CmdletBinding()]
param([ValidateRange(1, 16)][int]$ThrottleLimit = 1)
$ErrorActionPreference = 'Stop'

# Started first when files run in parallel, so no slow file starts late; the report stays name-sorted.
$slowFirst = @('release.tests.ps1', 'calibration-pmc.tests.ps1', 'build-slot.tests.ps1', 'preland.tests.ps1')
# These bootstrap the native hygiene checker into the shared repo .tmp and target directories (repo-level state a private TEMP cannot isolate), so they run one after another.
$oneAtATime = @('comment-hygiene.tests.ps1', 'comment-hygiene-cache.tests.ps1', 'lint-gate.tests.ps1')
$files = @(Get-ChildItem -Path $PSScriptRoot -Filter '*.tests.ps1' | Sort-Object Name)
$overall = @()

if ($ThrottleLimit -le 1) {
    foreach ($f in $files) {
        Write-Host ''
        Write-Host "=== $($f.Name) ===" -ForegroundColor Cyan
        $text = & pwsh -NoProfile -File $f.FullName 2>&1 | ForEach-Object { Write-Host "$_"; "$_" } | Out-String
        $code = $LASTEXITCODE
        if ($code -eq 0 -and $text -notmatch '(?m)^\d+ test\(s\), \d+ failed') { Write-Host "$($f.Name) exited 0 without its test summary line: it stopped early." -ForegroundColor Red; $code = 1 }
        $overall += [PSCustomObject]@{ File = $f.Name; ExitCode = $code }
    }
} else {
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    # Work items are lists of files run in order: the one-at-a-time group is a single item, every other file its own.
    $serial = @($files | Where-Object { $oneAtATime -contains $_.Name })
    $rest = @($files | Where-Object { $oneAtATime -notcontains $_.Name })
    $items = @(,$serial) + @($rest | Where-Object { $slowFirst -contains $_.Name } | ForEach-Object { , @($_) }) + @($rest | Where-Object { $slowFirst -notcontains $_.Name } | ForEach-Object { , @($_) })
    $ran = @($items | ForEach-Object -ThrottleLimit $ThrottleLimit -Parallel {
        foreach ($f in $_) {
            $sw = [System.Diagnostics.Stopwatch]::StartNew()
            # A private PanGloss state root per file; TEMP stays shared (a private TEMP broke four files).
            $priv = Join-Path ([IO.Path]::GetTempPath()) ('pg-par-' + [guid]::NewGuid().ToString('N'))
            New-Item -ItemType Directory -Path (Join-Path $priv 'state') -Force | Out-Null
            # Same `pwsh -NoProfile -File` launch as the serial path, with the environment set on the child only.
            $psi = [System.Diagnostics.ProcessStartInfo]::new((Get-Process -Id $PID).Path)
            foreach ($a in @('-NoProfile', '-File', $f.FullName)) { $psi.ArgumentList.Add($a) }
            $psi.RedirectStandardOutput = $true
            $psi.RedirectStandardError = $true
            $psi.UseShellExecute = $false
            $psi.Environment['PANGLOSS_STATE_ROOT'] = Join-Path $priv 'state'
            $proc = [System.Diagnostics.Process]::Start($psi)
            $errTask = $proc.StandardError.ReadToEndAsync()
            $text = $proc.StandardOutput.ReadToEnd() + $errTask.GetAwaiter().GetResult()
            $proc.WaitForExit()
            $code = $proc.ExitCode
            if ($code -eq 0 -and $text -notmatch '(?m)^\d+ test\(s\), \d+ failed') { $text += "`n$($f.Name) exited 0 without its test summary line: it stopped early."; $code = 1 }
            Remove-Item -LiteralPath $priv -Recurse -Force -ErrorAction SilentlyContinue
            [PSCustomObject]@{ File = $f.Name; ExitCode = $code; Output = $text; Seconds = [math]::Round($sw.Elapsed.TotalSeconds, 1) }
        }
    })
    foreach ($r in ($ran | Sort-Object File)) {
        Write-Host ''
        Write-Host "=== $($r.File) ($($r.Seconds) s) ===" -ForegroundColor Cyan
        Write-Host $r.Output
        $overall += [PSCustomObject]@{ File = $r.File; ExitCode = $r.ExitCode }
    }
    Write-Host "ran $($files.Count) file(s) $ThrottleLimit at a time in $([math]::Round($clock.Elapsed.TotalSeconds, 1)) s"
}

Write-Host ''
Write-Host '===== rust/tools/tests summary =====' -ForegroundColor Cyan
$failed = @($overall | Where-Object { $_.ExitCode -ne 0 })
foreach ($r in $overall) {
    $status = if ($r.ExitCode -eq 0) { 'PASS' } else { 'FAIL' }
    $color = if ($r.ExitCode -eq 0) { 'Green' } else { 'Red' }
    Write-Host "  $status  $($r.File)" -ForegroundColor $color
}
Write-Host "$($overall.Count) file(s), $($failed.Count) failed" -ForegroundColor $(if ($failed.Count -eq 0) { 'Green' } else { 'Red' })

if ($failed.Count -gt 0) { exit 1 }
exit 0
