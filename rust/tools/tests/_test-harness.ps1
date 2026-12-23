<#
  .DESCRIPTION
  Minimal test harness for rust/tools/tests/*.tests.ps1 -- plain PowerShell asserting with `throw`
  on failure, deliberately NOT Pester: the build-hardening design rules out taking a Pester
  dependency, so these tests must run with nothing installed beyond PowerShell itself.

  Dot-source this from a *.tests.ps1 file, then:
    Test-Case "description" { <body that throws on failure, e.g. via Assert-*> }
    ...
    Write-TestSummary   # prints a pass/fail summary and calls `exit` with a non-zero code on any failure

  Every *.tests.ps1 file is runnable standalone: `pwsh -NoProfile -File <file>.tests.ps1`.
#>
$ErrorActionPreference = 'Stop'
# A copied pg.ps1 that a test starts must not log its stub run among this machine's real ones.
$env:PANGLOSS_TIMINGS_LOG = 'off'

$script:TestResults = @()
# The script that dot-sourced this file; Write-TestSummary counts its top-level Test-Case lines to catch a case that never ran.
$script:TestScriptPath = $MyInvocation.PSCommandPath

function Test-Case {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)][scriptblock]$Body,
        # Why the case only means something on Windows; elsewhere it is reported as skipped, never passed.
        [string]$WindowsOnly = '',
        # Why the case needs Linux (bwrap, /bin/sh, procfs); elsewhere it is reported as skipped, never passed.
        [string]$LinuxOnly = '',
        # Why this host cannot show what the case is about, when that depends on more than the OS; reported as skipped.
        [string]$Skip = ''
    )
    if ($Skip) {
        $script:TestResults += [PSCustomObject]@{ Name = $Name; Pass = $true; Skipped = $true; Error = $Skip }
        Write-Host "  SKIP  $Name ($Skip)" -ForegroundColor Yellow
        return
    }
    if ($LinuxOnly -and -not $IsLinux) {
        $script:TestResults += [PSCustomObject]@{ Name = $Name; Pass = $true; Skipped = $true; Error = $LinuxOnly }
        Write-Host "  SKIP  $Name (Linux-only: $LinuxOnly)" -ForegroundColor Yellow
        return
    }
    if ($WindowsOnly -and -not $IsWindows) {
        $script:TestResults += [PSCustomObject]@{ Name = $Name; Pass = $true; Skipped = $true; Error = $WindowsOnly }
        Write-Host "  SKIP  $Name (Windows-only: $WindowsOnly)" -ForegroundColor Yellow
        return
    }
    try {
        & $Body
        $script:TestResults += [PSCustomObject]@{ Name = $Name; Pass = $true; Skipped = $false; Error = $null }
        Write-Host "  PASS  $Name" -ForegroundColor Green
    } catch {
        $script:TestResults += [PSCustomObject]@{ Name = $Name; Pass = $false; Skipped = $false; Error = $_.Exception.Message }
        Write-Host "  FAIL  $Name" -ForegroundColor Red
        Write-Host "        $($_.Exception.Message)" -ForegroundColor Red
    }
}

function Assert-True {
    param($Condition, [string]$Message = 'expected a true condition')
    if (-not $Condition) { throw $Message }
}

function Assert-False {
    param($Condition, [string]$Message = 'expected a false condition')
    if ($Condition) { throw $Message }
}

function Assert-Equal {
    param($Expected, $Actual, [string]$Message = '')
    if ($Expected -ne $Actual) {
        throw "$Message (expected [$Expected], got [$Actual])".Trim()
    }
}

function Assert-Contains {
    param([Parameter(Mandatory)][array]$Haystack, $Needle, [string]$Message = '')
    if ($Haystack -notcontains $Needle) {
        throw "$Message (expected collection to contain [$Needle]; got: $($Haystack -join ', '))".Trim()
    }
}

$script:TestTempRoot = $null

function New-TestTempDir {
    # Isolated fixture under one short per-run parent (Windows MAX_PATH budget) that Write-TestSummary or process exit removes.
    param([string]$Prefix = 'pg-tools-test')
    if (-not $script:TestTempRoot) {
        $script:TestTempRoot = Join-Path ([System.IO.Path]::GetTempPath()) "pgt-$([guid]::NewGuid().ToString('N').Substring(0, 8))"
        New-Item -ItemType Directory -Force -Path $script:TestTempRoot | Out-Null
        # A script that throws before Write-TestSummary still cleans up when the host exits.
        Register-EngineEvent -SourceIdentifier PowerShell.Exiting -Action { Remove-TestTempRoot } | Out-Null
    }
    $dir = Join-Path $script:TestTempRoot "$Prefix-$([guid]::NewGuid().ToString('N').Substring(0, 12))"
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    return $dir
}

function Remove-TestTempRoot {
    # PG_KEEP_TEST_TEMP=1 keeps the directory for debugging and prints where it is.
    if (-not $script:TestTempRoot) { return }
    $root = $script:TestTempRoot
    $script:TestTempRoot = $null
    if (-not (Test-Path -LiteralPath $root)) { return }
    if ($env:PG_KEEP_TEST_TEMP -eq '1') {
        Write-Host "PG_KEEP_TEST_TEMP=1: keeping test temp directory $root"
        return
    }
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}

function Write-TestSummary {
    # -DeclaredCases: a platform-gated file that stops after this many top-level cases on this platform declares that count instead of counting every Test-Case line.
    param([int]$DeclaredCases = -1)
    Remove-TestTempRoot
    $failed = @($script:TestResults | Where-Object { -not $_.Pass })
    $skipped = @($script:TestResults | Where-Object { $_.Skipped })
    Write-Host ''
    $color = if ($failed.Count -eq 0) { 'Green' } else { 'Red' }
    Write-Host "$($script:TestResults.Count) test(s), $($failed.Count) failed, $($skipped.Count) skipped" -ForegroundColor $color
    $declared = if ($script:TestScriptPath -and (Test-Path -LiteralPath $script:TestScriptPath)) { @(Select-String -LiteralPath $script:TestScriptPath -Pattern '^Test-Case\b').Count } else { 0 }
    if ($DeclaredCases -ge 0) { $declared = $DeclaredCases }
    if ($script:TestResults.Count -lt $declared) {
        Write-Host "Only $($script:TestResults.Count) of $declared declared case(s) ran: something stopped the script early." -ForegroundColor Red
        exit 1
    }
    if ($failed.Count -gt 0) {
        Write-Host 'Failed:' -ForegroundColor Red
        foreach ($f in $failed) { Write-Host "  - $($f.Name): $($f.Error)" -ForegroundColor Red }
        exit 1
    }
    exit 0
}
