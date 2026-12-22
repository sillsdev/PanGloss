<#
  .DESCRIPTION
  The warm no-op path of pg.ps1: when this exact tree already passed rustfmt, comment hygiene, clippy and the
  compile-only step for the same cargo inputs, a repeat run skips them and goes straight to the test runner.
  A stamp holds the verdict of those gates only. It never holds a test result: the runner always runs, and cargo
  (inside the runner) still decides what is fresh. A hit needs an exact key match plus an unchanged build
  directory witness; anything else is a miss and the full path runs and rewrites the stamp.
  Escape switches: PANGLOSS_WARM=off (never read or write stamps), PANGLOSS_DOCTEST_SKIP=off (always run doctests).

  The same content key names the cross-worktree gate store (~/.cache/pangloss/gates): one file per <content key>.<gate>
  for rustfmt, comment hygiene and each clippy command. A worktree whose exact tree, environment and toolchain already
  passed a gate anywhere skips it. Only passes are recorded, never a test result.
  Escape switch: PANGLOSS_LINT_CACHE=off (never read or write the store).
#>

function Get-WarmStampDir {
    param([string]$CacheHome = $(if ($env:XDG_CACHE_HOME) { $env:XDG_CACHE_HOME } else { Join-Path $HOME '.cache' }))
    Join-Path $CacheHome 'pangloss/warm'
}

function Get-Sha256Hex {
    param([Parameter(Mandatory)][AllowEmptyCollection()][byte[]]$Bytes)
    $sha = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($sha.ComputeHash($Bytes)).Replace('-', '').ToLowerInvariant() } finally { $sha.Dispose() }
}

function Get-WarmDirtyDigest {
    <# .DESCRIPTION Status text plus the content hash of every dirty or untracked path under -Root, as lines; $null when over 300 paths or a file over 8 MB. #>
    param([Parameter(Mandatory)][string]$Root)
    $status = @(& git -C $Root -c core.quotePath=false status --porcelain=v1 --untracked-files=all 2>$null)
    if ($LASTEXITCODE -ne 0 -or $status.Count -gt 300) { return $null }
    $lines = [Collections.Generic.List[string]]::new()
    foreach ($line in $status) {
        $lines.Add("status=$line")
        $path = $line.Substring([Math]::Min(3, $line.Length))
        $arrow = $path.IndexOf(' -> ', [StringComparison]::Ordinal)
        if ($arrow -ge 0) { $path = $path.Substring($arrow + 4) }
        $full = Join-Path $Root $path
        if ([IO.File]::Exists($full)) {
            if (([IO.FileInfo]::new($full)).Length -gt 8MB) { return $null }
            $lines.Add("content=$path $(Get-Sha256Hex -Bytes ([IO.File]::ReadAllBytes($full)))")
        } else {
            $lines.Add("content=$path absent")
        }
    }
    , $lines.ToArray()
}

