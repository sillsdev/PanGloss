<#
  .DESCRIPTION
  The pass-reuse key `pg.ps1` hands `stile run --key` for -Mode check and -Mode test: a hash of everything that
  decides the result. Anything unreadable or unusual means no key, and the check runs.
#>

$script:PassKeyModes = @('check', 'test')
$script:PassKeyEnvPrefix = '^(CARGO_|RUST|NEXTEST_|PANGLOSS_|PG_|HC_|CASCADE_|SPELLER_|SCCACHE_|CC|CXX|CFLAGS|CXXFLAGS|AR|LD_|CLIPPY_|DOTNET_|MSBUILD|NUGET_|LC_|XDG_|RAYON_|MOTIF_|PKG_CONFIG|GIT_)'
$script:PassKeyEnvName = @('PATH', 'HOME', 'LANG', 'TZ', 'CI', 'GITHUB_ACTIONS', 'DOCS_RS', 'UPDATE_GOLDEN',
    'LIBRARY_PATH', 'CPATH', 'C_INCLUDE_PATH', 'PYTHONPATH', 'NODE_OPTIONS', 'BASH_ENV')
# Per-run job and admission values: hashing them would stop every reuse.
$script:PassKeyEnvPerRun = @('CARGO_BUILD_JOBS', 'CARGO_MAKEFLAGS', 'PANGLOSS_ADMITTED', 'PANGLOSS_PREFLIGHT_DONE', 'PANGLOSS_PASS_KEY', 'PANGLOSS_PASS_STATE', 'PANGLOSS_PASS_COMPLETE_FILE', 'PANGLOSS_TIMINGS_LOG')
# A set value rewrites an expectation, swaps the compiler or runner, or points a test at other data.
$script:PassKeyEnvRefuse = '^(UPDATE_GOLDEN|MOTIF_CONTRACT_REGENERATE|PANGLOSS_WRITE_.*|PANGLOSS_EXTRA_ARGS|.*_RUNNER|RUSTC|RUSTC_WORKSPACE_WRAPPER|CARGO_BUILD_RUSTC.*|LD_PRELOAD|NEXTEST_RETRIES|NEXTEST_PROFILE|HC_CONFORMANCE_SUITE|PANGLOSS_FW_PROJECTS_DIR|CI|GITHUB_ACTIONS)$'
# Ignored paths a tree may hold and still be keyed; `rust/.fetched/` is hashed separately.
$script:PassKeyIgnored = '^(\.tmp/|rust/target/|conformance/|rust/\.fetched/|packages/service-types/node_modules/|\.stile-keep$|rust/tools/(.*/)?__pycache__/)'
$script:PassKeyTools = @('cc', 'ld', 'mold', 'bash', 'node', 'npm', 'sha256sum', 'python3', 'pwsh', 'bwrap', 'cargo', 'rustc', 'cargo-nextest', 'sccache')

function Get-PgTextHash {
    param([Parameter(Mandatory)][AllowEmptyString()][string]$Text)
    $sha = [Security.Cryptography.SHA256]::Create()
    try { -join ($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($Text)) | ForEach-Object { $_.ToString('x2') }) } finally { $sha.Dispose() }
}

function Invoke-PgKeyGit {
    # Git output, or a throw: a failed read must never look like an empty one.
    param([Parameter(Mandatory)][string]$Root, [Parameter(Mandatory)][string[]]$GitArgs)
    $out = @(& git -C $Root -c core.quotepath=off @GitArgs 2>$null)
    if ($LASTEXITCODE -ne 0) { throw "git $($GitArgs -join ' ') failed in $Root" }
    $out
}

function Get-PgTreeHash {
    <# .DESCRIPTION The git tree of the working folder, edits and new files included, written through a copy of the index. #>
    param([Parameter(Mandatory)][string]$RepoRoot)
    $index = "$(Invoke-PgKeyGit $RepoRoot @('rev-parse', '--path-format=absolute', '--git-path', 'index'))"
    $copy = Join-Path ([IO.Path]::GetTempPath()) "pg-index-$([guid]::NewGuid().ToString('N'))"
    $previous = $env:GIT_INDEX_FILE
    try {
        if (Test-Path -LiteralPath $index) {
            Copy-Item -LiteralPath $index -Destination $copy
            # Git rechecks a file written in the same instant as its index, so the copy keeps the index's time.
            [IO.File]::SetLastWriteTimeUtc($copy, [IO.File]::GetLastWriteTimeUtc($index))
        }
        $env:GIT_INDEX_FILE = $copy
        $null = Invoke-PgKeyGit $RepoRoot @('add', '-A')
        "$(Invoke-PgKeyGit $RepoRoot @('write-tree'))"
    } finally {
        $env:GIT_INDEX_FILE = $previous
        Remove-Item -LiteralPath $copy -Force -ErrorAction SilentlyContinue
    }
}

