<#
  .DESCRIPTION
  The warm no-op path of pg.ps1: when this exact tree already passed rustfmt, comment hygiene, clippy and the
  compile-only step for the same cargo inputs, a repeat run skips them and goes straight to the test runner.
  A stamp holds the verdict of those gates only. It never holds a test result: the runner always runs, and cargo
  (inside the runner) still decides what is fresh. A hit needs an exact key match plus an unchanged build
  directory witness; anything else is a miss and the full path runs and rewrites the stamp.
  Escape switches: PANGLOSS_WARM=off (never read or write stamps), PANGLOSS_DOCTEST_SKIP=off (always run doctests).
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

function Get-WarmTreeKey {
    <#
      .DESCRIPTION
      Hex key over the git tree of HEAD, the git status text, the CONTENT of every dirty or untracked path, and
      -Parts (mode, profile, package, flags, toolchain). $null when it cannot be computed exactly: not a git
      tree, more than 300 dirty paths, or a dirty file over 8 MB. Ignored files are not covered; cargo's own
      freshness still sees them when the runner builds.
    #>
    param([Parameter(Mandatory)][string]$RepoRoot, [string[]]$Parts = @())
    $tree = @(& git -C $RepoRoot rev-parse 'HEAD^{tree}' 2>$null)
    if ($LASTEXITCODE -ne 0 -or $tree.Count -ne 1) { return $null }
    $status = @(& git -C $RepoRoot -c core.quotePath=false status --porcelain=v1 --untracked-files=all 2>$null)
    if ($LASTEXITCODE -ne 0 -or $status.Count -gt 300) { return $null }
    $sb = [Text.StringBuilder]::new()
    [void]$sb.Append("tree=$($tree[0])`n")
    foreach ($p in $Parts) { [void]$sb.Append("part=$p`n") }
    foreach ($line in $status) {
        [void]$sb.Append("status=$line`n")
        $path = $line.Substring([Math]::Min(3, $line.Length))
        $arrow = $path.IndexOf(' -> ', [StringComparison]::Ordinal)
        if ($arrow -ge 0) { $path = $path.Substring($arrow + 4) }
        $full = Join-Path $RepoRoot $path
        if ([IO.File]::Exists($full)) {
            if (([IO.FileInfo]::new($full)).Length -gt 8MB) { return $null }
            [void]$sb.Append("content=$path $(Get-Sha256Hex -Bytes ([IO.File]::ReadAllBytes($full)))`n")
        } else {
            [void]$sb.Append("content=$path absent`n")
        }
    }
    Get-Sha256Hex -Bytes ([Text.Encoding]::UTF8.GetBytes($sb.ToString()))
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
    <# .DESCRIPTION True only when a stamp for exactly -Key exists and its recorded witness equals the current one. #>
    param([string]$Key, [string]$Witness, [string]$StampDir = (Get-WarmStampDir))
    if ($env:PANGLOSS_WARM -eq 'off' -or -not $Key -or -not $Witness) { return $false }
    $path = Get-WarmStampPath -Key $Key -StampDir $StampDir
    if (-not [IO.File]::Exists($path)) { return $false }
    [IO.File]::ReadAllText($path).Trim() -eq $Witness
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

function Test-DoctestsCannotMatch {
    <#
      .DESCRIPTION
      True only when a doctest name provably cannot contain -Filter. A doctest name is built from a file path, an
      item path and a line number, so it can hold the filter only if the filter is in the path of a library
      file, or in a library file that also contains a code fence. The filter must be a plain identifier; the
      tests, benches, examples and target directories hold no doctests and are not read. Any other filter
      shape, a missing directory or PANGLOSS_DOCTEST_SKIP=off answers false, so the doctests run.
    #>
    param([string]$Filter, [string]$CrateDir)
    if ($env:PANGLOSS_DOCTEST_SKIP -eq 'off' -or -not $Filter -or $Filter -notmatch '^[A-Za-z_][A-Za-z0-9_]*$') { return $false }
    if (-not $CrateDir -or -not [IO.Directory]::Exists($CrateDir)) { return $false }
    $root = [IO.Path]::GetFullPath($CrateDir).TrimEnd('/') + '/'
    $fence = '```'
    foreach ($f in [IO.Directory]::EnumerateFiles($CrateDir, '*', [IO.SearchOption]::AllDirectories)) {
        $rel = [IO.Path]::GetFullPath($f).Substring($root.Length)
        if ($rel -match '^(tests|benches|examples|target)/') { continue }
        if ($rel.IndexOf($Filter, [StringComparison]::OrdinalIgnoreCase) -ge 0) { return $false }
        if (([IO.FileInfo]::new($f)).Length -gt 4MB) { return $false }
        $text = [IO.File]::ReadAllText($f)
        if ($text.IndexOf($Filter, [StringComparison]::OrdinalIgnoreCase) -ge 0 -and $text.Contains($fence)) { return $false }
    }
    $true
}
