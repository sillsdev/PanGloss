<#
  .DESCRIPTION
  Generates THIRD_PARTY_NOTICES.md at the repository root from Cargo.lock and the crate sources in
  the local cargo registry. It covers every third-party crate that links into a shipped build:
  pangloss (pg-cli with foma-tools) and pg-ffi on the Windows and Linux release targets, and
  pg-wasm on wasm32-unknown-unknown. Licence texts are copied from each crate's own licence files,
  deduplicated by content. No network access: a missing crate source fails with the fix.

    -Mode Generate  (default) Rewrites THIRD_PARTY_NOTICES.md.
    -Mode Check     Regenerates in memory and exits 1 when the committed file differs.

  Run `cargo fetch --locked` in rust/ first on a fresh machine so every target's sources exist.
  Dot-source this file to reuse the functions (rust/tools/tests/third-party-notices.tests.ps1 does).
#>
[CmdletBinding()]
param(
    [ValidateSet('Generate', 'Check')][string]$Mode = 'Generate',
    [string]$OutputPath = ''
)

$script:ShippedBuilds = @(
    [PSCustomObject]@{ Package = 'pg-cli'; Features = 'foma-tools'; Target = 'x86_64-pc-windows-msvc' }
    [PSCustomObject]@{ Package = 'pg-cli'; Features = 'foma-tools'; Target = 'x86_64-unknown-linux-gnu' }
    [PSCustomObject]@{ Package = 'pg-ffi'; Features = 'foma-tools'; Target = 'x86_64-pc-windows-msvc' }
    [PSCustomObject]@{ Package = 'pg-ffi'; Features = 'foma-tools'; Target = 'x86_64-unknown-linux-gnu' }
    [PSCustomObject]@{ Package = 'pg-wasm'; Features = ''; Target = 'wasm32-unknown-unknown' }
)

function Sort-Ordinal {
    # Culture-free ordering: Sort-Object -CaseSensitive follows the host's ICU or invariant collation.
    param([object[]]$Items, [scriptblock]$Key)
    $list = [System.Collections.Generic.List[object]]::new()
    foreach ($i in $Items) { $list.Add($i) }
    $list.Sort([System.Comparison[object]]{
        param($a, $b)
        $ka = @(& $Key $a); $kb = @(& $Key $b)
        for ($n = 0; $n -lt $ka.Count; $n++) {
            $c = [string]::CompareOrdinal([string]$ka[$n], [string]$kb[$n])
            if ($c -ne 0) { return $c }
        }
        return 0
    })
    return @($list)
}

function ConvertFrom-CargoTreeLine {
    # Returns $null for a line that is not a registry crate (workspace crates print their path).
    param([string]$Line)
    if ($Line -match '\(([A-Za-z]:|/|\\)') { return $null }
    $m = [regex]::Match($Line, '^(?<name>\S+) v(?<version>\S+)(?: \(proc-macro\))?(?: \(\*\))?\|(?<license>.*)$')
    if (-not $m.Success) { return $null }
    return [PSCustomObject]@{ Name = $m.Groups['name'].Value; Version = $m.Groups['version'].Value; License = ($m.Groups['license'].Value -replace '\s*\(\*\)', '').Trim() }
}