function Assert-PgBytesMatchIndex {
    # The tree hash hides CRLF working copies and assume-unchanged or skip-worktree files.
    param([Parameter(Mandatory)][string]$Root)
    $flagged = @(Invoke-PgKeyGit $Root @('ls-files', '-v') | Where-Object { $_ -cmatch '^([a-z]|S) ' })
    if ($flagged.Count) { throw "assume-unchanged or skip-worktree file in ${Root}: $($flagged[0])" }
    $crlf = @(Invoke-PgKeyGit $Root @('ls-files', '--eol', '--cached', '--others', '--exclude-standard') | Where-Object { $_ -match 'w/(crlf|mixed)\s+attr/[^\t]*eol=lf' })
    if ($crlf.Count) { throw "CRLF working copy of an eol=lf file in ${Root}: $($crlf[0])" }
}

function Get-PgFolderStamp {
    # Path, size and write time of every file under a data folder the tests read; 'absent' when there is none.
    param([Parameter(Mandatory)][string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { return 'absent' }
    # A link's size and time are not its target's; a linked root is refused before anything walks through it.
    $root = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if ($root.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "symbolic link in a keyed data folder: $($root.FullName)" }
    $items = @($root) + @(Get-ChildItem -LiteralPath $Path -Recurse -Force -ErrorAction Stop)
    $link = $items | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint } | Select-Object -First 1
    if ($link) { throw "symbolic link in a keyed data folder: $($link.FullName)" }
    Get-PgTextHash (@($items | Where-Object { -not $_.PSIsContainer } | Sort-Object FullName |
                ForEach-Object { "$($_.FullName)|$($_.Length)|$($_.LastWriteTimeUtc.Ticks)" }) -join "`n")
}

function Get-PgToolFacts {
    <# .DESCRIPTION Toolchain versions (asked from rust/, so overrides resolve), system identity and the non-dpkg tools. #>
    param([Parameter(Mandatory)][string]$RustRoot)
    $facts = [ordered]@{}
    Push-Location $RustRoot
    try {
        $ask = @{ rustc = @('rustc', '-vV'); 'cargo' = @('cargo', '-V'); clippy = @('cargo', 'clippy', '-V'); git = @('git', '--version') }
        if (Get-Command cargo-nextest -ErrorAction SilentlyContinue) { $ask.nextest = @('cargo', 'nextest', '--version') } else { $facts.nextest = 'absent' }
        if (Get-Command sccache -ErrorAction SilentlyContinue) { $ask.sccache = @('sccache', '--version') } else { $facts.sccache = 'absent' }
        foreach ($name in ($ask.Keys | Sort-Object)) {
            $exe = $ask[$name][0]
            $rest = @($ask[$name] | Select-Object -Skip 1)
            $out = @(& $exe @rest 2>$null)
            if ($LASTEXITCODE -ne 0 -or -not $out) { throw "cannot read the $name version" }
            $facts[$name] = $out -join ';'
        }
    } finally { Pop-Location }
    $facts.pwshVersion = "$($PSVersionTable.PSVersion)"
    $facts.dpkg = (Get-FileHash -LiteralPath '/var/lib/dpkg/status' -Algorithm SHA256 -ErrorAction Stop).Hash
    $facts.kernel = "$(& uname -r)"
    if ($LASTEXITCODE -ne 0) { throw 'cannot read the kernel release' }
    $facts.cpu = "$(Select-String -LiteralPath '/proc/cpuinfo' -Pattern '^(flags|Features)' -ErrorAction Stop | Select-Object -First 1 -ExpandProperty Line)"
    foreach ($tool in $script:PassKeyTools) {
        $found = Get-Command $tool -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        $facts["tool:$tool"] = if ($found) {
            $item = Get-Item -LiteralPath $found.Source -Force
            $target = $item.ResolveLinkTarget($true)
            if ($target) { $item = Get-Item -LiteralPath $target.FullName -Force }
            "$($item.FullName)|$($item.Length)|$($item.LastWriteTimeUtc.Ticks)"
        } else { 'absent' }
    }
    $facts
}

function Get-PgConfigFiles {
    # Cargo and clippy settings from outside the tree: each ancestor of rust/, CARGO_HOME and CLIPPY_CONF_DIR.
    param([Parameter(Mandatory)][string]$RustRoot, [Parameter(Mandatory)][hashtable]$Environment)
    $paths = [Collections.Generic.List[string]]::new()
    for ($dir = [IO.Path]::GetFullPath($RustRoot); $dir; $dir = [IO.Path]::GetDirectoryName($dir)) {
        foreach ($n in '.cargo/config', '.cargo/config.toml', 'clippy.toml', '.clippy.toml') { $paths.Add((Join-Path $dir $n)) }
    }
    $cargoHome = if ($Environment['CARGO_HOME']) { $Environment['CARGO_HOME'] } else { Join-Path "$($Environment['HOME'])" '.cargo' }
    foreach ($n in 'config', 'config.toml') { $paths.Add((Join-Path $cargoHome $n)) }
    if ($Environment['CLIPPY_CONF_DIR']) { foreach ($n in 'clippy.toml', '.clippy.toml') { $paths.Add((Join-Path $Environment['CLIPPY_CONF_DIR'] $n)) } }
    foreach ($p in $paths) { if (Test-Path -LiteralPath $p -PathType Leaf) { "$p=$((Get-FileHash -LiteralPath $p -Algorithm SHA256 -ErrorAction Stop).Hash)" } }
}

function Get-PgStateParts {
    <#
      .DESCRIPTION
      The ordered key-input lines hashed by Get-PgStateHash: repository, tree, HEAD, merge bases, side checkouts, data
      folders, outside config and tools. Throws what cannot be read or keyed.
    #>
    param(
        [Parameter(Mandatory)][string]$RepoRoot,
        [Parameter(Mandatory)][hashtable]$Environment,
        [string]$AffectedBase = '',
        $ToolFacts = $null
    )
    $rustRoot = Join-Path $RepoRoot 'rust'
    $lines = [Collections.Generic.List[string]]::new()
    $lines.Add("repo=$(Invoke-PgKeyGit $RepoRoot @('rev-parse', '--path-format=absolute', '--git-common-dir'))")
    $lines.Add("directory=$([IO.Path]::GetFullPath($RepoRoot))")
    Assert-PgBytesMatchIndex -Root $RepoRoot
    $other = @(Invoke-PgKeyGit $RepoRoot @('--no-optional-locks', 'status', '--porcelain', '--ignored') | Where-Object { $_ -like '!! *' } |
            ForEach-Object { $_.Substring(3).Trim('"') } | Where-Object { $_ -notmatch $script:PassKeyIgnored })
    if ($other.Count) { throw "ignored path that could decide the result: $($other[0])" }
    $lines.Add("tree=$(Get-PgTreeHash -RepoRoot $RepoRoot)")
    $lines.Add("head=$(Invoke-PgKeyGit $RepoRoot @('rev-parse', 'HEAD'))")
    # check picks its service-types step by the diff from origin/main, and -Affected its crates.
    foreach ($base in @('origin/main', $AffectedBase) | Where-Object { $_ } | Select-Object -Unique) {
        $lines.Add("base:$base=$(Invoke-PgKeyGit $RepoRoot @('merge-base', $base, 'HEAD'))")
    }
    # write-tree records only the submodule's commit, so edits inside machine/ are checked apart.
    $machine = Join-Path $RepoRoot 'machine'
    if (Test-Path -LiteralPath (Join-Path $machine '.git')) {
        $problem = Get-PgMachineProblem -RepoRoot $RepoRoot
        if ($problem) { throw $problem }
        $lines.Add("machine=$(Invoke-PgKeyGit $machine @('rev-parse', 'HEAD'))")
    } elseif ((Test-Path -LiteralPath $machine) -and @(Get-ChildItem -LiteralPath $machine -Force).Count) {
        throw 'machine/ holds files but is not a checkout'
    } else { $lines.Add('machine=absent') }
    $suite = Join-Path $RepoRoot 'conformance'
    $pin = "$(Get-Content -LiteralPath (Join-Path $RepoRoot 'conformance.commit') -ErrorAction Stop)".Trim()
    if (-not (Test-Path -LiteralPath (Join-Path $suite '.git'))) { throw 'conformance/ is not a checkout' }
    if ("$(Invoke-PgKeyGit $suite @('rev-parse', 'HEAD'))" -ne $pin) { throw 'conformance/ is not at the pinned commit' }
    $edits = @(Invoke-PgKeyGit $suite @('--no-optional-locks', 'status', '--porcelain', '--ignored') | Where-Object { $_ -notmatch '__pycache__/$' })
    if ($edits.Count) { throw "conformance/ has local changes: $($edits[0])" }
    Assert-PgBytesMatchIndex -Root $suite
    $lines.Add("conformance=$pin")
    $corpus = if ($Environment['PANGLOSS_CORPUS_ROOT']) { $Environment['PANGLOSS_CORPUS_ROOT'] } else { Join-Path "$($Environment['HOME'])" '.cache/pangloss/corpus' }
    $lines.Add("corpus=$(Get-PgFolderStamp $corpus)")
    $lines.Add("fetched=$(Get-PgFolderStamp (Join-Path $rustRoot '.fetched'))")
    foreach ($config in Get-PgConfigFiles -RustRoot $rustRoot -Environment $Environment) { $lines.Add("config:$config") }
    if ($null -eq $ToolFacts) { $ToolFacts = Get-PgToolFacts -RustRoot $rustRoot }
    foreach ($name in ($ToolFacts.Keys | Sort-Object)) { $lines.Add("$name=$($ToolFacts[$name])") }
    @($lines)
}

function Get-PgStateHash {
    <#
      .DESCRIPTION
      The part of the key that can change while a check runs: repository, tree, HEAD, merge bases, side checkouts, data
      folders, outside config and tools. Throws what cannot be read or keyed.
    #>
    param(
        [Parameter(Mandatory)][string]$RepoRoot,
        [Parameter(Mandatory)][hashtable]$Environment,
        [string]$AffectedBase = '',
        $ToolFacts = $null
    )
    Get-PgTextHash ((Get-PgStateParts -RepoRoot $RepoRoot -Environment $Environment -AffectedBase $AffectedBase -ToolFacts $ToolFacts) -join "`n")
}

function Get-PgPassKey {
    <#
      .DESCRIPTION
      { Key; State; Reason }. Key is $null, and Reason says why, when this run must not be reused. -Environment is the
      environment pg.ps1 started with.
    #>
    param(
        [Parameter(Mandatory)][string]$Mode,
        [Parameter(Mandatory)][string]$RepoRoot,
        [Parameter(Mandatory)][hashtable]$Bound,
        [Parameter(Mandatory)][hashtable]$Environment,
        $ToolFacts = $null
    )
    $none = { param($why) [PSCustomObject]@{ Key = $null; State = $null; Reason = $why } }
    if ($Mode -notin $script:PassKeyModes) { return & $none "-Mode $Mode is never keyed" }
    foreach ($switch in 'NoSccache', 'HygieneBootstrap', 'CompileOnly') { if ($Bound[$switch]) { return & $none "-$switch is never keyed" } }
    if ($Environment['PANGLOSS_SKIP_ADMIT'] -eq '1') { return & $none 'PANGLOSS_SKIP_ADMIT=1' }
    $refused = @($Environment.Keys | Where-Object { $_ -match $script:PassKeyEnvRefuse } | Sort-Object)
    if ($Environment['RUSTC_WRAPPER'] -and (Split-Path -Leaf $Environment['RUSTC_WRAPPER']) -ne 'sccache') { $refused += 'RUSTC_WRAPPER' }
    if ($refused.Count) { return & $none "$($refused -join ', ') set" }
    $outside = @($Bound['ExtraArgs'] | Where-Object { $_ -match '^--(config|manifest-path|target-dir|lockfile-path)(=|$)' })
    if ($outside.Count) { return & $none "$($outside[0]) names input outside the key" }
    try {
        $base = if ($Bound['Affected']) { if ($Bound['AffectedBase']) { "$($Bound['AffectedBase'])" } else { 'origin/main' } } else { '' }
        $state = Get-PgStateHash -RepoRoot $RepoRoot -Environment $Environment -AffectedBase $base -ToolFacts $ToolFacts
        $lines = [Collections.Generic.List[string]]::new()
        $lines.Add("v1 $Mode")
        foreach ($name in ($Bound.Keys | Sort-Object)) {
            $value = $Bound[$name]
            $text = if ($value -is [switch]) { "$($value.IsPresent)" } else { @($value) -join [char]0x1f }
            $lines.Add("arg:$name=$text")
        }
        foreach ($name in ($Environment.Keys | Sort-Object)) {
            if ($name -in $script:PassKeyEnvPerRun) { continue }
            if ($name -cmatch $script:PassKeyEnvPrefix -or $name -cin $script:PassKeyEnvName) { $lines.Add("env:$name=$($Environment[$name])") }
        }
        $lines.Add("state=$state")
        [PSCustomObject]@{ Key = "PanGloss:${Mode}:$(Get-PgTextHash ($lines -join "`n"))"; State = $state; Reason = '' }
    } catch { & $none "$($_.Exception.Message)" }
}

function Get-PgWriteTimes {
    <#
      .DESCRIPTION
      Write time and size of every tracked or new file, conformance/ and machine/ included. Compared at start and end of a run, so
      an edit that was undone still shows. Never part of the key.
    #>
    param([Parameter(Mandatory)][string]$RepoRoot)
    $times = @{}
    foreach ($root in @($RepoRoot, (Join-Path $RepoRoot 'conformance'), (Join-Path $RepoRoot 'machine'))) {
        if (-not (Test-Path -LiteralPath (Join-Path $root '.git'))) { continue }
        foreach ($rel in Invoke-PgKeyGit $root @('ls-files', '--cached', '--others', '--exclude-standard')) {
            if ($rel -match '__pycache__/') { continue }
            $file = [IO.FileInfo]::new([IO.Path]::Combine($root, $rel))
            $times[$file.FullName] = if ($file.Exists) { "$($file.LastWriteTimeUtc.Ticks):$($file.Length)" } else { 'absent' }
        }
    }
    $times
}

function Get-PgVoidReason {
    <# .DESCRIPTION Why a passed keyed run must not be reused, or '' when the whole claim held for the keyed inputs. #>
    param(
        [string[]]$Skipped = @(),
        [Parameter(Mandatory)][string]$RepoRoot,
        [Parameter(Mandatory)][hashtable]$Environment,
        [string]$State = '',
        [string]$AffectedBase = '',
        [hashtable]$StartTimes = $null,
        $ToolFacts = $null
    )
    if ($Skipped.Count) { return "skipped: $($Skipped -join '; ')" }
    try {
        $now = Get-PgStateHash -RepoRoot $RepoRoot -Environment $Environment -AffectedBase $AffectedBase -ToolFacts $ToolFacts
        if ($now -ne $State) { return 'inputs changed since the key was made' }
        if ($null -eq $StartTimes) { return 'write times were not read at the start' }
        $end = Get-PgWriteTimes -RepoRoot $RepoRoot
        $touched = @(@($StartTimes.Keys) + @($end.Keys) | Where-Object { $StartTimes[$_] -ne $end[$_] } | Select-Object -First 1)
        if ($touched.Count) { return "written during the run: $($touched[0])" }
        ''
    } catch { "cannot recompute the key: $($_.Exception.Message)" }
}

function Set-PgRunVoid {
    <# .DESCRIPTION Creates the file stile named in STILE_RUN_VOID, so this run's pass is never reused. #>
    param([string]$Path = "$env:STILE_RUN_VOID")
    if ($Path) { $null = New-Item -ItemType File -Force -Path $Path }
}

function Set-PgPassComplete {
    <# .DESCRIPTION Writes the marker named by PANGLOSS_PASS_COMPLETE_FILE at the very end of a genuine exit-0 run. #>
    param([string]$Path = "$env:PANGLOSS_PASS_COMPLETE_FILE")
    if ($Path) { [IO.File]::WriteAllText($Path, "complete`n") }
}

function Confirm-PgTargetTrust {
    <#
      .DESCRIPTION
      Cargo judges workspace crates by write time, so a copied or seeded target/ can pass an old binary. True when the
      marker shows this worktree owns the folder; a worktree's own unmarked folder first loses its workspace
      fingerprints, so the next build recompiles those crates.
    #>
    param([Parameter(Mandatory)][string]$TargetDir, [Parameter(Mandatory)][string]$RepoRoot, [Parameter(Mandatory)][AllowEmptyCollection()][string[]]$CrateNames)
    # Cargo runs in rust/, so a relative folder starts there.
    $rustRoot = [IO.Path]::GetFullPath((Join-Path $RepoRoot 'rust'))
    $TargetDir = [IO.Path]::GetFullPath($TargetDir, $rustRoot).TrimEnd('/', '\')
    $marker = Join-Path $TargetDir '.pg-built-here'
    $owner = [IO.Path]::GetFullPath($RepoRoot)
    if ((Test-Path -LiteralPath $marker) -and "$(Get-Content -LiteralPath $marker -TotalCount 1)" -ceq $owner) { return $true }
    $prints = @()
    if (Test-Path -LiteralPath $TargetDir) {
        $profiles = @(Get-ChildItem -LiteralPath $TargetDir -Directory) | ForEach-Object { $_; Get-ChildItem -LiteralPath $_.FullName -Directory }
        $prints = @($profiles | ForEach-Object { Join-Path $_.FullName '.fingerprint' } | Where-Object { Test-Path -LiteralPath $_ })
    }
    if ($prints.Count) {
        if ($TargetDir -cne (Join-Path $rustRoot 'target') -or -not $CrateNames.Count) { return $false }
        $pattern = "^($(($CrateNames | ForEach-Object { [regex]::Escape($_) }) -join '|'))-[0-9a-f]{16}$"
        foreach ($dir in $prints) {
            Get-ChildItem -LiteralPath $dir -Directory | Where-Object { $_.Name -cmatch $pattern } | Remove-Item -Recurse -Force -ErrorAction Stop
        }
    }
    New-Item -ItemType Directory -Force -Path $TargetDir | Out-Null
    Set-Content -LiteralPath $marker -Value $owner -Force
    $true
}

function Get-PgStileReuse {
    <# .DESCRIPTION Whether this stile takes --key and --reuse-pass; an older one refuses unknown flags. #>
    param([scriptblock]$Help = { if (Get-Command stile -ErrorAction SilentlyContinue) { & stile run --help 2>&1 | Out-String } })
    $text = "$(& $Help)"
    $text -match '--key\b' -and $text -match '--reuse-pass\b'
}

function Test-PgRecordedPass {
    <# .DESCRIPTION Routing hint only: stile holds a reusable pass under this key. `stile run` still decides. #>
    param([Parameter(Mandatory)][string]$Key, [scriptblock]$Result = { param($k) & stile result $k --json 2>$null | Out-String })
    try {
        $record = "$(& $Result $Key)" | ConvertFrom-Json
        [bool]($record.reusable -and $record.command_exit_code -eq 0)
    } catch { $false }
}

function Get-PgMachineProblem {
    <# .DESCRIPTION Why machine/ is not the clean checkout of its gitlink, or '' when it is. #>
    param([Parameter(Mandatory)][string]$RepoRoot)
    try {
        $machine = Join-Path $RepoRoot 'machine'
        $pin = "$(Invoke-PgKeyGit $RepoRoot @('rev-parse', 'HEAD:machine'))"
        if (-not (Test-Path -LiteralPath (Join-Path $machine '.git'))) { return 'machine/ is not checked out' }
        if ("$(Invoke-PgKeyGit $machine @('rev-parse', 'HEAD'))" -ne $pin) { return "machine/ is not at its pinned commit $pin" }
        # Ignored edits count too; only the C# build output (bin/, obj/) is let through.
        $edits = @(Invoke-PgKeyGit $machine @('--no-optional-locks', 'status', '--porcelain', '--untracked-files=all', '--ignored', '--ignore-submodules=none') |
                Where-Object { $_ -notmatch '^!! (.*/)?(bin|obj)/' })
        if ($edits.Count) { return "machine/ has local changes: $($edits[0])" }
        Assert-PgBytesMatchIndex -Root $machine
        ''
    } catch { "machine/ cannot be read: $($_.Exception.Message)" }
}
