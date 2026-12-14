# Self-test of the speed-up rule in claim.ps1. Run: pwsh -NoProfile -File tools/bench/claim.tests.ps1
# (rust/tools/pg.ps1 -Mode check is cargo clippy and does not run tool tests; CI runs rust/tools/tests/*.tests.ps1 only.)
. (Join-Path $PSScriptRoot '..\..\rust\tools\tests\_test-harness.ps1')
. (Join-Path $PSScriptRoot 'claim.ps1')

function Row([hashtable]$over) {
    $r = @{ parse_ms = 10000; exit_code = 0; final = $true; words_total = 100; words_attempted = 100; words_finished = 100
            words_errored = 0; stopped_at_limit = $false; hit_memory_cap = $false }
    foreach ($k in $over.Keys) { $r[$k] = $over[$k] }
    $r
}

Test-Case 'a good pair, both finished all words: exact figure' {
    $c = Get-SpeedClaim (Row @{}) (Row @{ parse_ms = 2000 }) $null
    Assert-True $c.Claim; Assert-Equal 'exact' $c.Kind; Assert-Equal 5 $c.Factor
}
Test-Case 'a good pair, comparator stopped at the limit: at-least figure from the matched row' {
    $cmp = Row @{ stopped_at_limit = $true; words_attempted = 60; words_finished = 55 }
    $all = Row @{ parse_ms = 1000 }
    $matched = Row @{ parse_ms = 3000; words_total = 60; words_attempted = 60; words_finished = 60 }
    $c = Get-SpeedClaim $cmp $all $matched
    Assert-True $c.Claim; Assert-Equal 'at-least' $c.Kind; Assert-Equal 3.3 $c.Factor
}
Test-Case 'a failed grammar load (exit 2, no result): no claim' {
    $c = Get-SpeedClaim (Row @{ exit_code = 2; final = $false; words_attempted = ''; words_finished = ''; parse_ms = 3000 }) (Row @{ parse_ms = 2000 }) $null
    Assert-False $c.Claim; Assert-True ($c.Reason -match 'exited 2')
}
Test-Case 'a comparator crash (exit 134, non-final snapshot): no claim' {
    $c = Get-SpeedClaim (Row @{ exit_code = 134; final = $false }) (Row @{ parse_ms = 2000 }) $null
    Assert-False $c.Claim
}
Test-Case 'a comparator that errored on words: no claim' {
    $c = Get-SpeedClaim (Row @{ words_errored = 3; words_finished = 97 }) (Row @{ parse_ms = 2000 }) $null
    Assert-False $c.Claim; Assert-True ($c.Reason -match 'errored')
}
Test-Case 'PanGloss killed at the limit on all words: no claim' {
    $c = Get-SpeedClaim (Row @{}) (Row @{ exit_code = -1; final = $false; stopped_at_limit = $true; words_attempted = 0; words_finished = 0 }) $null
    Assert-False $c.Claim; Assert-True ($c.Reason -match 'PanGloss')
}
Test-Case 'PanGloss finished fewer words than it attempted: no claim' {
    $c = Get-SpeedClaim (Row @{}) (Row @{ parse_ms = 2000; words_finished = 90 }) $null
    Assert-False $c.Claim
}
Test-Case 'a PanGloss cap hit: no claim' {
    $c = Get-SpeedClaim (Row @{}) (Row @{ hit_memory_cap = $true; exit_code = 137; final = $false }) $null
    Assert-False $c.Claim; Assert-True ($c.Reason -match 'cap')
}
Test-Case 'a comparator cap hit: no claim, even with a clean matched row' {
    $cmp = Row @{ hit_memory_cap = $true; exit_code = 3; stopped_at_limit = $false; words_attempted = 60; words_finished = 40 }
    $matched = Row @{ parse_ms = 500; words_total = 60; words_attempted = 60; words_finished = 60 }
    $c = Get-SpeedClaim $cmp (Row @{}) $matched
    Assert-False $c.Claim; Assert-True ($c.Reason -match 'cap')
}
Test-Case 'a matched row on a different word set: no claim' {
    $cmp = Row @{ stopped_at_limit = $true; words_attempted = 60; words_finished = 55 }
    $matched = Row @{ parse_ms = 3000; words_total = 100; words_attempted = 100; words_finished = 100 }
    $c = Get-SpeedClaim $cmp (Row @{}) $matched
    Assert-False $c.Claim; Assert-True ($c.Reason -match 'word set')
}
Test-Case 'a comparator stopped at the limit with no matched row: no claim' {
    $c = Get-SpeedClaim (Row @{ stopped_at_limit = $true; words_attempted = 60; words_finished = 55 }) (Row @{}) $null
    Assert-False $c.Claim
}
Test-Case 'the figure is parse time, not wall time' {
    $c = Get-SpeedClaim (Row @{ wall_ms = 90000; parse_ms = 8000 }) (Row @{ wall_ms = 3000; parse_ms = 2000 }) $null
    Assert-True $c.Claim; Assert-Equal 4 $c.Factor
}
Test-Case 'a row with a wall time but no parse time: no claim' {
    $c = Get-SpeedClaim (Row @{}) (Row @{ wall_ms = 2000; parse_ms = '' }) $null
    Assert-False $c.Claim; Assert-True ($c.Reason -match 'no parse time')
}
Test-Case 'PanGloss parse under 100 ms (0 when load is not below wall): no claim' {
    foreach ($ms in 99, 0) {
        $c = Get-SpeedClaim (Row @{}) (Row @{ parse_ms = $ms }) $null
        Assert-False $c.Claim; Assert-True ($c.Reason -match 'PanGloss parse under 100 ms')
    }
}
Test-Case 'a comparator parse under 100 ms: no claim' {
    $c = Get-SpeedClaim (Row @{ parse_ms = 40 }) (Row @{ parse_ms = 2000 }) $null
    Assert-False $c.Claim; Assert-True ($c.Reason -match 'comparator parse under 100 ms')
}
Test-Case 'an XampleProjector that reports no load time: no claim, and says to rebuild' {
    $c = Get-SpeedClaim (Row @{ engine = 'XAmple'; parse_ms = '' }) (Row @{ parse_ms = 2000 }) $null
    Assert-False $c.Claim; Assert-True ($c.Reason -match 'rebuild XampleProjector: no load time')
}
Write-TestSummary
