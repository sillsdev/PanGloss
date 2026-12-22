<#
  .DESCRIPTION
  Pass receipt for `pg.ps1 -Mode preland`: a passing preland on a clean tree is recorded under a key, and a later
  preland with the same key exits 0 at once ("preland already passed for <sha> at <ts>") with no admission and no work.

  Key: HEAD sha, the sha256 of rust/tools/preland.ps1 and rust/tools/pg.ps1, -Base and its resolved sha, the -Full/-All flags, and a
  hash of the build environment as it was when the run started (Get-PrelandKeyEnvironment). After a pass the
  key is recomputed; a tree edited or HEAD moved mid-run records nothing and says so. A dirty
  tree (tracked changes or untracked files) has no key, so it neither skips nor records. Only exit 0 is recorded, so a
  failed run is never reused, and it drops the receipt an earlier pass left for its key. `-Force` reruns anyway.

  Store: ~/.cache/pangloss/preland-receipts/receipts.json (XDG_CACHE_HOME honoured), newest 200 entries kept.
  PANGLOSS_PRELAND_RECEIPTS=<dir> moves it, =off disables it. Fail-safe: every function swallows its own errors, so a
  receipt problem runs preland normally.
#>

$script:PrelandReceiptMax = 200
# A step pass is reusable this long: long enough for a retry, short enough that what the key cannot see does not drift far.
$script:PrelandStepMaxAgeHours = 24

# Every set variable of these families is in the key, so a new one counts by default.
$script:PrelandKeyEnvFamilies = '^(PANGLOSS_|PG_|HC_|CARGO_|RUST|DOTNET_|NEXTEST_|SCCACHE_)'
# Left out: each differs from run to run, or cannot change a verdict.
$script:PrelandKeyEnvIgnored = @(
    'PANGLOSS_ADMITTED'                                              # pg.ps1 sets it for its own re-run under stile
    'PANGLOSS_PRELAND_RECEIPTS', 'PANGLOSS_PRELAND_REPORTS', 'PANGLOSS_TIMINGS_LOG'    # where records are written
    'CARGO_TARGET_DIR'                                               # where build output goes; differs per worktree
    'CARGO_BUILD_JOBS'                                               # parallelism, chosen from the load
    'CARGO_TERM_COLOR', 'DOTNET_NOLOGO', 'DOTNET_CLI_TELEMETRY_OPTOUT', 'DOTNET_SKIP_FIRST_TIME_EXPERIENCE'    # console and telemetry
    'SCCACHE_IDLE_TIMEOUT'                                           # how long the compiler cache server lives
    'PANGLOSS_TEST_TMP_WAIT_SECONDS'                                 # how long to wait for RAM before stopping
)

function Get-PrelandKeyEnvironment {
    <# .DESCRIPTION The sha256 of the keyed variables, names and values, so no value is stored readable. #>
    $pairs = foreach ($v in [Environment]::GetEnvironmentVariables().GetEnumerator()) {
        if ($v.Key -match $script:PrelandKeyEnvFamilies -and $v.Key -notin $script:PrelandKeyEnvIgnored) { "$($v.Key)=$($v.Value)" }
    }
    $bytes = [Text.Encoding]::UTF8.GetBytes((@($pairs | Sort-Object -CaseSensitive) -join "`0"))
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
}

function Get-PrelandReceiptStore {
    param([string]$Override = "$env:PANGLOSS_PRELAND_RECEIPTS")
    if ($Override -eq 'off') { return $null }
    if ($Override) { return (Join-Path $Override 'receipts.json') }
    $cache = if ($env:XDG_CACHE_HOME) { $env:XDG_CACHE_HOME } else { Join-Path $HOME '.cache' }
    return (Join-Path (Join-Path $cache 'pangloss') 'preland-receipts/receipts.json')
}

