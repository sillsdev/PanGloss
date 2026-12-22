<#
  .DESCRIPTION
  Guards against a shared sccache server inheriting a pg.ps1 per-run TMPDIR (`pg-run-<pid>-<hex>`)
  that is deleted when the run ends, and verifies the preflight probe forces a server-side cache
  miss so a server whose temp folder is gone fails loudly with a fix hint (#1390).
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$rustRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$pgPath = Join-Path $PSScriptRoot '..\pg.ps1'
$commonPath = Join-Path $PSScriptRoot '..\_common.ps1'

function Get-FreeLoopbackPort {
    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $listener.Start()
    try { return $listener.LocalEndpoint.Port } finally { $listener.Stop() }
}

# These cases need a folder that is in no pg.ps1 run root, and short enough for sccache's socket path; preland runs the
# tool tests inside such a root, so there they use their own folder in RAM, and are skipped on a host with none.
$script:OutsideRunRoot = [Collections.Generic.List[string]]::new()
. "$PSScriptRoot/../_common.ps1"
$script:InRunRoot = $IsLinux -and [IO.Path]::GetTempPath() -match 'pg-run-\d+-'
$script:NoFolder = if ($script:InRunRoot -and -not (Get-PgTmpfsDir)) { 'the temp folder is a run root and there is no RAM folder outside it' }
function New-SccacheTestDir([string]$Prefix) {
    if (-not $script:InRunRoot) { return New-TestTempDir -Prefix $Prefix }
    $dir = "$(Get-PgTmpfsDir)/pg-scc-$PID-$([guid]::NewGuid().ToString('N').Substring(0, 8))"
    New-Item -ItemType Directory -Path $dir | Out-Null
    $script:OutsideRunRoot.Add($dir)
    return $dir
}

function Save-SccacheTestEnv {
    $names = @('TMPDIR', 'TEMP', 'TMP', 'SCCACHE_DIR', 'SCCACHE_SERVER_PORT', 'SCCACHE_IDLE_TIMEOUT', 'SCCACHE_CLIENT_SIDE', 'SCCACHE_RECACHE', 'RUSTC_WRAPPER', 'CARGO_INCREMENTAL', 'PANGLOSS_RUN_TMP', 'PG_KEEP_TEST_TEMP')
    $saved = [ordered]@{}
    foreach ($n in $names) { $saved[$n] = [Environment]::GetEnvironmentVariable($n) }
    return [PSCustomObject]@{ Env = $saved; Exe = $script:SccacheExe }
}

function Restore-SccacheTestEnv {
    param($Saved)
    foreach ($n in $Saved.Env.Keys) {
        if ($null -eq $Saved.Env[$n]) { Remove-Item -LiteralPath "Env:$n" -ErrorAction SilentlyContinue }
        else { [Environment]::SetEnvironmentVariable($n, $Saved.Env[$n]) }
    }
    $script:SccacheExe = $Saved.Exe
}

Test-Case 'Resolve-SccacheServerTempDir strips pg-run segments and preserves persistent paths on Linux and Windows' {
    Assert-Equal '/tmp' (Resolve-SccacheServerTempDir -Path '/tmp/pg-run-12345-deadbeef' -Fallback '/tmp') 'Linux run root strips to /tmp'
    Assert-Equal '/tmp' (Resolve-SccacheServerTempDir -Path '/tmp/pg-run-12345-deadbeef/' -Fallback '/tmp') 'trailing slash is handled'
    Assert-Equal '/tmp' (Resolve-SccacheServerTempDir -Path '/tmp/pg-run-12345-deadbeef/sub/dir' -Fallback '/tmp') 'nested subdir under run root strips to parent'
    Assert-Equal '/var/tmp' (Resolve-SccacheServerTempDir -Path '/var/tmp/pg-run-1-aaaa1111/pg-run-2-bbbb2222' -Fallback '/tmp') 'nested run roots strip from the outermost segment'
    Assert-Equal '/tmp' (Resolve-SccacheServerTempDir -Path '/pg-run-123-deadbeef' -Fallback '/tmp') 'root-level run root falls back'
    Assert-Equal '/tmp' (Resolve-SccacheServerTempDir -Path 'pg-run-123-deadbeef' -Fallback '/tmp') 'relative run root falls back'
    Assert-Equal '/var/tmp/persistent' (Resolve-SccacheServerTempDir -Path '/var/tmp/persistent' -Fallback '/tmp') 'persistent Linux path stays intact'
    Assert-Equal '/tmp/my-pg-run-123-deadbeef' (Resolve-SccacheServerTempDir -Path '/tmp/my-pg-run-123-deadbeef' -Fallback '/tmp') 'non-segment prefix stays intact'
    Assert-Equal 'C:\Users\u\AppData\Local\Temp' (Resolve-SccacheServerTempDir -Path 'C:\Users\u\AppData\Local\Temp\pg-run-42-0123abcd' -Fallback 'C:\Temp') 'Windows run root strips to parent'
    Assert-Equal 'C:\Temp' (Resolve-SccacheServerTempDir -Path 'C:\pg-run-42-0123abcd' -Fallback 'C:\Temp') 'Windows drive-root run root falls back'
    Assert-Equal 'C:\Users\u\Temp' (Resolve-SccacheServerTempDir -Path 'C:\Users\u\Temp' -Fallback 'C:\Temp') 'persistent Windows path stays intact'
    Assert-Equal '' (Resolve-SccacheServerTempDir -Path '' -Fallback '/tmp') 'empty stays empty'
}

Test-Case 'Invoke-WithPersistentSccacheTemp clears pg-run from temp vars and restores exact state including unset and on throw' {
    $saved = Save-SccacheTestEnv
    try {
        [Environment]::SetEnvironmentVariable('TMPDIR', '/tmp/pg-run-999-cafebabe')
        Remove-Item -LiteralPath Env:TEMP -ErrorAction SilentlyContinue
        [Environment]::SetEnvironmentVariable('TMP', '/var/tmp/keep-me')
        Invoke-WithPersistentSccacheTemp {
            $script:seenInner = @{
                TMPDIR = [Environment]::GetEnvironmentVariable('TMPDIR')
                TEMP   = [Environment]::GetEnvironmentVariable('TEMP')
                TMP    = [Environment]::GetEnvironmentVariable('TMP')
            }
        }
        Assert-Equal '/tmp' $script:seenInner.TMPDIR 'TMPDIR inside action points outside pg-run'
        Assert-True ($null -eq $script:seenInner.TEMP) 'unset TEMP stays unset inside action'
        Assert-Equal '/var/tmp/keep-me' $script:seenInner.TMP 'persistent TMP stays intact inside action'
        Assert-Equal '/tmp/pg-run-999-cafebabe' ([Environment]::GetEnvironmentVariable('TMPDIR')) 'TMPDIR is restored after action'
        Assert-True ($null -eq [Environment]::GetEnvironmentVariable('TEMP')) 'unset TEMP stays unset after action'
        Assert-Equal '/var/tmp/keep-me' ([Environment]::GetEnvironmentVariable('TMP')) 'TMP is restored after action'

        $threw = $false
        try { Invoke-WithPersistentSccacheTemp { throw 'boom' } } catch { $threw = $true }
        Assert-True $threw 'action exception propagates'
        Assert-Equal '/tmp/pg-run-999-cafebabe' ([Environment]::GetEnvironmentVariable('TMPDIR')) 'TMPDIR is restored after throw'
        Assert-True ($null -eq [Environment]::GetEnvironmentVariable('TEMP')) 'unset TEMP stays unset after throw'
    } finally {
        Restore-SccacheTestEnv $saved
    }
}

Test-Case 'Start-SccacheServer invokes its starter with a persistent temp dir' {
    $saved = Save-SccacheTestEnv
    try {
        [Environment]::SetEnvironmentVariable('TMPDIR', '/tmp/pg-run-77-12345678')
        $script:starterTmp = $null
        $res = Start-SccacheServer -Starter {
            $script:starterTmp = [Environment]::GetEnvironmentVariable('TMPDIR')
            [PSCustomObject]@{ Exit = 0; Text = 'ok' }
        }
        Assert-Equal 0 $res.Exit 'starter exit code is returned'
        Assert-Equal '/tmp' $script:starterTmp 'starter sees persistent TMPDIR'
        Assert-Equal '/tmp/pg-run-77-12345678' ([Environment]::GetEnvironmentVariable('TMPDIR')) 'caller TMPDIR is restored'
    } finally {
        Restore-SccacheTestEnv $saved
    }
}

Test-Case 'Test-SccacheCompileRoundTrip failure message names sccache --stop-server fix hint' {
    $saved = Save-SccacheTestEnv
    try {
        [Environment]::SetEnvironmentVariable('SCCACHE_SERVER_PORT', '4326')
        $static = { [PSCustomObject]@{ Exit = 0; Text = "Compile requests 4`n" } }
        $failing = { [PSCustomObject]@{ Exit = 101; Text = 'cargo check (its stderr is above) exited 101' } }
        $res = Test-SccacheCompileRoundTrip -Stats $static -Probe $failing
        Assert-False $res.Ok 'failed probe returns Ok=$false'
        Assert-True ($res.Detail -match 'Fix:') 'detail contains Fix:'
        Assert-True ($res.Detail -match 'sccache --stop-server') 'detail tells caller to restart via sccache --stop-server'
        Assert-True ($res.Detail -match 'SCCACHE_SERVER_PORT=4326 sccache --stop-server') 'detail names port on sccache --stop-server for named ports'
        Assert-False ($res.Detail -match 'sccache --start-server'' or rerun') 'named-port hint does not suggest rerun alone starts the server'
        Assert-True ($res.Detail -match '4326') 'detail names the port'
        Assert-True ($res.Detail -match 'PANGLOSS_SCCACHE=off') 'detail names the opt-out'
    } finally {
        Restore-SccacheTestEnv $saved
    }
}

Test-Case 'Enter-PgRunTempRoot guards sccache before switching TMPDIR to pg-run' -LinuxOnly 'New-PgRunTempRoot is Linux-only' -Skip $script:NoFolder {
    $saved = Save-SccacheTestEnv
    $parentTmp = New-SccacheTestDir 'pg-enter-parent'
    $entered = $null
    try {
        Remove-Item -LiteralPath Env:PANGLOSS_RUN_TMP -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath Env:PG_KEEP_TEST_TEMP -ErrorAction SilentlyContinue
        [Environment]::SetEnvironmentVariable('TMPDIR', $parentTmp)

        # Named port with no listener -> blocker, TMPDIR untouched, probe called once.
        [Environment]::SetEnvironmentVariable('SCCACHE_SERVER_PORT', '4399')
        $listenCalls = [ref]0
        $blocked = Enter-PgRunTempRoot -UseSccache -Listening { param($p) $listenCalls.Value++; $false }.GetNewClosure()
        Assert-Equal 1 $listenCalls.Value 'Listening probe is called once when blocked'
        Assert-True ($null -ne $blocked.Blocker) 'named unserved port returns a blocker'
        Assert-Equal 13 $blocked.Blocker.Code 'blocker exits 13'
        Assert-True ($null -eq $blocked.Root) 'no run root created when blocked'
        Assert-Equal $parentTmp ([Environment]::GetEnvironmentVariable('TMPDIR')) 'TMPDIR unchanged when blocked'

        # Unset port with no listener -> starts server with persistent TMPDIR before creating pg-run-*.
        Remove-Item -LiteralPath Env:SCCACHE_SERVER_PORT -ErrorAction SilentlyContinue
        $script:enterStarterTmp = $null
        $entered = Enter-PgRunTempRoot -UseSccache -Listening { param($p) $false } -Starter {
            $script:enterStarterTmp = [Environment]::GetEnvironmentVariable('TMPDIR')
            [PSCustomObject]@{ Exit = 0; Text = 'started' }
        }
        Assert-True ($null -eq $entered.Blocker) 'unset port starts server cleanly'
        Assert-Equal $parentTmp $script:enterStarterTmp 'server starter saw persistent TMPDIR, not pg-run'
        Assert-True ($entered.Root -like '*pg-run-*') 'run root was created after server started'
        Assert-Equal $entered.Root ([Environment]::GetEnvironmentVariable('TMPDIR')) 'TMPDIR now points at run root'
    } finally {
        if ($entered -and $entered.Root) { Remove-PgRunTempRoot -Root $entered.Root -PreviousTmpDir $entered.PreviousTmpDir }
        Restore-SccacheTestEnv $saved
    }
}

Test-Case 'pg.ps1 enters the run temp root only after compile-only and guards sccache first' {
    $pg = Get-Content -LiteralPath $pgPath -Raw
    $compileIdx = $pg.IndexOf('compile only; the build slot is released')
    Assert-True ($compileIdx -gt 0) 'pg.ps1 splits compile-only from test execution'
    # New-PgRunTempRoot must only be called via Enter-PgRunTempRoot after compile-only, never unconditionally before it.
    $beforeCompile = $pg.Substring(0, $compileIdx)
    Assert-False ($beforeCompile -match '(?m)^\s*\$runTempRoot\s*=\s*New-PgRunTempRoot') 'compile-only must not run under New-PgRunTempRoot'
    Assert-True ($pg -match 'Enter-PgRunTempRoot') 'pg.ps1 enters the run temp root through the sccache-safe helper'
    Assert-True ($pg -match 'if \(\$usedSccache -and \$sccacheErrorBaseline -and \$code -ne \$script:ExitCodeCacheUnavailable\)') 'post-run error-count check skips after an exit-13 sccache refusal'
    $common = Get-Content -LiteralPath $commonPath -Raw
    Assert-True ($common -match 'CARGO_INCREMENTAL') 'Invoke-SccacheCargoProbe disables incremental compilation so sccache caches the probe'
    Assert-True ($common -match 'SCCACHE_RECACHE') 'Invoke-SccacheCargoProbe forces a cache miss'
}

Test-Case 'real sccache: a server started during a pg run survives after the run temp root is removed and serves a cache miss' -LinuxOnly 'New-PgRunTempRoot is Linux-only' -Skip $script:NoFolder {
    $sccacheCmd = Get-Command sccache -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    $cargoCmd = Get-Command cargo -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $sccacheCmd -or -not $cargoCmd) { Write-Host '        (skipped: sccache or cargo not on PATH)'; return }

    $saved = Save-SccacheTestEnv
    $base = New-SccacheTestDir 'pg-scc-survive'
    $parentTmp = Join-Path $base 'parent-tmp'
    $cacheDir = Join-Path $base 'cache'
    New-Item -ItemType Directory -Force -Path $parentTmp, $cacheDir | Out-Null
    $port = Get-FreeLoopbackPort
    $portSet = $false
    $runRoot = $null
    try {
        [Environment]::SetEnvironmentVariable('SCCACHE_SERVER_PORT', "$port")
        $portSet = $true
        [Environment]::SetEnvironmentVariable('SCCACHE_DIR', $cacheDir)
        [Environment]::SetEnvironmentVariable('SCCACHE_IDLE_TIMEOUT', '60')
        [Environment]::SetEnvironmentVariable('RUSTC_WRAPPER', $sccacheCmd.Source)
        Remove-Item -LiteralPath Env:PANGLOSS_RUN_TMP -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath Env:PG_KEEP_TEST_TEMP -ErrorAction SilentlyContinue
        [Environment]::SetEnvironmentVariable('TMPDIR', $parentTmp)
        $script:SccacheExe = $sccacheCmd.Source

        $prevTmp = $env:TMPDIR
        $runRoot = New-PgRunTempRoot
        Assert-True ($runRoot -and (Test-Path -LiteralPath $runRoot)) 'run temp root created'
        Assert-Equal $runRoot $env:TMPDIR 'TMPDIR points at run temp root'

        # Start the server while TMPDIR is the per-run root (via Test-SccacheHealth, which runs --show-stats).
        $health = Test-SccacheHealth -ExpectedDir $cacheDir
        Assert-True $health.Ok "Test-SccacheHealth must succeed: $($health.Detail)"

        # End the run: delete the per-run temp root and restore TMPDIR.
        $removedRoot = $runRoot
        Remove-PgRunTempRoot -Root $runRoot -PreviousTmpDir $prevTmp
        $runRoot = $null
        Assert-False (Test-Path -LiteralPath $removedRoot) 'run temp root was removed'

        # A later forced cache miss must still compile through the running server and record a miss.
        $rt = Test-SccacheCompileRoundTrip -Probe { Invoke-SccacheCargoProbe -RustRoot $rustRoot }
        Assert-True $rt.Ok "cache miss after run temp root removal must succeed: $($rt.Detail)"
        $statsAfter = (& $sccacheCmd.Source --show-stats 2>&1 | Out-String)
        $missMatch = [regex]::Match($statsAfter, '(?m)^Cache misses\s+(\d+)\s*$')
        Assert-True ($missMatch.Success -and [int64]$missMatch.Groups[1].Value -ge 1) "probe must execute a real cache miss:`n$statsAfter"
    } finally {
        if ($runRoot -and (Test-Path -LiteralPath $runRoot)) { Remove-Item -LiteralPath $runRoot -Recurse -Force -ErrorAction SilentlyContinue }
        if ($portSet) { & $sccacheCmd.Source --stop-server *> $null }
        Restore-SccacheTestEnv $saved
    }
}

