<#
  .DESCRIPTION
  Median and p90 of pg.ps1 run times, and median units, programs and new_mb (MB written in the build folder, not
  SSD writes), by mode and package selection, from the per-machine receipt log (see _timings.ps1).
  Usage: pwsh -NoProfile -File rust/tools/pg-timings.ps1 [-Mode test] [-IncludeFailed] [-Log <path>]
  Without pwsh: jq -s 'group_by(.mode)[] | {mode: .[0].mode, n: length, p50: (map(.total_s)|sort|.[(length*0.5|ceil)-1]), p90: (map(.total_s)|sort|.[(length*0.9|ceil)-1])}' ~/.cache/pangloss/timings/pg-runs.jsonl
#>
[CmdletBinding()]
param([string]$Mode = '', [switch]$IncludeFailed, [string]$Log = '')
. "$PSScriptRoot\_timings.ps1"
$path = if ($Log) { $Log } else { Get-PgTimingsLogPath }
$s = @(Get-PgTimingSummary -LogPath $path -IncludeFailed:$IncludeFailed -Mode $Mode)
if ($s.Count -eq 0) { Write-Host "[pg-timings] no rows in $path"; exit 0 }
$s | Format-Table -AutoSize | Out-String -Width 200 | Write-Host