function Get-PrelandReceiptKey {
    <#
      .DESCRIPTION
      The key string for this tree, or $null when the tree is dirty or git cannot say.
    #>
    # A run takes -Environment once, before it sets variables of its own, and passes it to every later call.
    param([Parameter(Mandatory)][string]$RepoRoot, [string]$Base = '', [switch]$Full, [switch]$All, [string]$Environment = (Get-PrelandKeyEnvironment))
    try {
        $head = (& git -C $RepoRoot rev-parse HEAD 2>$null | Out-String).Trim()
        if ($head -notmatch '^[0-9a-f]{40}$') { return $null }
        $status = & git -C $RepoRoot status --porcelain --untracked-files=all 2>$null
        if ($LASTEXITCODE -ne 0 -or @($status | Where-Object { $_ }).Count -gt 0) { return $null }
        $hashes = foreach ($f in 'preland.ps1', 'pg.ps1') {
            $p = Join-Path $PSScriptRoot $f
            (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant()
        }
        # The base preland diffs against, resolved: origin/main moving changes what is gated.
        $baseRef = if ($Base) { $Base } else { 'origin/main' }
        $baseSha = (& git -C $RepoRoot rev-parse --verify --quiet "$baseRef^{commit}" 2>$null | Out-String).Trim()
        if (-not $baseSha) { $baseSha = 'unresolved' }
        return "$head|$($hashes -join '|')|base=$Base|basesha=$baseSha|full=$([bool]$Full)|all=$([bool]$All)|env=$Environment"
    } catch { return $null }
}

function Complete-PrelandReceipt {
    <#
      .DESCRIPTION
      After a run: records the pass only when the key taken now equals the key taken before the run (same head, clean tree,
      same base and environment). Returns a one-line reason when nothing was recorded, else $null.
    #>
    param([string]$StartKey, [string]$EndKey, [int]$ExitCode, [string]$Store = (Get-PrelandReceiptStore))
    if (-not $StartKey -or -not $Store) { return $null }
    if ($ExitCode -ne 0) { Remove-PrelandReceipt -Key $StartKey -Store $Store; return $null }
    if ($EndKey -ne $StartKey) { return 'preland passed but no receipt was written: the tree, HEAD, base or environment changed during the run.' }
    if (-not (Save-PrelandReceipt -Key $StartKey -ExitCode $ExitCode -Store $Store)) { return 'preland passed but the receipt could not be written.' }
    return $null
}

function Get-PrelandStepPath {
    <# .DESCRIPTION The file of one step's pass, or $null when there is no key or no store. One small file per step, so a pass rewrites nothing else. #>
    param([string]$TreeKey, [string]$Check, [string]$Store = (Get-PrelandReceiptStore))
    if (-not $TreeKey -or -not $Store) { return $null }
    $hash = [Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes("$TreeKey|step=$Check"))
    return (Join-Path (Join-Path (Split-Path -Parent $Store) 'steps') ([Convert]::ToHexString($hash).ToLowerInvariant()))
}

function Find-PrelandStepPass {
    <# .DESCRIPTION When this step passed on this tree (UTC, as written), or $null. #>
    param([string]$TreeKey, [string]$Check, [string]$Store = (Get-PrelandReceiptStore))
    try {
        $path = Get-PrelandStepPath -TreeKey $TreeKey -Check $Check -Store $Store
        if (-not $path -or -not (Test-Path -LiteralPath $path)) { return $null }
        if (([DateTime]::UtcNow - (Get-Item -LiteralPath $path).LastWriteTimeUtc).TotalHours -gt $script:PrelandStepMaxAgeHours) { return $null }
        return (Get-Content -Raw -LiteralPath $path).Trim()
    } catch { return $null }
}

function Save-PrelandStepPass {
    <# .DESCRIPTION Records that this step passed on this tree and drops records past their age. #>
    param([string]$TreeKey, [string]$Check, [string]$Store = (Get-PrelandReceiptStore))
    try {
        $path = Get-PrelandStepPath -TreeKey $TreeKey -Check $Check -Store $Store
        if (-not $path) { return }
        $dir = Split-Path -Parent $path
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        Set-Content -LiteralPath $path -Value ([DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ'))
        $cutoff = [DateTime]::UtcNow.AddHours(-$script:PrelandStepMaxAgeHours)
        Get-ChildItem -LiteralPath $dir -File | Where-Object { $_.LastWriteTimeUtc -lt $cutoff } | Remove-Item -Force -ErrorAction SilentlyContinue
    } catch { }
}

function Remove-PrelandStepPass {
    <# .DESCRIPTION Forgets this step's pass on this tree, once a run of it ends any other way. #>
    param([string]$TreeKey, [string]$Check, [string]$Store = (Get-PrelandReceiptStore))
    $path = Get-PrelandStepPath -TreeKey $TreeKey -Check $Check -Store $Store
    if ($path -and (Test-Path -LiteralPath $path)) { Remove-Item -LiteralPath $path -Force }
}

function Read-PrelandReceipts {
    param([string]$Store)
    try {
        if (-not $Store -or -not (Test-Path -LiteralPath $Store)) { return @() }
        return @(Get-Content -Raw -LiteralPath $Store | ConvertFrom-Json -ErrorAction Stop)
    } catch { return @() }
}

function Find-PrelandReceipt {
    param([string]$Key, [string]$Store = (Get-PrelandReceiptStore))
    if (-not $Key -or -not $Store) { return $null }
    return (Read-PrelandReceipts -Store $Store | Where-Object { $_.key -eq $Key } | Select-Object -Last 1)
}

function Write-PrelandReceipts {
    param([object[]]$Entries, [string]$Store)
    $tmp = "$Store.$PID.tmp"
    ConvertTo-Json -InputObject @($Entries) -Depth 4 | Set-Content -LiteralPath $tmp -Encoding utf8
    Move-Item -LiteralPath $tmp -Destination $Store -Force
}

function Remove-PrelandReceipt {
    <# .DESCRIPTION Drops the receipt of this key, after a run of it failed. #>
    param([string]$Key, [string]$Store = (Get-PrelandReceiptStore))
    if (-not (Find-PrelandReceipt -Key $Key -Store $Store)) { return }
    Write-PrelandReceipts -Entries @(Read-PrelandReceipts -Store $Store | Where-Object { $_.key -ne $Key }) -Store $Store
}

function Save-PrelandReceipt {
    <#
      .DESCRIPTION
      Records a pass (exit 0 only) for the key, drops older entries for the same key, and keeps the newest 200.
    #>
    param([string]$Key, [int]$ExitCode, [string]$Store = (Get-PrelandReceiptStore))
    try {
        if (-not $Key -or -not $Store -or $ExitCode -ne 0) { return $false }
        $dir = Split-Path -Parent $Store
        if ($dir) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
        $entry = [ordered]@{ key = $Key; head = $Key.Split('|')[0]; ts = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ') }
        $kept = @(Read-PrelandReceipts -Store $Store | Where-Object { $_.key -ne $Key })
        $all = @($kept + [PSCustomObject]$entry)
        if ($all.Count -gt $script:PrelandReceiptMax) { $all = @($all | Select-Object -Last $script:PrelandReceiptMax) }
        Write-PrelandReceipts -Entries $all -Store $Store
        return $true
    } catch { return $false }
}
