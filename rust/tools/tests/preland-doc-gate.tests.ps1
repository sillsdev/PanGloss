<#
  .DESCRIPTION
  The doc gate runs in the local test profile through sccache under preland, and exactly as written when CI runs it.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\preland.ps1"

$scratch = Join-Path ([IO.Path]::GetTempPath()) "pg-doc-gate-$([guid]::NewGuid().ToString('N'))"
$null = New-Item -ItemType Directory -Path $scratch

# A cargo that logs its arguments and stops the gate at `doc`, so nothing is compiled.
function Invoke-GateWithFakeCargo {
    param([string]$Profile)
    $log = Join-Path $scratch "cargo-$([guid]::NewGuid().ToString('N')).log"
    Set-Content -LiteralPath (Join-Path $scratch 'cargo') -Value "#!/bin/sh`necho `"`$*`" >> '$log'`ncase `"`$1`" in doc) exit 7 ;; esac`n"
    & chmod +x (Join-Path $scratch 'cargo')
    $savedPath = $env:PATH
    $savedProfile = $env:PANGLOSS_DOC_GATE_PROFILE
    try {
        $env:PATH = "$scratch$([IO.Path]::PathSeparator)$savedPath"
        $env:PANGLOSS_DOC_GATE_PROFILE = $Profile
        & bash (Join-Path $PSScriptRoot '..\ci-doc-gate.sh') | Out-Null
        Assert-Equal 7 $LASTEXITCODE 'the gate must stop on a failing cargo doc'
    } finally {
        $env:PATH = $savedPath
        $env:PANGLOSS_DOC_GATE_PROFILE = $savedProfile
    }
    @(Get-Content -LiteralPath $log)
}

Test-Case 'with no profile knob the gate runs CI''s two cargo commands unchanged' -LinuxOnly 'runs the gate under bash with a fake cargo' {
    $calls = Invoke-GateWithFakeCargo ''
    Assert-Equal 'run --locked -p pg-comment-hygiene -- --repo-root .. --list' $calls[0]
    Assert-Equal 'doc --no-deps --locked' $calls[1]
}

Test-Case 'the profile knob adds only --profile to both cargo commands' -LinuxOnly 'runs the gate under bash with a fake cargo' {
    $calls = Invoke-GateWithFakeCargo 'pg-test-local'
    Assert-Equal 'run --locked --profile pg-test-local -p pg-comment-hygiene -- --repo-root .. --list' $calls[0]
    Assert-Equal 'doc --no-deps --locked --profile pg-test-local' $calls[1]
}

Test-Case 'preland gives the doc gate the test profile and sccache, then restores the environment' -LinuxOnly 'the local test profile and the stub are Linux' {
    $stub = Join-Path $scratch 'gate.sh'
    Set-Content -LiteralPath $stub -Value "echo profile=`$PANGLOSS_DOC_GATE_PROFILE wrapper=`$RUSTC_WRAPPER client=`$SCCACHE_CLIENT_SIDE; exit 3`n"
    $before = "$env:PANGLOSS_DOC_GATE_PROFILE|$env:RUSTC_WRAPPER|$env:SCCACHE_CLIENT_SIDE"
    $savedCi = $env:GITHUB_ACTIONS
    $savedOverride = $env:PANGLOSS_TEST_PROFILE
    $savedOff = $env:PANGLOSS_SCCACHE
    try {
        $env:GITHUB_ACTIONS = $env:PANGLOSS_TEST_PROFILE = $env:PANGLOSS_SCCACHE = $null
        $run = Invoke-PrelandDocGate -GateScript $stub
    } finally {
        $env:GITHUB_ACTIONS = $savedCi
        $env:PANGLOSS_TEST_PROFILE = $savedOverride
        $env:PANGLOSS_SCCACHE = $savedOff
    }
    Assert-Equal 3 $run.ExitCode
    Assert-True ($run.Lines[0] -match '^profile=pg-test-local wrapper=.*sccache client=1$') $run.Lines[0]
    Assert-Equal $before "$env:PANGLOSS_DOC_GATE_PROFILE|$env:RUSTC_WRAPPER|$env:SCCACHE_CLIENT_SIDE"
}

Remove-Item -LiteralPath $scratch -Recurse -Force
Write-TestSummary
