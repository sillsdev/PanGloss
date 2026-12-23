<#
  .DESCRIPTION
  Covers: the repository text and dependency guards (rust/crates/pg-repo-guards) run in CI and in pg.ps1 -Mode check,
  and every guard file is one of them.
#>
. "$PSScriptRoot\_test-harness.ps1"

$rust = (Resolve-Path "$PSScriptRoot\..\..").Path
$guards = Join-Path $rust 'crates/pg-repo-guards'

Test-Case 'CI and -Mode check both run the whole source-guard target' {
    $manifest = Get-Content -Raw (Join-Path $guards 'Cargo.toml')
    $workspace = Get-Content -Raw (Join-Path $rust 'Cargo.toml')
    Assert-True ($workspace -match '(?s)default-members\s*=\s*\[[^\]]*"crates/pg-repo-guards"') 'CI runs the default members, so the guard crate must be one'
    Assert-True ($manifest -match '(?s)\[\[test\]\]\s*name = "source_guards"\s*path = "tests/harnesses/source_guards.rs"\s*(?=\[|$)') 'CI must discover an unconditional source_guards target'
    $pg = Get-Content -Raw (Join-Path $rust 'tools/pg.ps1')
    Assert-True ($pg -match "\`$guardArgs = .*Get-CargoTestInvocation -Mode test [^\r\n]*-Package 'pg-repo-guards'\)\.CargoArgs") 'check runs the guard package unfiltered'
    Assert-True ($pg -match "if \(\`$Mode -eq 'check' -and \`$code -eq 0\) \{") 'after every check that passed, warm and narrowed ones included'
}

Test-Case 'every guard file is registered in the harness' {
    $harness = Get-Content -Raw (Join-Path $guards 'tests/harnesses/source_guards.rs')
    $registered = @([regex]::Matches($harness, '#\[path = "\.\./([^"/]+\.rs)"\]\s*mod \w+;') | ForEach-Object { $_.Groups[1].Value })
    $onDisk = @(Get-ChildItem -LiteralPath (Join-Path $guards 'tests') -Filter '*.rs' -File | ForEach-Object Name)
    Assert-True ($registered.Count -ge 5) 'the source and dependency guards are there'
    Assert-Equal (($onDisk | Sort-Object) -join ',') (($registered | Sort-Object) -join ',')
}

Write-TestSummary
