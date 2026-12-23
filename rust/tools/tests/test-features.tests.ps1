# A `-p` selection resolves the full test build's features, or Cargo builds crates twice (#1594); `cargo tree` shows it.
. "$PSScriptRoot\_test-harness.ps1"

$rustRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$manifest = Join-Path $rustRoot 'Cargo.toml'
$holder = 'pg-test-features'
# Both hosts that build tests: a target-only dependency such as windows-sys differs on one and not the other.
$targets = @('x86_64-unknown-linux-gnu', 'x86_64-pc-windows-msvc')

# 'name vX (path)' -> its feature sets (host and target can differ), for one package or ('') the default members.
function Get-SelectionFeatures {
    param([Parameter(Mandatory)][string]$Target, [string]$Package = '')
    $cargoArgs = @('tree', '--color', 'never', '--locked', '--manifest-path', $manifest, '--target', $Target, '-e', 'normal,build,dev', '--prefix', 'none', '-f', '{p}|{f}')
    if ($Package) { $cargoArgs += @('-p', $Package) }
    $lines = @(& cargo @cargoArgs 2>&1)
    if ($LASTEXITCODE -ne 0) { throw "cargo $($cargoArgs -join ' ') failed with exit $($LASTEXITCODE):`n$($lines -join "`n")" }
    $map = @{}
    foreach ($line in @($lines | Where-Object { $_ -is [string] })) {
        $name, $features = ($line -replace ' \(\*\)$', '') -split '\|', 2
        if ($null -eq $features) { continue }
        if (-not $map.ContainsKey($name)) { $map[$name] = [System.Collections.Generic.HashSet[string]]::new() }
        [void]$map[$name].Add($features)
    }
    $map
}

# One line per crate that the selection would build differently from the full build.
function Get-FeatureDifference {
    param([Parameter(Mandatory)][hashtable]$Full, [Parameter(Mandatory)][hashtable]$Selection)
    foreach ($name in @($Selection.Keys | Sort-Object)) {
        if (-not $Full.ContainsKey($name)) { continue }
        foreach ($set in $Selection[$name]) {
            if ($Full[$name].Contains($set)) { continue }
            $have = @($set -split ',' | Where-Object { $_ })
            $want = @(@($Full[$name])[0] -split ',' | Where-Object { $_ })
            $missing = @($want | Where-Object { $have -notcontains $_ }) -join ','
            $extra = @($have | Where-Object { $want -notcontains $_ }) -join ','
            "$(($name -split ' ')[0..1] -join ' '): the full build has feature(s) [$missing] that this selection lacks, and this selection adds [$extra]"
        }
    }
}

$metadata = & cargo metadata --no-deps --locked --format-version 1 --manifest-path $manifest 2>$null | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
$members = @($metadata.packages | Where-Object name -ne $holder | Sort-Object name)

Test-Case 'the comparison names a crate and feature that differ' {
    $full = @{ 'serde v1 (x)' = [System.Collections.Generic.HashSet[string]]@('alloc,std') }
    $selection = @{ 'serde v1 (x)' = [System.Collections.Generic.HashSet[string]]@('std') }
    $found = @(Get-FeatureDifference -Full $full -Selection $selection)
    Assert-Equal 1 $found.Count
    Assert-True ($found[0] -match 'serde v1:.*\[alloc\]') $found[0]
}

Test-Case "every workspace crate takes $holder under [dev-dependencies]" {
    $lacking = @($members | Where-Object { -not @($_.dependencies | Where-Object { $_.name -eq $holder -and $_.kind -eq 'dev' -and -not $_.target }) })
    $lines = @($lacking | ForEach-Object {
            "$([IO.Path]::GetRelativePath($rustRoot, $_.manifest_path)): add under [dev-dependencies] the line: $holder.workspace = true"
        })
    Assert-Equal 0 $lines.Count ("`n  " + ($lines -join "`n  "))
}

Test-Case 'every -p selection resolves the features of the full test build' {
    $problems = @(foreach ($target in $targets) {
            $full = Get-SelectionFeatures -Target $target
            Assert-True ($full.Count -gt $members.Count) "cargo tree listed the full build for $target"
            foreach ($member in $members) {
                foreach ($line in @(Get-FeatureDifference -Full $full -Selection (Get-SelectionFeatures -Target $target -Package $member.name))) {
                    "on $($target): -p $($member.name) rebuilds $line"
                }
            }
        })
    Assert-Equal 0 $problems.Count ("`n  " + ($problems -join "`n  ") + "`nState the feature in that crate's [dev-dependencies] (a third-party one in crates/$holder/Cargo.toml).")
}

Write-TestSummary
