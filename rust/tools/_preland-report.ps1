<#
  .DESCRIPTION
  The saved report of `pg.ps1 -Mode preland` and the one line that ends the OUTER process's output (#1346).

  The inner run (under `stile run`) prints the full report; the outer process passes it through to its own output and keeps
  a copy here, so a caller that redirected output to a file still finds which check failed, and a caller that lost the output
  finds the copy.

  Store: ~/.cache/pangloss/preland-reports/ (XDG_CACHE_HOME honoured; PANGLOSS_PRELAND_REPORTS=<dir> moves it):
  preland-<head8>-<UTC time>.log per run, the newest 20 kept, and latest.log, a copy of the newest. The file holds a header
  (time, head, exit code and its meaning) and the preland output lines only: no environment, and lines that look like
  secrets are masked. Every function swallows its own errors: a report problem never changes preland's exit code.
#>

$script:PrelandReportKeep = 20

function Get-PrelandReportDir {
    param([string]$Override = "$env:PANGLOSS_PRELAND_REPORTS")
    if ($Override) { return $Override }
    $cache = if ($env:XDG_CACHE_HOME) { $env:XDG_CACHE_HOME } else { Join-Path $HOME '.cache' }
    return (Join-Path (Join-Path $cache 'pangloss') 'preland-reports')
}

function Get-PrelandExitMeaning {
    <# .DESCRIPTION Pure: what a preland exit code means, in words a caller can act on. #>
    param([int]$ExitCode)
    switch ($ExitCode) {
        0 { 'passed' }
        42 { 'a check FAILED' }
        43 { 'a build-slot or admission wait TIMED OUT and no check failed; rerun when slots free up' }
        137 { 'KILLED by the memory limit, not a failed check; free memory and rerun' }
        124 { 'stile killed the run at its timeout' }
        default { "exited $ExitCode before preland reported a verdict (admission refused, a crash or a stile error; see the report)" }
    }
}

function Get-PrelandFailedChecks {
    <# .DESCRIPTION Pure: `name` of each FAIL, `name (timed out)` of each TIMEOUT and `name (not run)` of each NOT RUN row of the summary block only (tool tests print FAIL lines of their own). #>
    param([string[]]$Lines)
    $names = [System.Collections.Generic.List[string]]::new()
    $inSummary = $false
    foreach ($l in $Lines) {
        if ("$l" -match '^===== preland summary =====') { $inSummary = $true; continue }
        if ($inSummary -and "$l" -match '^\s+(FAIL|TIMEOUT|NOT RUN|KILLED)\s+(\S+)') { $names.Add($Matches[2] + @{ FAIL = ''; TIMEOUT = ' (timed out)'; 'NOT RUN' = ' (not run)'; KILLED = ' (killed)' }[$Matches[1]]) }
    }
    return @($names)
}

function ConvertTo-PrelandReportLine {
    <# .DESCRIPTION Pure: the line with the value of anything that looks like a secret masked. #>
    param([string]$Line)
    $l = "$Line" -replace '(?i)\b(gh[pousr]_[A-Za-z0-9_]{10,}|github_pat_[A-Za-z0-9_]{10,})', '***'
    $l = $l -replace '(?i)\b([A-Za-z0-9_]*(token|secret|password|passwd|apikey|api_key|authorization|bearer)[A-Za-z0-9_]*)(\s*[=:]\s*|\s+)\S+', '$1$3***'
    return $l
}

function Get-PrelandFinalLine {
    <# .DESCRIPTION Pure: the last line of the outer process: exit meaning, failed or timed-out checks, report path. #>
    param([int]$ExitCode, [string[]]$Lines, [string]$ReportPath)
    $checks = @(Get-PrelandFailedChecks -Lines $Lines)
    $what = if ($checks.Count -gt 0) { "; failed/timed out: $($checks -join ', ')" } elseif ($ExitCode -in 42, 43) { '; no check row found in the output' } else { '' }
    $reused = @($Lines | ForEach-Object { if ("$_" -match '^\s+PASS\s+(\S+)\s.*\sreused: passed (\S+) on this tree') { "$($Matches[1]) ($($Matches[2]))" } })
    if ($reused.Count -gt 0) { $what += "; reused from an earlier run on this tree: $($reused -join ', ')" }
    $where = if ($ReportPath) { "; full report: $ReportPath" } else { '; the report could not be saved' }
    return "[pg] preland exit ${ExitCode}: $(Get-PrelandExitMeaning -ExitCode $ExitCode)$what$where"
}

function Save-PrelandReport {
    <#
      .DESCRIPTION
      Writes the report and latest.log, prunes to the newest 20, and returns the report path, or $null when it could not be written.
    #>
    param([string[]]$Lines, [int]$ExitCode, [string]$Head = '', [string]$Dir = (Get-PrelandReportDir), [string]$Command = '')
    try {
        New-Item -ItemType Directory -Force -Path $Dir | Out-Null
        $now = [DateTime]::UtcNow
        $short = if ($Head.Length -ge 8) { $Head.Substring(0, 8) } else { 'nohead' }
        $path = Join-Path $Dir "preland-$short-$($now.ToString('yyyyMMddTHHmmssfff'))Z.log"
        $header = @(
            "preland report: $($now.ToString('yyyy-MM-ddTHH:mm:ssZ'))",
            "head: $(if ($Head) { $Head } else { 'unknown' })",
            $(if ($Command) { "command: $Command" }),
            "exit: $ExitCode ($(Get-PrelandExitMeaning -ExitCode $ExitCode))",
            '----'
        ) | Where-Object { $_ }
        $body = @($Lines | ForEach-Object { ConvertTo-PrelandReportLine -Line $_ })
        Set-Content -LiteralPath $path -Value @($header + $body) -Encoding utf8
        Copy-Item -LiteralPath $path -Destination (Join-Path $Dir 'latest.log') -Force
        $old = @(Get-ChildItem -LiteralPath $Dir -Filter 'preland-*.log' | Sort-Object LastWriteTime -Descending | Select-Object -Skip $script:PrelandReportKeep)
        $old | Remove-Item -Force -ErrorAction SilentlyContinue
        return $path
    } catch { return $null }
}
