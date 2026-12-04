<#
  .DESCRIPTION
  New-TestTempDir puts every fixture under one per-run parent that Write-TestSummary removes, so a
  finished run (passing or failing) leaves nothing in the temp root; PG_KEEP_TEST_TEMP=1 keeps it.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$script:Harness = Join-Path $PSScriptRoot '_test-harness.ps1'

function Get-TempRootLeftovers {
    param([string]$Root)
    @(Get-ChildItem -LiteralPath $Root -Force | ForEach-Object Name)
}

function Invoke-TinyRun {
    # A child run with its own TMPDIR so the assertion sees only what that run leaves behind.
    param([string]$Temp, [bool]$Failing, [string]$Keep = '')
    $body = if ($Failing) { "throw 'boom'" } else { '$null = 1' }
    $script = ". '$($script:Harness)'; `$null = New-TestTempDir -Prefix 'pg-tiny'; `$null = New-TestTempDir; Test-Case 'tiny' { $body }; Write-TestSummary"
    $old = @{ TMPDIR = $env:TMPDIR; TEMP = $env:TEMP; TMP = $env:TMP; Keep = $env:PG_KEEP_TEST_TEMP }
    try {
        $env:TMPDIR = $Temp; $env:TEMP = $Temp; $env:TMP = $Temp; $env:PG_KEEP_TEST_TEMP = $Keep
        $output = & pwsh -NoProfile -Command $script 2>&1 | Out-String
        return [PSCustomObject]@{ Exit = $LASTEXITCODE; Output = $output }
    } finally {
        $env:TMPDIR = $old.TMPDIR; $env:TEMP = $old.TEMP; $env:TMP = $old.TMP; $env:PG_KEEP_TEST_TEMP = $old.Keep
    }
}

Test-Case 'a passing run leaves nothing in the temp root' {
    $temp = New-TestTempDir -Prefix 'pg-cleanup-host'
    $r = Invoke-TinyRun -Temp $temp -Failing $false
    Assert-Equal 0 $r.Exit $r.Output
    Assert-Equal 0 (Get-TempRootLeftovers $temp).Count 'a finished run must remove its per-run temp parent'
}

Test-Case 'a failing run still leaves nothing in the temp root' {
    $temp = New-TestTempDir -Prefix 'pg-cleanup-host'
    $r = Invoke-TinyRun -Temp $temp -Failing $true
    Assert-Equal 1 $r.Exit $r.Output
    Assert-Equal 0 (Get-TempRootLeftovers $temp).Count 'a failing run must still clean up'
}

Test-Case 'PG_KEEP_TEST_TEMP=1 keeps the directory and prints its path' {
    $temp = New-TestTempDir -Prefix 'pg-cleanup-host'
    $r = Invoke-TinyRun -Temp $temp -Failing $false -Keep '1'
    $left = Get-TempRootLeftovers $temp
    Assert-Equal 1 $left.Count 'the run parent must be kept'
    if ($r.Output -notlike "*$($left[0])*") { throw "the kept path was not printed: $($r.Output)" }
}

if ($IsLinux) {
    Test-Case 'a pg run temp root takes TMPDIR for the run and removes itself with the scratch dirs inside' {
        $parent = New-TestTempDir -Prefix 'run-parent'
        $old = $env:TMPDIR
        try {
            $env:TMPDIR = $parent
            $dead = Join-Path $parent 'pg-run-999999999-deadbeef'
            New-Item -ItemType Directory -Force -Path $dead | Out-Null
            $root = New-PgRunTempRoot
            Assert-True ($root -and (Test-Path -LiteralPath $root)) 'a root must be created'
            Assert-Equal $root $env:TMPDIR 'TMPDIR must point at the run root'
            Assert-False (Test-Path -LiteralPath $dead) 'a root whose pid is gone is swept'
            New-Item -ItemType Directory -Force -Path (Join-Path $root 'pangloss-cli-test-x-1-0') | Out-Null
            Remove-PgRunTempRoot -Root $root -PreviousTmpDir $parent
            Assert-False (Test-Path -LiteralPath $root) 'the root and its scratch dirs are removed'
            Assert-Equal $parent $env:TMPDIR 'TMPDIR is restored'
        } finally { $env:TMPDIR = $old }
    }

    Test-Case 'a pg run temp root whose pid is alive is not swept' {
        $parent = New-TestTempDir -Prefix 'run-live'
        $live = Join-Path $parent "pg-run-$PID-cafef00d"
        New-Item -ItemType Directory -Force -Path $live | Out-Null
        Remove-StalePgRunTempRoots -Parent $parent
        Assert-True (Test-Path -LiteralPath $live) 'a live run root must survive'
    }
}

Write-TestSummary
