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
    $r = @{ row = 'parse-only'; cpus = 8; words_total = 8; words_attempted = 800; words_finished = 800; exit_code = 0; final = $true
            stopped_at_limit = $false; hit_memory_cap = $false; cpu_ms = 40; work_share_ms = 42; comparator_cpu_ms = 4800000 }
    foreach ($k in $over.Keys) { $r[$k] = $over[$k] }; [pscustomobject]$r
}

Test-Case 'C# processor time: cores x wall where it stopped with words left' {
    Assert-Equal 4800000 (Get-ComparatorCpuMs (Stopped @{}) @())
    Assert-Equal 4800000 (Get-ComparatorCpuMs (Stopped @{ stopped_at_limit = $false; hit_memory_cap = $true }) @())
}
Test-Case 'C# processor time: the sum of the per-word times where no word was left' {
    Assert-Equal 60 (Get-ComparatorCpuMs (Finished @{ words_attempted = 3; words_total = 3 }) @(10, 20, 30))
    # Stopped, but every word had been taken: not every core was busy to the end.
    Assert-Equal 60 (Get-ComparatorCpuMs (Stopped @{ words_attempted = 3; words_total = 3 }) @(10, 20, 30))
    Assert-True ($null -eq (Get-ComparatorCpuMs (Finished @{}) @(1, 2)))
    Assert-True ($null -eq (Get-ComparatorCpuMs (Finished @{}) $null))
}
Test-Case 'the figure is C# processor time over PanGloss processor time, floored to two figures' {
    $c = Get-SpeedFigure (Stopped @{}) (Po @{})
    Assert-True $c.Claim; Assert-Equal 120000 $c.Factor
    Assert-Equal 7.3 (Get-SpeedFigure (Stopped @{}) (Po @{ comparator_cpu_ms = 295 })).Factor
    Assert-Equal 73 (Get-SpeedFigure (Stopped @{}) (Po @{ comparator_cpu_ms = 2959 })).Factor
    # The same rows as update-numbers reads them back from results.csv: every value is text.
    $text = { param($o) $h = @{}; foreach ($p in $o.PSObject.Properties) { $h[$p.Name] = "$($p.Value)" }; [pscustomobject]$h }
    Assert-Equal 120000 (Get-SpeedFigure (& $text (Stopped @{})) (& $text (Po @{}))).Factor
}
Test-Case 'a finished list gets a figure too, also when PanGloss takes under 100 ms a pass' {
    $c = Get-SpeedFigure (Finished @{}) (Po @{ words_total = 100; words_attempted = 100000; words_finished = 100000; cpu_ms = 3.1; work_share_ms = 3; comparator_cpu_ms = 620 })
    Assert-True $c.Claim; Assert-Equal 200 $c.Factor
}
Test-Case 'the repetition count aims past 3 s and grows after a short run' {
    Assert-Equal 90 (Get-RepeatCount 40 1)
    Assert-Equal 720 (Get-RepeatCount 40 8)
    Assert-Equal 1 (Get-RepeatCount 90000 8)
    Assert-Equal 72000 (Get-RepeatCount 0 1)
    Assert-Equal 180 (Get-NextRepeatCount 90 1800 1)
    Assert-Equal 900 (Get-NextRepeatCount 90 0 8)
}
Test-Case 'a cross-check over 30% away, or none, makes no claim' {
    Assert-True (Get-SpeedFigure (Stopped @{}) (Po @{ work_share_ms = 52 })).Claim
    Assert-True (Get-SpeedFigure (Stopped @{}) (Po @{ work_share_ms = 28 })).Claim
    foreach ($share in 52.1, 27.9) {
        $c = Get-SpeedFigure (Stopped @{}) (Po @{ work_share_ms = $share })
        Assert-False $c.Claim; Assert-True ($c.Reason -match 'differs by more than 30%')
    }
    $c = Get-SpeedFigure (Stopped @{}) (Po @{ work_share_ms = '' })
    Assert-False $c.Claim; Assert-True ($c.Reason -match 'no work-share')
}
Test-Case 'no claim when a run failed, was short, did less, or has no time' {
    Assert-False (Get-SpeedFigure $null (Po @{})).Claim
    Assert-False (Get-SpeedFigure (Stopped @{}) $null).Claim
    foreach ($o in @{ words_attempted = 40; words_finished = 40 }, @{ words_total = 9 }, @{ words_attempted = 801 }, @{ stopped_at_limit = $true },
        @{ exit_code = 1 }, @{ final = $false }, @{ hit_memory_cap = $true }, @{ cpu_ms = '' }, @{ comparator_cpu_ms = '' }, @{ comparator_cpu_ms = 20 }, @{ cpus = 1 }) {
        Assert-False (Get-SpeedFigure (Stopped @{}) (Po $o)).Claim "claimed with $($o.Keys -join ',')"
    }
    Assert-False (Get-SpeedFigure (Stopped @{ words_finished = 8 }) (Po @{ words_finished = 700 })).Claim
    Assert-False (Get-SpeedFigure (Finished @{ exit_code = 134; final = $false }) (Po @{ words_total = 100; words_attempted = 100; words_finished = 100; cpu_ms = 4000; work_share_ms = 4000 })).Claim
}
Test-Case 'the work share is the first words'' part of work_steps over every pass, and needs every word' {
    $dir = New-TestTempDir 'share'
    Set-Content "$dir/w.tsv" "0`ta`t1`tok`tx`t30`n1`tb`t1`tok`t-`t10`n2`tc`t1`tCAP`t-`t60"
    Assert-Equal 0.4 (Get-WorkShare "$dir/w.tsv" 2 3)
    Assert-True ($null -eq (Get-WorkShare "$dir/w.tsv" 2 4))
    Set-Content "$dir/r.tsv" "0`ta`t1`tok`tx`t30`n1`tb`t1`tok`tx`t70`n2`ta`t1`tok`tx`t30`n3`tb`t1`tok`tx`t70"
    Assert-Equal 0.3 (Get-WorkShare "$dir/r.tsv" 1 2 2)
    Set-Content "$dir/n.tsv" "0`ta`t1`tok`tx"
    Assert-True ($null -eq (Get-WorkShare "$dir/n.tsv" 1 1))
}
Test-Case 'processor times show two figures, factors thousands separators' {
    Assert-Equal '0.0043 s' (Format-CpuTime 4.3); Assert-Equal '0.12 s' (Format-CpuTime '120'); Assert-Equal '4.8 s' (Format-CpuTime 4800)
    Assert-Equal '14 s' (Format-CpuTime 14060); Assert-Equal '4,800 s' (Format-CpuTime 4800000); Assert-Equal '-' (Format-CpuTime '')
    Assert-Equal '120,000×' (Format-Factor 120000); Assert-Equal '7.3×' (Format-Factor 7.3)
}
Write-TestSummary