function Get-WarmEnvDigest {
    <#
      .DESCRIPTION
      Sorted name=value lines of every CARGO_*, RUSTC*, RUSTFLAGS*, RUSTDOC*, RUSTUP_*, CLIPPY_* and PANGLOSS_* variable,
      plus a content hash of the directory CLIPPY_CONF_DIR names. Excluded because pg.ps1 sets or varies them per run
      with no effect on what cargo builds: CARGO_TARGET_DIR, CARGO_MANIFEST_*, CARGO_BUILD_JOBS (memory-derived job
      count), PANGLOSS_ADMITTED and PANGLOSS_SKIP_ADMIT (admission bookkeeping), PANGLOSS_WARM, PANGLOSS_LINT_CACHE and
      PANGLOSS_DOCTEST_SKIP (the switches of this path), PANGLOSS_CONFORMANCE_SCOPE and PANGLOSS_CORPUS_REQUIRED (set after the key is taken, no effect on fmt, hygiene or clippy),
      PANGLOSS_TEST_DISK_STRICT and PANGLOSS_TEST_WRITE_LOG (they steer test runs only), and RUSTC_WRAPPER=<absolute sccache path> (pg.ps1 sets it after the key is
      taken; the wrapper does not change what is compiled or linted). Any other RUSTC_WRAPPER value is keyed.
    #>
    $skip = @('CARGO_TARGET_DIR', 'CARGO_BUILD_JOBS', 'PANGLOSS_ADMITTED', 'PANGLOSS_SKIP_ADMIT', 'PANGLOSS_WARM', 'PANGLOSS_LINT_CACHE', 'PANGLOSS_DOCTEST_SKIP', 'PANGLOSS_CONFORMANCE_SCOPE', 'PANGLOSS_CORPUS_REQUIRED', 'PANGLOSS_TEST_DISK_STRICT', 'PANGLOSS_TEST_WRITE_LOG')
    [Environment]::GetEnvironmentVariables().GetEnumerator() |
        Where-Object { $_.Key -match '^(CARGO_|RUSTC|RUSTFLAGS|RUSTDOC|RUSTUP_|CLIPPY_|PANGLOSS_)' -and $_.Key -notin $skip -and $_.Key -notlike 'CARGO_MANIFEST_*' -and -not ($_.Key -eq 'RUSTC_WRAPPER' -and $_.Value -match '(^|[\\/])sccache(\.exe)?$' -and [IO.Path]::IsPathRooted($_.Value)) } |
        Sort-Object Key | ForEach-Object { "env=$($_.Key)=$($_.Value)" }
    $conf = $env:CLIPPY_CONF_DIR
    if ($conf) {
        if ([IO.Directory]::Exists($conf)) {
            foreach ($f in @(Get-ChildItem -LiteralPath $conf -File -Force | Sort-Object Name)) { "clippy-conf=$($f.Name) $(Get-Sha256Hex -Bytes ([IO.File]::ReadAllBytes($f.FullName)))" }
        } else { 'clippy-conf=absent' }
    }
}

function Get-WarmConfigDigest {
    <# .DESCRIPTION One line per cargo config that can change a build: every .cargo/config and .cargo/config.toml from -RustRoot up to the filesystem root (named by its path relative to -RustRoot, so checkouts at the same depth share a key), then $CARGO_HOME (default ~/.cargo) config and config.toml. Gitignored files are covered because they are read directly. #>
    param([Parameter(Mandatory)][string]$RustRoot)
    $lines = [Collections.Generic.List[string]]::new()
    $dir = [IO.Path]::GetFullPath($RustRoot).TrimEnd('/')
    $rel = ''
    $guard = 0
    while ($dir -and $guard++ -lt 64) {
        foreach ($name in 'config', 'config.toml') {
            $cfg = Join-Path $dir ".cargo/$name"
            $h = if ([IO.File]::Exists($cfg)) { Get-Sha256Hex -Bytes ([IO.File]::ReadAllBytes($cfg)) } else { 'absent' }
            $lines.Add("config=$rel.cargo/$name $h")
        }
        $parent = [IO.Path]::GetDirectoryName($dir)
        if (-not $parent -or $parent -eq $dir) { break }
        $dir = $parent; $rel += '../'
    }
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
    foreach ($name in 'config', 'config.toml') {
        $cfg = Join-Path $cargoHome $name
        $h = if ([IO.File]::Exists($cfg)) { Get-Sha256Hex -Bytes ([IO.File]::ReadAllBytes($cfg)) } else { 'absent' }
        $lines.Add("cargo-home-config=$name $h")
    }
    , $lines.ToArray()
}

