<#
  .DESCRIPTION
  preland's reading of pg-service's test-file rule matches build.rs's, and wasm-size skips only a diff made of test files.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\preland.ps1"

Test-Case 'the rule matches the cases the Rust side reads' {
    $cases = @(Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\fixtures\engine-test-file-cases.txt') | Where-Object { $_ -and $_ -notmatch '^#' })
    Assert-True ($cases.Count -gt 10) 'the case file was read'
    foreach ($case in $cases) {
        $kind, $path = $case -split ' ', 2
        Assert-Equal ($kind -eq 'test') (Test-EngineTestFile -Path $path) $path
    }
}

Test-Case 'wasm-size skips a diff of test files only' {
    $gate = Get-PrelandWasmSizeGate -ChangedPaths @('rust/crates/pg-cascade/src/screen/tests.rs', 'rust/crates/pg-rules/tests/a.rs', 'docs/notes.md')
    Assert-False $gate.Run $gate.Reason
}

Test-Case 'wasm-size runs when any changed file in its closure is not a test file, or when forced' {
    foreach ($path in 'rust/crates/pg-cascade/src/screen.rs', 'rust/crates/pg-service/src/screen/tests_magg.rs', 'rust/crates/pg-rules/src/lib.rs', 'rust/crates/pg-rules/Cargo.toml', 'rust/tools/wasm-package.sh', 'rust/Cargo.lock') {
        $changed = @('rust/crates/pg-cascade/src/screen/tests.rs', $path)
        Assert-True (Get-PrelandWasmSizeGate -ChangedPaths $changed).Run "$path must run wasm-size"
    }
    Assert-True (Get-PrelandWasmSizeGate -ChangedPaths @('rust/crates/pg-rules/src/tests.rs') -ForceReason 'forced by -All').Run
}

Test-Case 'wasm-size skips a .rs file under tests/ and runs on a data file there, which its smoke scripts read' {
    Assert-False (Get-PrelandWasmSizeGate -ChangedPaths @('rust/crates/pg-parse/tests/a.rs')).Run
    Assert-True (Get-PrelandWasmSizeGate -ChangedPaths @('rust/crates/pg-parse/tests/data/trace-family.xml')).Run
}

Test-Case 'without the rule file nothing counts as a test file' {
    Assert-False (Test-EngineTestFile -Path 'rust/crates/pg-rules/src/tests.rs' -RulesPath (Join-Path $PSScriptRoot 'no-such-rules.txt'))
}

Write-TestSummary
