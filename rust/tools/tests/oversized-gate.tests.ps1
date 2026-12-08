<#
  .DESCRIPTION
  Covers: rust/tools/oversized-gate.ps1, the #975 line-count ratchet. Each case builds a small fixture
  repository and runs the real gate against it; the last case runs it on this checkout.
#>
. "$PSScriptRoot\_test-harness.ps1"

$gate = Join-Path $PSScriptRoot '..\oversized-gate.ps1'

function New-Fixture {
    param([hashtable]$Files, [string]$List)
    $dir = New-TestTempDir -Prefix 'oversized'
    foreach ($name in $Files.Keys) {
        $full = Join-Path $dir $name
        New-Item -ItemType Directory -Force -Path (Split-Path $full) | Out-Null
        [System.IO.File]::WriteAllText($full, ("x`n" * $Files[$name]))
    }
    & git -C $dir init -q
    & git -C $dir add -A
    $listPath = Join-Path $dir 'list.txt'
    [System.IO.File]::WriteAllText($listPath, $List)
    return [PSCustomObject]@{ Root = $dir; List = $listPath }
}

function Invoke-Gate($fx) {
    $out = & pwsh -NoProfile -File $gate -RepoRoot $fx.Root -ListPath $fx.List 2>&1 | Out-String
    return [PSCustomObject]@{ Exit = $LASTEXITCODE; Out = $out }
}

Test-Case 'passes when nothing is oversized and the list is empty' {
    $r = Invoke-Gate (New-Fixture @{ 'rust/crates/a/src/lib.rs' = 10 } "# none`n")
    Assert-Equal 0 $r.Exit $r.Out
}

Test-Case 'passes a listed product file at exactly its recorded count' {
    $r = Invoke-Gate (New-Fixture @{ 'rust/crates/a/src/big.rs' = 1600 } "rust/crates/a/src/big.rs`t1600`n")
    Assert-Equal 0 $r.Exit $r.Out
}

Test-Case 'a product file at exactly the limit is not oversized' {
    $r = Invoke-Gate (New-Fixture @{ 'rust/crates/a/src/edge.rs' = 1500 } '')
    Assert-Equal 0 $r.Exit $r.Out
}

Test-Case 'refuses an unlisted product file over 1500 lines and names file, count, limit and fix' {
    $r = Invoke-Gate (New-Fixture @{ 'rust/crates/a/src/big.rs' = 1501 } '')
    Assert-Equal 1 $r.Exit
    Assert-True ($r.Out.Contains('rust/crates/a/src/big.rs')) "missing 'rust/crates/a/src/big.rs' in: $($r.Out)"
    Assert-True ($r.Out.Contains('1501 lines')) "missing '1501 lines' in: $($r.Out)"
    Assert-True ($r.Out.Contains('1500 limit')) "missing '1500 limit' in: $($r.Out)"
    Assert-True ($r.Out.Contains('split it by concept (#975)')) "missing 'split it by concept (#975)' in: $($r.Out)"
}

Test-Case 'a test file may run to 3000 lines but an unlisted one over that is refused' {
    $ok = Invoke-Gate (New-Fixture @{ 'rust/crates/a/tests/t.rs' = 2999 } '')
    Assert-Equal 0 $ok.Exit $ok.Out
    $bad = Invoke-Gate (New-Fixture @{ 'rust/crates/a/tests/t.rs' = 3001 } '')
    Assert-Equal 1 $bad.Exit
    Assert-True ($bad.Out.Contains('3000 limit')) "missing '3000 limit' in: $($bad.Out)"
}

Test-Case 'src/tests.rs counts as a test file' {
    $r = Invoke-Gate (New-Fixture @{ 'rust/crates/a/src/tests.rs' = 2000 } '')
    Assert-Equal 0 $r.Exit $r.Out
}

Test-Case 'refuses a listed file that grew' {
    $r = Invoke-Gate (New-Fixture @{ 'rust/crates/a/src/big.rs' = 1700 } "rust/crates/a/src/big.rs`t1600`n")
    Assert-Equal 1 $r.Exit
    Assert-True ($r.Out.Contains('grew to 1700')) "missing 'grew to 1700' in: $($r.Out)"
    Assert-True ($r.Out.Contains('recorded 1600')) "missing 'recorded 1600' in: $($r.Out)"
}

Test-Case 'refuses a listed file that shrank and says to lower the recorded count' {
    $r = Invoke-Gate (New-Fixture @{ 'rust/crates/a/src/big.rs' = 1550 } "rust/crates/a/src/big.rs`t1600`n")
    Assert-Equal 1 $r.Exit
    Assert-True ($r.Out.Contains('lower the recorded count to 1550')) "missing 'lower the recorded count to 1550' in: $($r.Out)"
}

Test-Case 'refuses a listed file that is no longer oversized and says to remove the line' {
    $r = Invoke-Gate (New-Fixture @{ 'rust/crates/a/src/big.rs' = 1400 } "rust/crates/a/src/big.rs`t1600`n")
    Assert-Equal 1 $r.Exit
    Assert-True ($r.Out.Contains('remove its line')) "missing 'remove its line' in: $($r.Out)"
}

Test-Case 'refuses a listed file that was deleted' {
    $r = Invoke-Gate (New-Fixture @{ 'rust/crates/a/src/lib.rs' = 5 } "rust/crates/a/src/gone.rs`t1600`n")
    Assert-Equal 1 $r.Exit
    Assert-True ($r.Out.Contains('does not exist')) "missing 'does not exist' in: $($r.Out)"
}

Test-Case 'refuses a malformed allowlist line' {
    $r = Invoke-Gate (New-Fixture @{ 'rust/crates/a/src/lib.rs' = 5 } "rust/crates/a/src/lib.rs 1600`n")
    Assert-Equal 1 $r.Exit
    Assert-True ($r.Out.Contains('malformed')) "missing 'malformed' in: $($r.Out)"
}

Test-Case 'ignores an untracked file and an ignored target directory' {
    $fx = New-Fixture @{ 'rust/crates/a/src/lib.rs' = 5 } ''
    [System.IO.File]::WriteAllText((Join-Path $fx.Root 'rust/crates/a/src/scratch.rs'), ("x`n" * 5000))
    New-Item -ItemType Directory -Force -Path (Join-Path $fx.Root 'rust/target/debug') | Out-Null
    [System.IO.File]::WriteAllText((Join-Path $fx.Root 'rust/target/debug/gen.rs'), ("x`n" * 5000))
    $r = Invoke-Gate $fx
    Assert-Equal 0 $r.Exit $r.Out
}

Test-Case 'this checkout passes against rust/tools/oversized-files.txt' {
    $out = & pwsh -NoProfile -File $gate 2>&1 | Out-String
    Assert-Equal 0 $LASTEXITCODE $out
}

Write-TestSummary