function Get-WarmToolchainId {
    <# .DESCRIPTION rustc -vV and cargo clippy -V run from the rust root, so rust-toolchain.toml applies as it does to the build. $null when either fails. #>
    param([Parameter(Mandatory)][string]$RustRoot)
    Push-Location $RustRoot
    try {
        $rustc = @(& rustc -vV 2>$null) -join '|'
        $rustcExit = $LASTEXITCODE
        $clippy = @(& cargo clippy -V 2>$null) -join '|'
        if ($rustcExit -ne 0 -or $LASTEXITCODE -ne 0 -or -not $rustc -or -not $clippy) { return $null }
        "rustc=$rustc clippy=$clippy"
    } catch { $null } finally { Pop-Location }
}

function Get-WarmContentKey {
    <#
      .DESCRIPTION
      The one content fingerprint of this file: hex over the git tree of HEAD, the dirty-content digest, the submodule
      status with each initialized submodule's own digest, every cargo config from the rust root up to / and in CARGO_HOME (gitignored ones included),
      the cargo/rustc/PANGLOSS environment and, when -RustRoot is given, rustc -vV and cargo clippy -V. It names no path
      and no mode, so two checkouts of identical content share it. $null, with the reason on the information stream,
      when it cannot be computed exactly: not a git tree, over 300 dirty paths, a dirty file over 8 MB, or no toolchain
      answer. Other ignored files are not covered; the newest-input mtime check in Get-WarmNewestInputTicks guards them.
    #>
    param([Parameter(Mandatory)][string]$RepoRoot, [string]$RustRoot)
    $tree = @(& git -C $RepoRoot rev-parse 'HEAD^{tree}' 2>$null)
    if ($LASTEXITCODE -ne 0 -or $tree.Count -ne 1) { Write-Host '[pg] warm: no key (not a git tree)' -ForegroundColor DarkGray; return $null }
    $sb = [Text.StringBuilder]::new()
    [void]$sb.Append("tree=$($tree[0])`n")
    if ($RustRoot) {
        $toolchain = Get-WarmToolchainId -RustRoot $RustRoot
        if (-not $toolchain) { Write-Host '[pg] warm: no key (rustc -vV or cargo clippy -V failed)' -ForegroundColor DarkGray; return $null }
        [void]$sb.Append("$toolchain`n")
    }
    foreach ($e in @(Get-WarmEnvDigest)) { [void]$sb.Append("$e`n") }
    $digest = Get-WarmDirtyDigest -Root $RepoRoot
    if ($null -eq $digest) { Write-Host '[pg] warm: no key (over 300 dirty paths or a dirty file over 8 MB); running every gate' -ForegroundColor DarkGray; return $null }
    foreach ($l in $digest) { [void]$sb.Append("$l`n") }
    $subs = @(& git -C $RepoRoot submodule status --recursive 2>$null)
    foreach ($line in $subs) {
        [void]$sb.Append("submodule=$line`n")
        $m = [regex]::Match($line, '^\s*[-+U ]?[0-9a-f]+\s+(\S+)')
        if ($line.StartsWith('-') -or -not $m.Success) { continue }
        $subDir = Join-Path $RepoRoot $m.Groups[1].Value
        $head = @(& git -C $subDir rev-parse HEAD 2>$null)
        [void]$sb.Append("submodule-head=$($m.Groups[1].Value) $head`n")
        $subDigest = Get-WarmDirtyDigest -Root $subDir
        if ($null -eq $subDigest) { Write-Host '[pg] warm: no key (a submodule is too dirty); running every gate' -ForegroundColor DarkGray; return $null }
        foreach ($l in $subDigest) { [void]$sb.Append("sub=$l`n") }
    }
    $cfgRoot = if ($RustRoot) { $RustRoot } else { Join-Path $RepoRoot 'rust' }
    foreach ($l in (Get-WarmConfigDigest -RustRoot $cfgRoot)) { [void]$sb.Append("$l`n") }
    Get-Sha256Hex -Bytes ([Text.Encoding]::UTF8.GetBytes($sb.ToString()))
}

