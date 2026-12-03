<#
  .DESCRIPTION
  Test-selection soundness guard: fails (exit 1) when a crate's tests or sources name a path inside a crate
  it does not depend on. Selection by crate graph (pg.ps1 -Affected, preland's focused tests, PR path
  filters) re-runs a crate's reverse dependencies when the crate changes, so a read of a dependency's files
  is always re-tested; a read against the graph (pg-parse reading a pg-cli file) is skipped when only the
  owner changes. Move the file to the reader, or to a crate both depend on.

  Paths outside every crate (rust/tools/fixtures, samples, docs, conformance-staging) are not crate reads;
  pg.ps1 -Affected and preland map them in FixtureReaders (_common.ps1; this script checks rust/tools/fixtures).
  Static scan of string literals (include_str!, joins, format! templates) for `<crate>/` as a path segment; a
  path assembled at run time from a bare variable is invisible to it. Runs in the lint job of rust-gates.yml.
#>
[CmdletBinding()]
param([switch]$DefineOnly)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\_common.ps1"

function Test-CommentLine {
    param([string]$Line)
    $t = $Line.TrimStart()
    $t.StartsWith('//') -or $t.StartsWith('/*') -or $t.StartsWith('*')
}

function Get-CrateDataReads {
    <#
      .DESCRIPTION
      Pure given $Packages and a file reader: every string literal in a crate's .rs files that names another crate as a
      path segment (`pg-x/`, `../pg-x`, `..\pg-x\`, `crates/pg-x`), or that is exactly `pg-x` inside a `.join("pg-x")`
      chain in a file that anchors paths on the crate or repo root (CARGO_MANIFEST_DIR, "crates", join(".."), repo_root). Backslashes are read as separators; a bare `"pg-x"` elsewhere (a crate-name list) is not a read.
    #>
    param([Parameter(Mandatory)]$Packages, [Parameter(Mandatory)][scriptblock]$ListFiles, [Parameter(Mandatory)][scriptblock]$ReadLines)
    foreach ($pkg in $Packages) {
        $others = @($Packages | Where-Object { $_.Name -ne $pkg.Name })
        foreach ($file in @(& $ListFiles $pkg)) {
            $n = 0
            $fileLines = @(& $ReadLines $file)
            $anchored = ($fileLines -join "`n") -match 'CARGO_MANIFEST_DIR|"crates"|\.join\(\s*"\.\."\s*\)|repo_root|workspace_root'
            foreach ($line in $fileLines) {
                $n++
                if (Test-CommentLine $line) { continue }
                foreach ($lit in [regex]::Matches($line, '"((?:[^"\\]|\\.)*)"')) {
                    $raw = $lit.Groups[1].Value
                    $text = $raw.Replace('\\', '/').Replace('\', '/')
                    foreach ($o in $others) {
                        $name = [regex]::Escape($o.Name)
                        $segment = $text.Contains('/') -and ($text -match "(^|/)$name(/|`$)")
                        $joined = $line -match "\.join\(\s*`"$name`"\s*\)"
                        if ($segment -or ($anchored -and $joined -and $text -eq $o.Name)) {
                            [PSCustomObject]@{ Reader = $pkg.Name; Owner = $o.Name; File = $file; Line = $n; Literal = $raw }
                        }
                    }
                }
            }
        }
    }
}

function Test-FixturesDirRead {
    <# .DESCRIPTION True when source text names rust/tools/fixtures as one literal (either separator, with or without a trailing slash) or as .join("tools").join("fixtures"). #>
    param([string]$Text)
    $flat = $Text.Replace('\\', '/').Replace('\', '/')
    ($flat -match 'tools/fixtures') -or ($flat -match 'join\(\s*"tools"\s*\)\s*\.join\(\s*"fixtures"')
}

function Get-AgainstGraphReads {
    <# .DESCRIPTION Reads whose reader does not depend on the owner, so a change to the owner never selects the reader. #>
    param([Parameter(Mandatory)]$Packages, [Parameter(Mandatory)]$Reads)
    $closures = @{}
    foreach ($r in $Reads) {
        if (-not $closures.ContainsKey($r.Owner)) {
            $closures[$r.Owner] = (Get-AffectedScope -ChangedPaths @("rust/crates/$($r.Owner)/x") -Packages $Packages).Closure
        }
        if ($closures[$r.Owner] -notcontains $r.Reader) { $r }
    }
}


if ($DefineOnly) { return }
$rust = (Resolve-Path "$PSScriptRoot\..").Path
$repo = (Resolve-Path "$rust\..").Path
$packages = @(Get-WorkspacePackages -RustRoot $rust -RepoRoot $repo)
$list = {
    param($p)
    @(Get-ChildItem -LiteralPath (Join-Path $repo $p.Dir) -Recurse -Filter '*.rs' -File |
        Where-Object { $_.FullName -notmatch '[\\/]target[\\/]' } | ForEach-Object { $_.FullName })
}
$reads = @(Get-CrateDataReads -Packages $packages -ListFiles $list -ReadLines { param($f) [IO.File]::ReadAllLines($f) })
if ($reads.Count -lt 20) { Write-Error "test-data-ownership: the scan found only $($reads.Count) cross-crate reads; it is broken"; exit 2 }
$bad = @(Get-AgainstGraphReads -Packages $packages -Reads $reads)
if ($bad.Count -gt 0) {
    Write-Host "test-data-ownership: $($bad.Count) read(s) of a crate the reader does not depend on; crate-graph selection skips the reader when the owner changes. Move the data to the reader or to a crate both depend on:"
    foreach ($b in $bad) { Write-Host "  $($b.File.Substring($repo.Length + 1)):$($b.Line) $($b.Reader) reads $($b.Owner): $($b.Literal)" }
    exit 1
}

$entry = [regex]::Match((Get-Content -Raw (Join-Path $PSScriptRoot '_common.ps1')), "'rust/tools/fixtures/'\s*=\s*@\(([^)]*)\)").Groups[1].Value
$mapped = @([regex]::Matches($entry, "'([^']+)'") | ForEach-Object { $_.Groups[1].Value })
$fixtureReaders = @(Get-ChildItem -Path (Join-Path $rust 'crates') -Recurse -Filter '*.rs' -File |
    Where-Object { $_.FullName -notmatch '[\\/]target[\\/]' -and (Test-FixturesDirRead -Text ([IO.File]::ReadAllText($_.FullName))) } |
    ForEach-Object { ($_.FullName.Substring((Join-Path $rust 'crates').Length).TrimStart('\', '/') -split '[\\/]')[0] } | Sort-Object -Unique)
$unmapped = @($fixtureReaders | Where-Object { $mapped -notcontains $_ })
if ($fixtureReaders.Count -eq 0) { Write-Error 'test-data-ownership: found no reader of rust/tools/fixtures; the scan is broken'; exit 2 }
if ($unmapped.Count -gt 0) {
    Write-Host "test-data-ownership: $($unmapped -join ', ') read rust/tools/fixtures but FixtureReaders in rust/tools/_common.ps1 omits them, so preland and pg.ps1 -Affected skip them when a fixture changes"
    exit 1
}
Write-Host "test-data-ownership: $($reads.Count) cross-crate reads, all of dependencies; $($fixtureReaders.Count) rust/tools/fixtures readers, all mapped"
