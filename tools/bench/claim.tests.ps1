# Self-test of the speed-up claim rule (claim.ps1). Run: pwsh -NoProfile -File tools/bench/claim.tests.ps1
. (Join-Path $PSScriptRoot '..\..\rust\tools\tests\_test-harness.ps1')
. (Join-Path $PSScriptRoot 'claim.ps1')

function Stopped([hashtable]$over) {
    $r = @{ row = 'comparator'; cpus = 8; words_attempted = 8; words_finished = 0; words_total = 100; stopped_at_limit = $true; hit_memory_cap = $false; exit_code = 0; final = $false; parse_ms = 600000 }
    foreach ($k in $over.Keys) { $r[$k] = $over[$k] }; [pscustomobject]$r
}
function Finished([hashtable]$over) {
    $r = @{ words_attempted = 100; words_finished = 100; stopped_at_limit = $false; final = $true }
    foreach ($k in $over.Keys) { $r[$k] = $over[$k] }; Stopped $r
}
function Po([hashtable]$over) {
    $r = @{ row = 'parse-only'; cpus = 8; words_total = 8; words_attempted = 8; words_finished = 8; words_errored = 0; words_gave_up = 0; exit_code = 0; final = $true
            stopped_at_limit = $false; hit_memory_cap = $false; parse_ms = 80; runs = 5; parse_spread = 0.1 }
    foreach ($k in $over.Keys) { $r[$k] = $over[$k] }; [pscustomobject]$r
}

Test-Case 'the figure is C# elapsed parse time over PanGloss''s, floored to two figures, "at least" only where C# stopped' {
    $c = Get-SpeedFigure (Stopped @{}) (Po @{})
    Assert-True $c.Claim; Assert-True $c.AtLeast; Assert-Equal 7500 $c.Factor
    Assert-Equal 7.3 (Get-SpeedFigure (Stopped @{ parse_ms = 590 }) (Po @{})).Factor
    $c = Get-SpeedFigure (Finished @{ parse_ms = 5919 }) (Po @{ words_total = 100; words_attempted = 100; words_finished = 100 })
    Assert-True $c.Claim; Assert-False $c.AtLeast; Assert-Equal 73 $c.Factor
    Assert-True (Get-SpeedFigure (Stopped @{ stopped_at_limit = $false; hit_memory_cap = $true }) (Po @{})).AtLeast
    # The same rows as update-numbers reads them back from results.csv: every value is text.
    $text = { param($o) $h = @{}; foreach ($p in $o.PSObject.Properties) { $h[$p.Name] = "$($p.Value)" }; [pscustomobject]$h }
    Assert-Equal 7500 (Get-SpeedFigure (& $text (Stopped @{})) (& $text (Po @{}))).Factor
}
Test-Case 'words with undefined letters may be skipped; a word given up or errored refuses' {
    Assert-True (Get-SpeedFigure (Stopped @{ words_finished = 8 }) (Po @{ words_finished = 6 })).Claim
    foreach ($o in @{ words_gave_up = 1 }, @{ words_errored = 1 }) {
        $c = Get-SpeedFigure (Stopped @{}) (Po $o)
        Assert-False $c.Claim; Assert-True ($c.Reason -match 'gave up')
    }
}
Test-Case 'five runs within 30%, or one run over a minute' {
    Assert-True (Get-SpeedFigure (Stopped @{}) (Po @{ parse_spread = 0.3 })).Claim
    Assert-False (Get-SpeedFigure (Stopped @{}) (Po @{ parse_spread = 0.301 })).Claim
    Assert-False (Get-SpeedFigure (Stopped @{}) (Po @{ parse_spread = '' })).Claim
    Assert-False (Get-SpeedFigure (Stopped @{}) (Po @{ runs = 1 })).Claim
    Assert-True (Get-SpeedFigure (Stopped @{}) (Po @{ runs = 1; parse_ms = 61000; parse_spread = 0 })).Claim
}
Test-Case 'no claim when a run failed, did less, ran on other cores, or has no time' {
    Assert-False (Get-SpeedFigure $null (Po @{})).Claim
    Assert-False (Get-SpeedFigure (Stopped @{}) $null).Claim
    foreach ($o in @{ words_attempted = 7 }, @{ words_total = 9 }, @{ stopped_at_limit = $true }, @{ exit_code = 1 }, @{ final = $false },
        @{ hit_memory_cap = $true }, @{ parse_ms = '' }, @{ parse_ms = 700000 }, @{ cpus = 1 }) {
        Assert-False (Get-SpeedFigure (Stopped @{}) (Po $o)).Claim "claimed with $($o.Keys -join ',')"
    }
    Assert-False (Get-SpeedFigure (Stopped @{ parse_ms = '' }) (Po @{})).Claim
    $c = Get-SpeedFigure (Stopped @{ refused = 'other words' }) (Po @{})
    Assert-False $c.Claim; Assert-Equal 'other words' $c.Reason
    Assert-False (Get-SpeedFigure (Finished @{ exit_code = 134; final = $false }) (Po @{ words_total = 100; words_attempted = 100; words_finished = 100 })).Claim
}
Test-Case 'times show two figures, factors thousands separators' {
    Assert-Equal '0.0043 s' (Format-Time 4.3); Assert-Equal '0.12 s' (Format-Time '120'); Assert-Equal '4.8 s' (Format-Time 4800)
    Assert-Equal '14 s' (Format-Time 14060); Assert-Equal '4,800 s' (Format-Time 4800000); Assert-Equal '-' (Format-Time '')
    Assert-Equal '120,000×' (Format-Factor 120000); Assert-Equal '7.3×' (Format-Factor 7.3)
}
Write-TestSummary