function Get-ShippedCrates {
    param([string]$RustDir)
    $found = @{}
    foreach ($b in $script:ShippedBuilds) {
        $cargoArgs = @('--color', 'never', 'tree', '--locked', '--offline', '-e', 'normal', '-p', $b.Package, '--target', $b.Target, '--prefix', 'none', '--format', '{p}|{l}')
        if ($b.Features) { $cargoArgs += @('--features', $b.Features) }
        $out = & cargo @cargoArgs 2>&1
        if ($LASTEXITCODE -ne 0) { throw "cargo tree failed for $($b.Package) on $($b.Target):`n$($out -join "`n")`nRun 'cargo fetch --locked' in rust/ and retry." }
        foreach ($line in $out) {
            $c = ConvertFrom-CargoTreeLine -Line "$line"
            if ($null -eq $c) { continue }
            $found["$($c.Name) $($c.Version)"] = $c
        }
    }
    return Sort-Ordinal -Items @($found.Values) -Key { param($c) $c.Name, $c.Version }
}

function Get-LicenseTexts {
    param([string]$PackageDir)
    $files = @(Get-ChildItem -LiteralPath $PackageDir -File | Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|UNLICENSE|NOTICE)' } | ForEach-Object { $_ })
    $files = Sort-Ordinal -Items $files -Key { param($f) $f.Name }
    foreach ($f in $files) {
        $text = ([System.IO.File]::ReadAllText($f.FullName) -replace "`r`n", "`n").Trim("`n") + "`n"
        [PSCustomObject]@{ File = $f.Name; Text = $text }
    }
}

function New-NoticesText {
    param([string]$RustDir)
    $crates = Get-ShippedCrates -RustDir $RustDir
    $metaJson = & cargo --color never metadata --format-version 1 --locked --offline --manifest-path (Join-Path $RustDir 'Cargo.toml') 2>&1
    if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed:`n$($metaJson -join "`n")" }
    $meta = ($metaJson -join "`n") | ConvertFrom-Json
    $byKey = @{}
    foreach ($p in $meta.packages) { $byKey["$($p.name) $($p.version)"] = $p }

    $nl = "`n"
    $sb = [System.Text.StringBuilder]::new()
    $header = @'
# Third-party notices

PanGloss is distributed under the MIT licence (see `LICENSE`). The released `pangloss`
command-line executable is built from the Rust crates listed below, each under its own licence. The
list also covers the `pg-ffi` native library and the `pg-wasm` WebAssembly module, which are built
from the same source but are not release assets, so anyone redistributing them is covered too. This
file is generated by `rust/tools/third-party-notices.ps1` from `rust/Cargo.lock` and the crates' own
licence files; do not edit it by hand. CI fails when it is stale.

## Source availability (MPL-2.0)

`spellbook` 0.4.2 is licensed under the Mozilla Public Licence 2.0 and is linked into the PanGloss
dictionary-pack checker (`pg-analyzer`) unmodified. Its complete source code is available from
https://github.com/helix-editor/spellbook and from https://crates.io/crates/spellbook/0.4.2. PanGloss
makes no changes to it, so the MPL-2.0 "Covered Software" in a PanGloss binary is exactly that
published source. The MPL-2.0 text is reproduced below; it applies to Spellbook only, not to PanGloss's
own code.

## Bundled data

- Dictionary packs (Hunspell `.dic`/`.aff` data, word lists, n-gram profiles) are supplied by the
  user at run time. No dictionary pack data is built into any PanGloss binary, so no pack licence is
  carried here; a pack's own licence travels with the pack.
- `rust/crates/pg-analyzer/src/unicode-14.bin` holds Unicode 14.0 general-category ranges derived
  from the Unicode Character Database, which is distributed under the Unicode License v3 (the
  `unicode-ident` entry below carries that licence's text).
- `libsqlite3-sys` builds SQLite from source into the `pangloss` binary. SQLite is in the public domain.
- `zstd-sys` builds the Zstandard C library into the `pangloss` binary under its BSD-3-Clause option.

## Crates

Every registry crate reached by a normal (non-dev) dependency edge of `pg-cli --features foma-tools`
and `pg-ffi --features foma-tools` on `x86_64-pc-windows-msvc` and `x86_64-unknown-linux-gnu`, and of
`pg-wasm` on `wasm32-unknown-unknown`. Compile-time-only crates (proc macros) are listed too.

| Crate | Version | Licence expression |
|---|---|---|

'@
    $sb = [System.Text.StringBuilder]::new(($header -replace "`r`n", "`n").TrimEnd("`n") + $nl)

    $groups = @{}
    $missing = @()
    foreach ($c in $crates) {
        $pkg = $byKey["$($c.Name) $($c.Version)"]
        if ($null -eq $pkg) { throw "crate $($c.Name) $($c.Version) is in the shipped tree but not in cargo metadata" }
        $lic = if ($c.License) { $c.License } else { 'see crate' }
        [void]$sb.Append("| $($c.Name) | $($c.Version) | $($lic -replace '\|', '/') |$nl")
        $dir = Split-Path -Parent $pkg.manifest_path
        if (-not (Test-Path -LiteralPath $dir)) { throw "source for $($c.Name) $($c.Version) is not in the cargo registry; run 'cargo fetch --locked' in rust/" }
        $texts = @(Get-LicenseTexts -PackageDir $dir)
        if ($texts.Count -eq 0) { $missing += "$($c.Name) $($c.Version) ($lic)"; continue }
        foreach ($t in $texts) {
            $hash = [System.BitConverter]::ToString([System.Security.Cryptography.SHA256]::HashData([System.Text.Encoding]::UTF8.GetBytes($t.Text))).Replace('-', '').ToLowerInvariant()
            if (-not $groups.ContainsKey($hash)) { $groups[$hash] = [PSCustomObject]@{ Text = $t.Text; Crates = [System.Collections.Generic.List[string]]::new() } }
            $label = "$($c.Name) $($c.Version)"
            if (-not $groups[$hash].Crates.Contains($label)) { $groups[$hash].Crates.Add($label) }
        }
    }

    if ($missing.Count -gt 0) {
        [void]$sb.Append("${nl}These crates ship no licence file in their published source; their licence is the SPDX expression in the table above:${nl}${nl}")
        foreach ($m in $missing) { [void]$sb.Append("- $m$nl") }
    }

    [void]$sb.Append("${nl}## Licence texts${nl}${nl}Each text is the crate's own licence file, grouped when several crates carry identical text.${nl}")
    $ordered = Sort-Ordinal -Items @($groups.Values) -Key { param($g) $g.Crates[0], $g.Text }
    foreach ($g in $ordered) {
        [void]$sb.Append("${nl}### $($g.Crates -join ', ')${nl}${nl}")
        [void]$sb.Append("~~~~text$nl$($g.Text)~~~~$nl")
    }
    return $sb.ToString()
}

function Invoke-ThirdPartyNotices {
    param([string]$Mode, [string]$OutputPath)
    $repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
    if (-not $OutputPath) { $OutputPath = Join-Path $repoRoot 'THIRD_PARTY_NOTICES.md' }
    Push-Location (Join-Path $repoRoot 'rust')
    try { $fresh = New-NoticesText -RustDir (Join-Path $repoRoot 'rust') } finally { Pop-Location }
    if ($Mode -eq 'Generate') {
        [System.IO.File]::WriteAllText($OutputPath, $fresh, [System.Text.UTF8Encoding]::new($false))
        Write-Host "[notices] wrote $OutputPath"
        return 0
    }
    if (-not (Test-Path -LiteralPath $OutputPath)) {
        Write-Host "[notices] $OutputPath is missing; run: pwsh rust/tools/third-party-notices.ps1" -ForegroundColor Red
        return 1
    }
    $committed = [System.IO.File]::ReadAllText($OutputPath) -replace "`r`n", "`n"
    if ($committed -ne $fresh) {
        Write-Host '[notices] THIRD_PARTY_NOTICES.md is stale against Cargo.lock; run: pwsh rust/tools/third-party-notices.ps1' -ForegroundColor Red
        $a = $committed -split "`n"; $b = $fresh -split "`n"
        $shown = 0
        for ($i = 0; $i -lt [Math]::Max($a.Count, $b.Count) -and $shown -lt 20; $i++) {
            $x = if ($i -lt $a.Count) { $a[$i] } else { '<end>' }; $y = if ($i -lt $b.Count) { $b[$i] } else { '<end>' }
            if ($x -cne $y) { Write-Host "[notices] line $($i + 1): committed [$x] generated [$y]"; $shown++ }
        }
        return 1
    }
    Write-Host '[notices] THIRD_PARTY_NOTICES.md is current'
    return 0
}

if ($MyInvocation.InvocationName -ne '.') {
    exit (Invoke-ThirdPartyNotices -Mode $Mode -OutputPath $OutputPath)
}
