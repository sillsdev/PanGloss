<#
  .DESCRIPTION
  Covers: rust/tools/_late-seed.ps1. pg.ps1 restores a vanished rust/target from the build seed before cargo runs. The restore is
  stubbed here, so no test deletes or builds a real target: a missing or empty target restores, a populated one never does,
  PANGLOSS_BUILD_SEED=0 and a custom target skip it, a failed restore reports and continues, and pg.ps1 and the receipt are wired.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_late-seed.ps1"
. "$PSScriptRoot\..\_timings.ps1"

$tmp = Join-Path ([IO.Path]::GetTempPath()) "pg-late-seed-test-$PID"
function New-Root { $r = Join-Path $tmp ([Guid]::NewGuid().ToString('N').Substring(0, 6)); New-Item -ItemType Directory -Force -Path (Join-Path $r 'rust') | Out-Null; & git -C $r init -q 2>&1 | Out-Null; $r }
$script:calls = 0
$hit = { param($Root) $script:calls++; 'build seed: hit exact 0123456789ab in 1.0 s (stamped 3 files, 0 changed since the seed)' }
$env:PANGLOSS_BUILD_SEED = $null

Test-Case 'a missing target is restored and the receipt says so' -LinuxOnly 'seeds are Linux-only' {
    $script:calls = 0
    $msg = Invoke-LateSeedRestore -RepoRoot (New-Root) -Restorer $hit
    Assert-Equal 1 $script:calls
    Assert-True ($msg -match 'restored it') 'one line'
    Assert-Equal 'restored-missing-target' $script:PgLateSeedReceipt
    $r = New-PgTimingRecord -Mode check -RepoRoot $tmp -ExitCode 0 -AdmitSeconds 0 -SlotSeconds 0 -BuildSeconds 1 -TestSeconds 0 -TotalSeconds 2 -SeedOverride $script:PgLateSeedReceipt
    Assert-Equal 'restored-missing-target' $r.seed
}

Test-Case 'an empty target directory is cleared and restored' -LinuxOnly 'seeds are Linux-only' {
    $script:calls = 0
    $root = New-Root
    New-Item -ItemType Directory -Path (Join-Path $root 'rust/target') | Out-Null
    $null = Invoke-LateSeedRestore -RepoRoot $root -Restorer $hit
    Assert-Equal 1 $script:calls
    Assert-False (Test-Path (Join-Path $root 'rust/target')) 'the empty dir was removed so the restore can copy'
}

Test-Case 'a populated or partial target is never restored over' -LinuxOnly 'seeds are Linux-only' {
    $script:calls = 0
    $root = New-Root
    New-Item -ItemType Directory -Force -Path (Join-Path $root 'rust/target/debug') | Out-Null
    Assert-True ($null -eq (Invoke-LateSeedRestore -RepoRoot $root -Restorer $hit)) 'quiet'
    Assert-Equal 0 $script:calls
    Assert-True (Test-Path (Join-Path $root 'rust/target/debug')) 'target untouched'
    Assert-True ($null -eq $script:PgLateSeedReceipt) 'no receipt note'
}

Test-Case 'PANGLOSS_BUILD_SEED=0 and a custom target skip the restore' -LinuxOnly 'seeds are Linux-only' {
    $script:calls = 0
    $env:PANGLOSS_BUILD_SEED = '0'
    try { $null = Invoke-LateSeedRestore -RepoRoot (New-Root) -Restorer $hit } finally { $env:PANGLOSS_BUILD_SEED = $null }
    $null = Invoke-LateSeedRestore -RepoRoot (New-Root) -CustomTarget -Restorer $hit
    Assert-Equal 0 $script:calls
}

Test-Case 'a miss or a failing restore says so in one line and never throws' -LinuxOnly 'seeds are Linux-only' {
    $miss = Invoke-LateSeedRestore -RepoRoot (New-Root) -Restorer { param($Root) 'build seed: miss (no seeds saved yet)' }
    Assert-True ($miss -match 'building cold' -and $miss -notmatch "`n") 'miss line'
    Assert-Equal 'restore-missing-target-failed' $script:PgLateSeedReceipt
    $bad = Invoke-LateSeedRestore -RepoRoot (New-Root) -Restorer { param($Root) throw 'build seed: restore FAILED (boom)' }
    Assert-True ($bad -match 'restore failed.*boom.*building cold') 'failure line'
}

Test-Case 'a run that finds the target populated after taking the lock does not restore' -LinuxOnly 'seeds are Linux-only' {
    $script:calls = 0
    $root = New-Root
    # Another run restored (or cargo started) between the first check and the lock: the Restorer is never reached.
    $null = Invoke-LateSeedRestore -RepoRoot $root -Restorer { param($Root) $script:calls++ ; 'x' } -LockTimeoutSeconds 5
    Assert-Equal 1 $script:calls
    $script:calls = 0
    $held = Open-LateSeedLock -RepoRoot $root -TimeoutSeconds 5
    $target = Join-Path $root 'rust/target/debug'
    $gate = Start-ThreadJob { Start-Sleep -Milliseconds 800; New-Item -ItemType Directory -Force -Path $using:target | Out-Null; $h = $using:held; $h.Dispose() }
    $msg = Invoke-LateSeedRestore -RepoRoot $root -Restorer $hit -LockTimeoutSeconds 20
    $null = Receive-Job $gate -Wait -AutoRemoveJob
    Assert-Equal 0 $script:calls
    Assert-True ($null -eq $msg) 'quiet'
}

Test-Case 'a lock that stays held past the timeout skips quietly' -LinuxOnly 'seeds are Linux-only' {
    $script:calls = 0
    $root = New-Root
    $held = Open-LateSeedLock -RepoRoot $root -TimeoutSeconds 5
    try { $msg = Invoke-LateSeedRestore -RepoRoot $root -Restorer $hit -LockTimeoutSeconds 1 } finally { $held.Dispose() }
    Assert-Equal 0 $script:calls
    Assert-True ($null -eq $msg) 'quiet'
}

Test-Case 'pg.ps1 calls the late restore before cargo work, in compile modes only' {
    $pg = Get-Content -Raw "$PSScriptRoot\..\pg.ps1"
    Assert-True ($pg -match '(?s)Resolve-TargetDir -RustRoot \$rustRoot.*Invoke-LateSeedRestore -RepoRoot \$repoRoot -CustomTarget:\(\[bool\]\$targetDir\)') 'call after target resolution'
    Assert-True ($pg -match "(?s)Mode -in @\('check', 'quick', 'build', 'test', 'corpus-test', 'conformance-test', 'release'\)\) \{\s*\`$lateSeedLine") 'mode guard'
    Assert-True ($pg -match '-SeedOverride \$script:PgLateSeedReceipt') 'receipt wired'
}

Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
Write-TestSummary