function Get-WarmTreeKey {
    <#
      .DESCRIPTION
      The per-worktree stamp key: the content key (pass -ContentKey to reuse one already taken, else it is computed)
      mixed with -Parts (mode, profile, package, flags, checkout path). $null when the content key is $null.
    #>
    param([Parameter(Mandatory)][string]$RepoRoot, [string[]]$Parts = @(), [string]$RustRoot, [string]$ContentKey)
    if (-not $ContentKey) { $ContentKey = Get-WarmContentKey -RepoRoot $RepoRoot -RustRoot $RustRoot }
    if (-not $ContentKey) { return $null }
    $sb = [Text.StringBuilder]::new()
    [void]$sb.Append("content=$ContentKey`n")
    foreach ($p in $Parts) { [void]$sb.Append("part=$p`n") }
    Get-Sha256Hex -Bytes ([Text.Encoding]::UTF8.GetBytes($sb.ToString()))
}

function Get-GateStoreDir {
    param([string]$CacheHome = $(if ($env:XDG_CACHE_HOME) { $env:XDG_CACHE_HOME } else { Join-Path $HOME '.cache' }))
    Join-Path $CacheHome 'pangloss/gates'
}

function Get-GateId {
    <# .DESCRIPTION A file-name-safe gate id: the gate name, plus a short hash of -Detail (the clippy command, the rustfmt identity) when given. #>
    param([Parameter(Mandatory)][ValidateSet('fmt', 'hygiene', 'clippy')][string]$Gate, [string]$Detail = '')
    if (-not $Detail) { return $Gate }
    "$Gate-$((Get-Sha256Hex -Bytes ([Text.Encoding]::UTF8.GetBytes($Detail))).Substring(0, 16))"
}

function Test-GateVerdict {
    <# .DESCRIPTION $true when the gate passed for exactly this content key (any worktree, this user); refreshes the entry's recency. Always $false with PANGLOSS_LINT_CACHE=off. #>
    param([string]$ContentKey, [Parameter(Mandatory)][string]$GateId, [string]$Dir = (Get-GateStoreDir))
    if ($env:PANGLOSS_LINT_CACHE -eq 'off' -or -not $ContentKey) { return $false }
    $entry = Join-Path $Dir "$ContentKey.$GateId"
    if (-not [IO.File]::Exists($entry)) { return $false }
    try { [IO.File]::SetLastWriteTimeUtc($entry, [DateTime]::UtcNow) } catch { }
    $true
}

function Add-GateVerdict {
    <# .DESCRIPTION Records a passed gate (callers never call this for a failure) and keeps the newest 192 entries. #>
    param([string]$ContentKey, [Parameter(Mandatory)][string]$GateId, [string]$Dir = (Get-GateStoreDir), [int]$Keep = 192)
    if ($env:PANGLOSS_LINT_CACHE -eq 'off' -or -not $ContentKey) { return }
    try {
        [void][IO.Directory]::CreateDirectory($Dir)
        $tmp = Join-Path $Dir ".$ContentKey.$GateId.$PID"
        [IO.File]::WriteAllText($tmp, "passed $GateId $([DateTime]::UtcNow.ToString('o'))`n")
        [IO.File]::Move($tmp, (Join-Path $Dir "$ContentKey.$GateId"), $true)
        foreach ($t in @(Get-ChildItem -LiteralPath $Dir -File -Force | Where-Object { $_.Name.StartsWith('.') -and $_.LastWriteTimeUtc -lt [DateTime]::UtcNow.AddHours(-1) })) { Remove-Item -LiteralPath $t.FullName -Force -ErrorAction SilentlyContinue }
        $all = @(Get-ChildItem -LiteralPath $Dir -File | Where-Object { $_.Name -match '^[0-9a-f]{64}\.' } | Sort-Object LastWriteTimeUtc -Descending)
        if ($all.Count -gt $Keep) { $all | Select-Object -Skip $Keep | Remove-Item -Force -ErrorAction SilentlyContinue }
    } catch { }
}

