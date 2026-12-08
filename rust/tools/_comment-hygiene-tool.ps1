<#
.DESCRIPTION
Resolves a content-keyed native checker, building through pg.ps1 only on a cache miss.
#>
function Get-HygieneInputFingerprint {
    param([Parameter(Mandatory)][string]$RepoRoot)
    $paths = @(
        [IO.DirectoryInfo]::new((Join-Path $RepoRoot 'rust/crates/pg-comment-hygiene')).EnumerateFiles('*', [IO.SearchOption]::AllDirectories)
        foreach ($relative in @('rust/Cargo.toml', 'rust/Cargo.lock', '.cargo/config.toml', '.cargo/config', 'rust/.cargo/config.toml', 'rust/.cargo/config', 'rust-toolchain', 'rust-toolchain.toml', 'rust/rust-toolchain', 'rust/rust-toolchain.toml')) {
            $path = Join-Path $RepoRoot $relative
            if (Test-Path -LiteralPath $path -PathType Leaf) { Get-Item -LiteralPath $path }
        }
    ) | Sort-Object FullName
    $parts = foreach ($file in $paths) {
        $relative = [IO.Path]::GetRelativePath($RepoRoot, $file.FullName)
        "$relative`n$([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([IO.File]::ReadAllBytes($file.FullName))))"
    }
    $bytes = [Text.Encoding]::UTF8.GetBytes(($parts -join "`n"))
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
}

function Get-HygieneStoreRoot {
    # Per-user, per OS and arch; PANGLOSS_HYGIENE_STORE replaces the base so tests isolate their store.
    $base = if ($env:PANGLOSS_HYGIENE_STORE) { $env:PANGLOSS_HYGIENE_STORE }
    elseif ($IsWindows) { Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'pangloss/comment-hygiene' }
    else {
        $cacheHome = if ($env:XDG_CACHE_HOME) { $env:XDG_CACHE_HOME } else { Join-Path $HOME '.cache' }
        Join-Path $cacheHome 'pangloss/comment-hygiene'
    }
    $os = if ($IsWindows) { 'windows' } elseif ($IsMacOS) { 'macos' } else { 'linux' }
    $arch = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
    Join-Path $base "$os-$arch"
}

function Get-HygieneBootstrapTargetDir {
    # A sibling of the store root, because store eviction treats every child of the root as a fingerprint.
    return "$(Get-HygieneStoreRoot)-target"
}

function Get-HygieneCachedPath {
    param([string]$Fingerprint)
    $name = if ($IsWindows) { 'pg-comment-hygiene.exe' } else { 'pg-comment-hygiene' }
    return Join-Path (Get-HygieneStoreRoot) "$Fingerprint/$name"
}

function Invoke-HygieneStoreEviction {
    <# .DESCRIPTION Keeps the -Keep most recently used fingerprint dirs; the -Protect one is never deleted. #>
    param([string]$Protect, [int]$Keep = 8)
    $root = Get-HygieneStoreRoot
    if (-not [IO.Directory]::Exists($root)) { return }
    $dirs = @([IO.DirectoryInfo]::new($root).EnumerateDirectories() | Sort-Object LastWriteTimeUtc -Descending)
    foreach ($d in ($dirs | Select-Object -Skip $Keep)) {
        if ($d.Name -eq $Protect) { continue }
        try { Remove-Item -LiteralPath $d.FullName -Recurse -Force -ErrorAction Stop } catch {}
    }
}

