<#
  .DESCRIPTION
  Verifies the permanent macOS CI cost guard (ci-macos-workflow-guard.py), its Python unit tests,
  that rust-gates.yml invokes it in lint, and that a synthetic macOS PR workflow violation fails.
#>
. "$PSScriptRoot\_test-harness.ps1"

function Get-GuardPython {
    $names = if ($IsWindows) { @('python', 'python3') } else { @('python3', 'python') }
    foreach ($name in $names) {
        $cmd = Get-Command $name -ErrorAction SilentlyContinue
        if ($cmd) { return $cmd.Source }
    }
    throw 'no working python on PATH'
}

$script:Python = Get-GuardPython
$script:GuardScript = Join-Path $PSScriptRoot '..\ci-macos-workflow-guard.py'
$script:GuardUnitTests = Join-Path $PSScriptRoot '..\test_ci_macos_workflow_guard.py'
$script:WorkflowsDir = Join-Path $PSScriptRoot '..\..\..\.github\workflows'
$script:RustGatesWorkflow = Join-Path $PSScriptRoot '..\..\..\.github\workflows\rust-gates.yml'
$script:MacosSmokeWorkflow = Join-Path $PSScriptRoot '..\..\..\.github\workflows\macos-smoke.yml'

Test-Case 'ci-macos-workflow-guard self-test and unittest suite pass' {
    $selfOut = & $script:Python -I $script:GuardScript --self-test 2>&1 | Out-String
    Assert-Equal 0 $LASTEXITCODE "self-test failed: $selfOut"

    $unitOut = & $script:Python -I $script:GuardUnitTests 2>&1 | Out-String
    Assert-Equal 0 $LASTEXITCODE "unit tests failed: $unitOut"
}

Test-Case 'the repository workflows pass the macOS workflow cost guard' {
    $out = & $script:Python -I $script:GuardScript --dir $script:WorkflowsDir 2>&1 | Out-String
    Assert-Equal 0 $LASTEXITCODE "workflow guard failed: $out"
}

Test-Case 'a synthetic macOS workflow with a pull_request trigger fails the guard' {
    $dir = New-TestTempDir -Prefix 'macos-guard'
    $bad = Join-Path $dir 'macos-pr.yml'
    Set-Content -LiteralPath $bad -Value @"
name: bad
on:
  pull_request:
    branches: [main]
jobs:
  smoke:
    runs-on: macos-15
"@
    $out = & $script:Python -I $script:GuardScript --dir $dir 2>&1 | Out-String
    Assert-True ($LASTEXITCODE -ne 0) 'guard must fail when a macOS workflow triggers on pull_request'
    Assert-True ($out -match 'macos-pr\.yml') "error output must name the offending file: $out"
}

Test-Case 'macos-smoke.yml has only nightly schedule and workflow_dispatch with defense-in-depth' {
    $text = Get-Content -Raw -LiteralPath $script:MacosSmokeWorkflow
    Assert-False ($text -match '(?m)^\s*pull_request\s*:') 'macos-smoke.yml must never have a pull_request trigger'
    Assert-False ($text -match '(?m)^\s*merge_group\s*:') 'macos-smoke.yml must never have a merge_group trigger'
    Assert-False ($text -match '(?m)^\s*push\s*:') 'macos-smoke.yml must never have a push trigger'
    Assert-True ($text -match "github\.event_name == 'schedule' \|\| github\.event_name == 'workflow_dispatch'") 'changed job must restrict event_name'
}

Test-Case 'rust-gates.yml lint-run enforces ci-macos-workflow-guard.py' {
    $gates = Get-Content -Raw -LiteralPath $script:RustGatesWorkflow
    Assert-True ($gates.Contains('rust/tools/ci-macos-workflow-guard.py')) 'rust-gates.yml must invoke ci-macos-workflow-guard.py'
    Assert-True ($gates.Contains('rust/tools/test_ci_macos_workflow_guard.py')) 'rust-gates.yml must run test_ci_macos_workflow_guard.py'
}

Write-TestSummary