function Get-WarmNewestInputTicks {
    <#
      .DESCRIPTION
      Newest write time (UTC ticks) over every tracked file of the repository and of each initialized submodule, the
      untracked files under rust/, Cargo.lock and the cargo config files. Cargo decides freshness by mtime, so a rewrite
      with the same content (a branch switch A to B to A, a touch) is invisible to the content key but newer than the
      stamp; include_str! targets and the machine submodule live outside rust/. Measured at 4082 tracked files: about
      50 to 80 ms more than scanning rust/ alone.
    #>
    param([Parameter(Mandatory)][string]$RepoRoot)
    $newest = 0L
    $base = $RepoRoot.TrimEnd('/') + '/'
    $paths = [Collections.Generic.List[string]]::new()
    $paths.AddRange([string[]]@(& git -C $RepoRoot -c core.quotePath=false ls-files 2>$null))
    $paths.AddRange([string[]]@(& git -C $RepoRoot -c core.quotePath=false ls-files --others --exclude-standard -- rust 2>$null))
    foreach ($line in @(& git -C $RepoRoot submodule status --recursive 2>$null)) {
        $m = [regex]::Match($line, '^[ +U]\S+\s+(\S+)')
        if (-not $m.Success) { continue }
        $sub = $m.Groups[1].Value
        $paths.AddRange([string[]]@(& git -C ($base + $sub) -c core.quotePath=false ls-files 2>$null | ForEach-Object { "$sub/$_" }))
    }
    $paths.Add('rust/.cargo/config.toml'); $paths.Add('rust/.cargo/config'); $paths.Add('.cargo/config.toml'); $paths.Add('.cargo/config')
    foreach ($p in $paths) {
        $t = [IO.File]::GetLastWriteTimeUtc($base + $p).Ticks
        if ($t -gt $newest) { $newest = $t }
    }
    $newest
}

function Get-WarmWitness {
    <# .DESCRIPTION Write times of the profile directory's deps and .fingerprint: any cargo build or cleanup that changes artifacts changes them. $null when absent. #>
    param([Parameter(Mandatory)][string]$TargetDir, [Parameter(Mandatory)][string]$Profile)
    $parts = foreach ($d in 'deps', '.fingerprint') {
        $dir = Join-Path (Join-Path $TargetDir $Profile) $d
        if (-not [IO.Directory]::Exists($dir)) { return $null }
        "$d=$([IO.Directory]::GetLastWriteTimeUtc($dir).Ticks)"
    }
    $parts -join ';'
}

function Get-WarmStampPath {
    param([Parameter(Mandatory)][string]$Key, [string]$StampDir = (Get-WarmStampDir))
    Join-Path $StampDir $Key
}

function Test-WarmStamp {
    <#
      .DESCRIPTION
      True only when a stamp for exactly -Key exists, its recorded witness equals the current one, and no build input is
      newer than the stamp (-NewestInputTicks from Get-WarmNewestInputTicks): then cargo has nothing to rebuild. Any other
      answer sends the run down the normal path, which probes and admits.
    #>
    param([string]$Key, [string]$Witness, [long]$NewestInputTicks = [long]::MaxValue, [string]$StampDir = (Get-WarmStampDir))
    if ($env:PANGLOSS_WARM -eq 'off' -or $env:PANGLOSS_FRESH_PROBE -eq 'off' -or -not $Key -or -not $Witness) { return $false }
    $path = Get-WarmStampPath -Key $Key -StampDir $StampDir
    if (-not [IO.File]::Exists($path)) { return $false }
    if ([IO.File]::ReadAllText($path).Trim() -ne $Witness) { return $false }
    $NewestInputTicks -le [IO.File]::GetLastWriteTimeUtc($path).Ticks
}