Test-Case 'real sccache: the preflight probe fails with a fix hint when the server temp folder is gone' -LinuxOnly 'tests deleted server TMPDIR' -Skip $script:NoFolder {
    $sccacheCmd = Get-Command sccache -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    $cargoCmd = Get-Command cargo -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $sccacheCmd -or -not $cargoCmd) { Write-Host '        (skipped: sccache or cargo not on PATH)'; return }

    $saved = Save-SccacheTestEnv
    $base = New-SccacheTestDir 'pg-scc-doomed'
    $doomedTmp = Join-Path $base 'pg-run-99999-deadbeef'
    $healthyTmp = Join-Path $base 'healthy-tmp'
    $cacheDir = Join-Path $base 'cache'
    New-Item -ItemType Directory -Force -Path $doomedTmp, $healthyTmp, $cacheDir | Out-Null
    $port = Get-FreeLoopbackPort
    $portSet = $false
    try {
        [Environment]::SetEnvironmentVariable('SCCACHE_SERVER_PORT', "$port")
        $portSet = $true
        [Environment]::SetEnvironmentVariable('SCCACHE_DIR', $cacheDir)
        [Environment]::SetEnvironmentVariable('SCCACHE_IDLE_TIMEOUT', '60')
        [Environment]::SetEnvironmentVariable('RUSTC_WRAPPER', $sccacheCmd.Source)
        $script:SccacheExe = $sccacheCmd.Source

        # Simulate a poisoned server started directly under a per-run TMPDIR.
        [Environment]::SetEnvironmentVariable('TMPDIR', $doomedTmp)
        $startOut = & $sccacheCmd.Source --start-server 2>&1 | Out-String
        Assert-Equal 0 $LASTEXITCODE "private sccache server failed to start: $startOut"

        # Delete the server's temp folder; give the client a healthy TMPDIR and even set SCCACHE_CLIENT_SIDE=1.
        Remove-Item -LiteralPath $doomedTmp -Recurse -Force
        [Environment]::SetEnvironmentVariable('TMPDIR', $healthyTmp)
        [Environment]::SetEnvironmentVariable('SCCACHE_CLIENT_SIDE', '1')

        $rt = Test-SccacheCompileRoundTrip -Probe { Invoke-SccacheCargoProbe -RustRoot $rustRoot }
        Assert-False $rt.Ok 'probe must fail when the server temp folder is gone'
        Assert-Equal '1' ([Environment]::GetEnvironmentVariable('SCCACHE_CLIENT_SIDE')) 'probe restores caller SCCACHE_CLIENT_SIDE'
        Assert-True ($rt.Detail -match 'failed against port' -and $rt.Detail -match 'exit ') "probe must fail on the server-side compile itself ($($rt.Detail))"
        Assert-True ($rt.Detail -match 'Fix:') "probe failure must include Fix: ($($rt.Detail))"
        Assert-True ($rt.Detail -match 'sccache --stop-server') "probe failure must name sccache --stop-server ($($rt.Detail))"
        Assert-True ($rt.Detail -match "$port") "probe failure must name port $port ($($rt.Detail))"
    } finally {
        if ($portSet) { & $sccacheCmd.Source --stop-server *> $null }
        Restore-SccacheTestEnv $saved
    }
}

foreach ($dir in $script:OutsideRunRoot) { Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue }
Write-TestSummary
