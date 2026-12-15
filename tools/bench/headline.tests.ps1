# Self-test of the published-headline rule (Get-HeadlineRow in claim.ps1, tables in headline.ps1) and of the committed numbers.
# Run: pwsh -NoProfile -File tools/bench/headline.tests.ps1
. (Join-Path $PSScriptRoot '..\..\rust\tools\tests\_test-harness.ps1')
. (Join-Path $PSScriptRoot 'headline.ps1')

function Cmp([hashtable]$over) {
    $r = @{ grammar = 'g'; engine = 'HermitCrab'; row = 'comparator'; words_total = 100; words_attempted = 100; words_finished = 100; words_errored = 0
            wall_ms = 10000; exit_code = 0; final = 'True'; stopped_at_limit = 'False'; hit_memory_cap = 'False'; contested = 'False' }
    foreach ($k in $over.Keys) { $r[$k] = $over[$k] }; [pscustomobject]$r
}
function Pg([hashtable]$over) {
    $r = @{ grammar = 'g'; engine = 'PanGloss'; row = 'all-words'; words_total = 100; words_attempted = 100; words_finished = 100; words_errored = 0
            wall_ms = 500; exit_code = 0; final = 'True'; stopped_at_limit = 'False'; hit_memory_cap = 'False'; contested = 'False' }
    foreach ($k in $over.Keys) { $r[$k] = $over[$k] }; [pscustomobject]$r
}