function Resolve-HygieneTool {
    $root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
    $fingerprint = Get-HygieneInputFingerprint -RepoRoot $root
    $binary = Get-HygieneCachedPath -Fingerprint $fingerprint
    if (Test-Path -LiteralPath $binary -PathType Leaf) {
        # Recency drives eviction, so a hit refreshes the directory's mtime.
        try { (Get-Item -LiteralPath (Split-Path $binary)).LastWriteTimeUtc = [DateTime]::UtcNow } catch {}
        return $binary
    }
    [Console]::Error.WriteLine('[hygiene] native checker missing or stale; bootstrapping through the managed build.')
    Push-Location $root
    $hadCargoPassthrough = Test-Path Env:PANGLOSS_EXTRA_ARGS
    $cargoPassthrough = $env:PANGLOSS_EXTRA_ARGS
    try {
        Remove-Item Env:PANGLOSS_EXTRA_ARGS -ErrorAction SilentlyContinue
        & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'pg.ps1') -Mode build -Package pg-comment-hygiene -DebugProfile -HygieneBootstrap 2>&1 |
            ForEach-Object { [Console]::Error.WriteLine([string]$_) }
        if ($LASTEXITCODE -ne 0) { throw "Native hygiene checker bootstrap failed (exit $LASTEXITCODE)." }
    } finally {
        if ($hadCargoPassthrough) { [Environment]::SetEnvironmentVariable('PANGLOSS_EXTRA_ARGS', $cargoPassthrough, 'Process') }
        else { Remove-Item Env:PANGLOSS_EXTRA_ARGS -ErrorAction SilentlyContinue }
        Pop-Location
    }
    $fingerprint = Get-HygieneInputFingerprint -RepoRoot $root
    $binary = Get-HygieneCachedPath -Fingerprint $fingerprint
    if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) { throw 'Managed bootstrap did not publish a current native hygiene checker.' }
    return $binary
}

function Get-HygieneArtifactPath {
    param([string[]]$Lines)
    $executables = @($Lines | Where-Object { $_.StartsWith('{') } | ForEach-Object {
        $message = $_ | ConvertFrom-Json
        if ($message.reason -eq 'compiler-artifact' -and $message.target.name -eq 'pg-comment-hygiene' -and $message.target.kind -contains 'bin' -and $message.executable) {
            $message.executable
        }
    } | Select-Object -Unique)
    if ($executables.Count -ne 1) { throw 'Cargo did not report exactly one native hygiene checker executable.' }
    return $executables[0]
}

function Test-HygieneCurrent {
    param([string]$Path, [string]$Fingerprint)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $false }
    try { $stamp = & $Path --build-fingerprint 2>$null; return ($LASTEXITCODE -eq 0 -and $stamp -ceq $Fingerprint) } catch { return $false }
}

function Move-HygieneFile {
    param([string]$From, [string]$To)
    [IO.File]::Move($From, $To, $true)
}

function Publish-HygieneTool {
    param([string]$RepoRoot, [string]$SourcePath, [string]$Fingerprint)
    if ((Get-HygieneInputFingerprint -RepoRoot $RepoRoot) -ne $Fingerprint) {
        throw 'Hygiene build inputs changed during compilation; rerun bootstrap before using the checker.'
    }
    $destination = Get-HygieneCachedPath -Fingerprint $Fingerprint
    if (-not (Test-Path -LiteralPath $SourcePath -PathType Leaf)) { throw "Hygiene bootstrap produced no executable at $SourcePath." }
    New-Item -ItemType Directory -Force (Split-Path $destination) | Out-Null
    $temporary = Join-Path (Split-Path $destination) "$([guid]::NewGuid().ToString('N'))-$([IO.Path]::GetFileName($destination))"
    try {
        Copy-Item -LiteralPath $SourcePath -Destination $temporary
        $stamp = & $temporary --build-fingerprint
        if ($LASTEXITCODE -ne 0 -or $stamp -cne $Fingerprint) { throw 'Built hygiene executable does not match the requested source fingerprint; refusing publication.' }
        if ((Get-HygieneInputFingerprint -RepoRoot $RepoRoot) -ne $Fingerprint) { throw 'Hygiene inputs changed before publication; rerun bootstrap.' }
        # A concurrent bootstrap may have published already; Windows refuses to overwrite an executable another process is running.
        if (-not (Test-HygieneCurrent -Path $destination -Fingerprint $Fingerprint)) {
            try { Move-HygieneFile -From $temporary -To $destination }
            catch {
                if (-not (Test-HygieneCurrent -Path $destination -Fingerprint $Fingerprint)) { throw }
                [Console]::Error.WriteLine("[hygiene] move onto $destination failed ($($_.Exception.Message)); the destination is already current, keeping it.")
            }
        }
        (Get-Item -LiteralPath (Split-Path $destination)).LastWriteTimeUtc = [DateTime]::UtcNow
        Invoke-HygieneStoreEviction -Protect $Fingerprint
    } finally {
        if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary -Force }
    }
}
