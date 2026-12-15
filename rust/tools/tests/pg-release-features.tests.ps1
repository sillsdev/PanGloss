<#
  .DESCRIPTION
  Covers: pg.ps1 -ReleaseFeatures, the switch that builds pg-cli with release.yml's `--features foma-tools` so the exe lists `screen`
  (instruction-compare -Command screen refuses an exe without it, #1184). Only the refusals are exercised: they exit before any cargo run.
#>
. "$PSScriptRoot\_test-harness.ps1"

$pg = Join-Path $PSScriptRoot '..\pg.ps1'

Test-Case '-ReleaseFeatures is refused outside -Mode build -Package pg-cli, naming why, before cargo starts' {
    foreach ($a in @(@('-Mode', 'check'), @('-Mode', 'build'), @('-Mode', 'build', '-Package', 'pg-core'))) {
        $out = (& pwsh -NoProfile -File $pg @a -ReleaseFeatures 2>&1) -join "`n"
        Assert-Equal 2 $LASTEXITCODE "exit code for $($a -join ' ')"
        Assert-True ($out -match '-ReleaseFeatures applies to -Mode build -Package pg-cli only') "message for $($a -join ' '): $out"
    }
}

Test-Case 'pg.ps1 documents -ReleaseFeatures and adds foma-tools to the cargo build line' {
    $src = Get-Content -Raw -LiteralPath $pg
    Assert-True ($src -match "if \(\`$ReleaseFeatures\) \{ \`$cargoArgs \+= @\('--features', 'foma-tools'\) \}") 'the build line must add --features foma-tools'
    Assert-True ($src -match '-ReleaseFeatures \(with -Package pg-cli\) adds --features foma-tools') 'the help must describe it'
}

Write-TestSummary
