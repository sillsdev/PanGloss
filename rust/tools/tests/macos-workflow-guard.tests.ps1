<#
  .DESCRIPTION
  Protects the macOS runner bill: only macos-smoke.yml (nightly or by hand) and release.yml (v* tags or by hand) may name a macOS runner.
  Misses a label assembled at run time (`macos-${{ matrix.v }}`, `vars.X`) and a bare `macOS` self-hosted label on its own list line.
#>
. "$PSScriptRoot\_test-harness.ps1"

# Every violation in a workflow folder. A workflow it cannot read, or whose `on:` it cannot parse, throws or counts.
function Get-MacosViolation([string]$Dir) {
    $files = @(Get-ChildItem -LiteralPath $Dir -ErrorAction Stop | Where-Object Name -match '\.ya?ml$')
    if (-not $files) { "no workflow found in $Dir" }
    foreach ($file in $files) {
        $lines = @(Get-Content -LiteralPath $file.FullName -ErrorAction Stop) -replace '(^|\s)#.*$'
        if (-not ($lines -match '\bmacos-(\d|latest)|runs-on:.*\bmacos\b')) { continue }
        $allowed = @{ 'macos-smoke.yml' = 'schedule', 'workflow_dispatch'; 'release.yml' = 'push', 'workflow_dispatch' }[$file.Name]
        if (-not $allowed) { "$($file.Name): names a macOS runner"; continue }
        $text = $lines -join "`n"
        $on = [regex]::Match($text, '(?m)^on:[ \t]*\n((?:(?:[ \t].*)?\n)+)').Groups[1].Value
        $indent = [regex]::Match($on, '(?m)^([ \t]+)\S').Groups[1].Value
        $triggers = @([regex]::Matches($on, "(?m)^$indent([^ \t\n][^:\n]*):") | ForEach-Object { $_.Groups[1].Value })
        if (-not $triggers) { "$($file.Name): cannot read its `on:` block" }
        $triggers | Where-Object { $_ -notin $allowed } | ForEach-Object { "$($file.Name): trigger $_" }
        if ($file.Name -eq 'release.yml' -and 'push' -in $triggers) {
            $push = [regex]::Match($on, "(?m)^${indent}push:[ \t]*\n((?:$indent[ \t]+.*\n?)+)").Groups[1].Value
            if ($push -notmatch '\btags:\s*(-\s*|\[\s*)?[''"]?v' -or $push -match '\b(branches|paths)(-ignore)?:') { 'release.yml: push must be by v* tag only' }
        }
        $crons = @([regex]::Matches($text, '(?m)\bcron:\s*(.+?)[\s}\]]*$') | ForEach-Object { $_.Groups[1].Value.Trim('''"') })
        if ($crons.Count -gt 1 -or ($crons -and $crons[0] -notmatch '^\d+ \d+ \S+ \S+ \S+$')) { "$($file.Name): schedule must fire at most once a day" }
    }
}

function Get-PlantedViolation([string]$Name, [string]$Body) {
    $dir = New-TestTempDir -Prefix 'macos-guard'
    Set-Content -LiteralPath (Join-Path $dir $Name) -Value $Body
    Get-MacosViolation $dir
    Remove-Item -Recurse -Force $dir
}

Test-Case 'the repository workflows keep macOS runners to the nightly smoke and the release' {
    Assert-Equal '' (@(Get-MacosViolation (Join-Path $PSScriptRoot '..\..\..\.github\workflows')) -join '; ')
}

Test-Case 'a macOS job is caught in the forms the workflows use' {
    foreach ($job in "runs-on: macos-15", "runs-on: `${{ matrix.runner }}`n    strategy:`n      matrix:`n        include:`n          - runner: macos-15-intel", "runs-on: [self-hosted, macOS]") {
        Assert-True (@(Get-PlantedViolation 'ci.yml' "on:`n  pull_request:`njobs:`n  a:`n    $job").Count -eq 1) "not caught: $job"
    }
}

Test-Case 'the two allowed workflows are refused a wider trigger' {
    $job = "jobs:`n  a:`n    runs-on: macos-15"
    foreach ($on in "  pull_request:", "  schedule:`n    - cron: '0 * * * *'", "  schedule:`n    - {cron: '*/5 * * * *'}", "  schedule:`n    - cron: '1 2 * * *'`n    - cron: '1 3 * * *'") {
        Assert-True (@(Get-PlantedViolation 'macos-smoke.yml' "on:`n$on`n$job").Count -gt 0) "accepted: $on"
    }
    Assert-True (@(Get-PlantedViolation 'release.yml' "on:`n  push:`n    branches: [main]`n$job").Count -gt 0) 'release.yml accepted a branch push'
    Assert-True (@(Get-PlantedViolation 'release.yml' "on:`n  push:`n    tags: ['*']`n$job").Count -gt 0) 'release.yml accepted every tag'
    Assert-True (@(Get-PlantedViolation 'macos-smoke.yml' "on: [pull_request]`n$job").Count -gt 0) 'an unparsed on: must count'
}

Test-Case 'a workflow that cannot be read fails the check' {
    $dir = New-TestTempDir -Prefix 'macos-guard'
    New-Item -ItemType Directory -Path (Join-Path $dir 'unreadable.yml') | Out-Null
    $threw = $false
    try { Get-MacosViolation $dir } catch { $threw = $true }
    Assert-True $threw 'an unreadable workflow passed'
    Remove-Item -Recurse -Force $dir
}

Write-TestSummary