function Write-WarmStamp {
    <# .DESCRIPTION Records that the gates passed for -Key with -Witness as the build directory state. Keeps the 64 newest stamps. #>
    param([string]$Key, [string]$Witness, [string]$StampDir = (Get-WarmStampDir))
    if ($env:PANGLOSS_WARM -eq 'off' -or -not $Key -or -not $Witness) { return }
    try {
        [void][IO.Directory]::CreateDirectory($StampDir)
        [IO.File]::WriteAllText((Get-WarmStampPath -Key $Key -StampDir $StampDir), $Witness)
        $all = @(Get-ChildItem -LiteralPath $StampDir -File | Sort-Object LastWriteTimeUtc -Descending)
        if ($all.Count -gt 64) { $all | Select-Object -Skip 64 | Remove-Item -Force -ErrorAction SilentlyContinue }
    } catch { }
}

function Write-WarmStampIfPassed {
    <# .DESCRIPTION Writes the stamp only when every gate exit code in -ExitCodes is 0 (lint, then compile-only). #>
    param([string]$Key, [string]$Witness, [int[]]$ExitCodes, [string]$StampDir = (Get-WarmStampDir))
    if (@($ExitCodes | Where-Object { $_ -ne 0 }).Count -gt 0) { return }
    Write-WarmStamp -Key $Key -Witness $Witness -StampDir $StampDir
}

function Test-DoctestsCannotMatch {
    <#
      .DESCRIPTION
      True only when a doctest name provably cannot contain -Filter. A doctest name is "<file> - <item path> (line N)".
      The filter must be a plain identifier that is no substring of the fixed text of a name ("src/lib.rs - (line 0)", so
      line, rs, src and digits never qualify), is in no library file path, and appears only in library files that hold
      no code fence, no include/doc-attribute (included docs), and no macro_rules!. No library file may hold both a
      macro_rules! and a code fence (a macro could generate a documented item named by the filter), and none may use
      paste! or concat_idents!. tests, benches, examples and target hold no doctests and are not read. Any doubt, a
      missing directory or PANGLOSS_DOCTEST_SKIP=off answers false, so the doctests run.
    #>
    param([string]$Filter, [string]$CrateDir)
    if ($env:PANGLOSS_DOCTEST_SKIP -eq 'off' -or -not $Filter -or $Filter -notmatch '^[A-Za-z_][A-Za-z0-9_]*$') { return $false }
    if ('src/lib.rs - (line 0123456789)'.IndexOf($Filter, [StringComparison]::OrdinalIgnoreCase) -ge 0) { return $false }
    if (-not $CrateDir -or -not [IO.Directory]::Exists($CrateDir)) { return $false }
    $crateName = Split-Path -Leaf $CrateDir.TrimEnd('/')
    if ("crates/$crateName/".IndexOf($Filter, [StringComparison]::OrdinalIgnoreCase) -ge 0) { return $false }
    $root = [IO.Path]::GetFullPath($CrateDir).TrimEnd('/') + '/'
    $fence = '```'
    $risky = '(?s)include_str!|include!|#\[doc\s*=|#!\[doc\s*=|doc\s*=\s*include|macro_rules!'
    foreach ($f in [IO.Directory]::EnumerateFiles($CrateDir, '*', [IO.SearchOption]::AllDirectories)) {
        $rel = [IO.Path]::GetFullPath($f).Substring($root.Length)
        if ($rel -match '^(tests|benches|examples|target)/') { continue }
        if ($rel.IndexOf($Filter, [StringComparison]::OrdinalIgnoreCase) -ge 0) { return $false }
        if (([IO.FileInfo]::new($f)).Length -gt 4MB) { return $false }
        $text = [IO.File]::ReadAllText($f)
        if ($text -match 'paste!|concat_idents!') { return $false }
        if ($text.Contains($fence) -and $text.Contains('macro_rules!')) { return $false }
        if ($text.IndexOf($Filter, [StringComparison]::OrdinalIgnoreCase) -ge 0 -and ($text.Contains($fence) -or $text -match $risky)) { return $false }
    }
    $true
}