Test-Case 'a finished pair: 20x from total wall time' {
    $h = Get-HeadlineRow @((Cmp @{}), (Pg @{}))
    Assert-True $h.Claim; Assert-Equal 20 $h.Factor
}
Test-Case 'the ratio is rounded down: 11.9 is 11, 2151 is 2100' {
    Assert-Equal 11 (Get-HeadlineRow @((Cmp @{ wall_ms = 3530 }), (Pg @{ wall_ms = 296 }))).Factor
    Assert-Equal 2100 (Get-HeadlineRow @((Cmp @{ wall_ms = 600325 }), (Pg @{ wall_ms = 279 }))).Factor
}
Test-Case 'a comparator stopped at the limit uses the matched row, not the all-words row' {
    $c = Cmp @{ stopped_at_limit = 'True'; exit_code = 0; words_total = 500; words_attempted = 60; words_finished = 55; wall_ms = 600000 }
    $all = Pg @{ words_total = 500; words_attempted = 500; words_finished = 480; wall_ms = 4000 }
    $m = Pg @{ row = 'matched'; words_total = 60; words_attempted = 60; words_finished = 58; wall_ms = 300 }
    $h = Get-HeadlineRow @($c, $all, $m)
    Assert-True $h.Claim; Assert-Equal 2000 $h.Factor; Assert-Equal 'time limit' $h.Stop
}
Test-Case 'no PanGloss row on the comparator''s words: no claim' {
    $c = Cmp @{ stopped_at_limit = 'True'; words_attempted = 60; words_finished = 55 }
    $h = Get-HeadlineRow @($c, (Pg @{}))
    Assert-False $h.Claim; Assert-True ($h.Reason -match 'no PanGloss row')
}
Test-Case 'PanGloss finishing fewer words than the comparator: no claim' {
    $h = Get-HeadlineRow @((Cmp @{}), (Pg @{ words_finished = 90 }))
    Assert-False $h.Claim; Assert-True ($h.Reason -match 'fewer')
}
Test-Case 'a memory-cap hit is shown as out of memory and still claims on the matched words' {
    $c = Cmp @{ hit_memory_cap = 'True'; exit_code = 3; final = 'False'; words_attempted = 27; words_finished = 13; words_errored = 10 }
    $m = Pg @{ row = 'matched'; words_total = 27; words_attempted = 27; words_finished = 24; wall_ms = 279 }
    $h = Get-HeadlineRow @($c, $m)
    Assert-True $h.Claim; Assert-Equal 'out of memory' $h.Stop; Assert-True $h.Errored
}
Test-Case 'a comparator that crashed without a limit or cap: no claim' {
    $h = Get-HeadlineRow @((Cmp @{ exit_code = 134; final = 'False' }), (Pg @{}))
    Assert-False $h.Claim; Assert-True ($h.Reason -match 'exited 134')
}
Test-Case 'a comparator row with no result (grammar failed to load): no claim' {
    $h = Get-HeadlineRow @((Cmp @{ wall_ms = ''; words_attempted = '' }), (Pg @{}))
    Assert-False $h.Claim
}
Test-Case 'PanGloss killed, capped or stopped: no claim' {
    foreach ($o in @{ exit_code = 137 }, @{ hit_memory_cap = 'True' }, @{ stopped_at_limit = 'True' }) {
        Assert-False (Get-HeadlineRow @((Cmp @{}), (Pg $o))).Claim
    }
}
Test-Case 'PanGloss slower than the comparator, or under 100 ms: no claim' {
    Assert-False (Get-HeadlineRow @((Cmp @{ wall_ms = 100 }), (Pg @{ wall_ms = 500 }))).Claim
    Assert-False (Get-HeadlineRow @((Cmp @{}), (Pg @{ wall_ms = 90 }))).Claim
}
Test-Case 'contested, errored and zero-word rows are flagged, not dropped' {
    $c = Cmp @{ contested = 'True'; words_errored = 4; words_finished = 0; words_attempted = 8; stopped_at_limit = 'True'; wall_ms = 602000 }
    $m = Pg @{ row = 'matched'; words_attempted = 8; words_total = 8; words_finished = 8; wall_ms = 268 }
    $h = Get-HeadlineRow @($c, $m)
    Assert-True ($h.Claim -and $h.Contested -and $h.Errored -and $h.ZeroWords)
    $cells = Format-HeadlineCells $h
    Assert-True ($cells[0] -match '0 words in 602 s \(time limit\) ‡ †'); Assert-True ($cells[2] -match '§')
}
Test-Case 'seconds are shown to two figures, whole seconds from 100 s' {
    Assert-Equal '0.28 s' (Format-Seconds 276); Assert-Equal '3.5 s' (Format-Seconds 3530); Assert-Equal '14 s' (Format-Seconds 14060)
    Assert-Equal '10.1 s' (Format-Seconds 10143); Assert-Equal '203 s' (Format-Seconds 202802)
}
Test-Case 'the committed 2026-12-14 headline reproduces the figures the owner saw' {
    $h = Get-Headline (Join-Path $PSScriptRoot 'results\2026-12-14')
    $want = @{ early = @(11, 2100, 2100, 2200, 360, 36, 720, 2200); today = @(7, 17, 84, 240, 61, 24, 73, 730) }
    foreach ($c in $h.columns) {
        for ($i = 0; $i -lt 8; $i++) { Assert-Equal $want[$c.key][$i] $c.rows[$i].result.Factor }
    }
}
Test-Case 'update-numbers writes nothing when a target has no markers' {
    $tmp = Join-Path ([IO.Path]::GetTempPath()) "bench-un-$([guid]::NewGuid().ToString('N'))"
    try {
        New-Item -ItemType Directory -Path "$tmp\tools\bench" | Out-Null
        Copy-Item -Recurse (Join-Path $PSScriptRoot 'results') "$tmp\tools\bench\results"
        Remove-Item "$tmp\tools\bench\results\2026-12-14\headline.md"
        Set-Content "$tmp\README.md" "intro`n<!-- bench:begin -->`nold`n<!-- bench:end -->`n"
        Set-Content "$tmp\tools\bench\README.md" 'no markers here'
        $before = (Get-FileHash "$tmp\README.md").Hash
        $threw = $false
        try { & (Join-Path $PSScriptRoot 'update-numbers.ps1') -Results "$tmp\tools\bench\results\2026-12-14" -Root $tmp } catch { $threw = $true }
        Assert-True $threw
        Assert-Equal $before (Get-FileHash "$tmp\README.md").Hash
        Assert-False (Test-Path "$tmp\tools\bench\results\2026-12-14\headline.md")
    } finally { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
}
Write-TestSummary
