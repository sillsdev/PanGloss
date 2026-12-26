<#
  .DESCRIPTION
  Runs rust/tools/tests/run-conformance.tests.sh on Linux so CI's Linux script tests cover
  known-divergence mismatch count checking in rust/tools/run-conformance.sh.
#>
. "$PSScriptRoot\_test-harness.ps1"

$script = Join-Path $PSScriptRoot 'run-conformance.tests.sh'

Test-Case 'run-conformance.sh checks per-fixture and per-variant mismatch counts' -LinuxOnly 'run-conformance.sh is a bash script' {
    $out = & bash $script 2>&1
    Assert-Equal 0 $LASTEXITCODE ($out -join "`n")
}

Write-TestSummary
