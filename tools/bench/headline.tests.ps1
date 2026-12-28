# Self-test of the published table (headline.ps1) and of update-numbers.ps1.
# Run: pwsh -NoProfile -File tools/bench/headline.tests.ps1
. (Join-Path $PSScriptRoot '..\..\rust\tools\tests\_test-harness.ps1')
. (Join-Path $PSScriptRoot 'headline.ps1')

function Row([hashtable]$over) {
    $r = [ordered]@{ grammar = 'g'; engine = 'HermitCrab'; row = 'comparator'; cpus = 8; load_ms = 100; words_total = 500; words_attempted = 8; words_finished = 0; words_errored = 0
        exit_code = 0; final = 'False'; stopped_at_limit = 'True'; hit_memory_cap = 'False'; contested = 'False'; cpu_ms = ''; work_share_ms = ''; comparator_cpu_ms = '' }
    foreach ($k in $over.Keys) { $r[$k] = $over[$k] }; [pscustomobject]$r
}
function New-Folder([string]$name, $rows) {
    $dir = New-TestTempDir $name
    New-Item -ItemType Directory "$dir/run" | Out-Null
    ConvertTo-Json -Depth 5 @{ cpus = 8; limitMinutes = 10; grammars = @('g'); notes = @(); erroredNote = 'errored'; columns = @(@{ key = 'k'; label = 'L'; version = '1'; sources = @{ g = 'run' } }) } |
        Set-Content "$dir/headline.json"
    $rows | Export-Csv "$dir/run/results.csv"
    $dir
}

Test-Case 'a table row from the comparator and parse-only rows' {
    $po = Row @{ engine = 'PanGloss'; row = 'parse-only'; words_total = 8; words_attempted = 800; words_finished = 800; final = 'True'; stopped_at_limit = 'False'
        cpu_ms = 40; work_share_ms = 42; comparator_cpu_ms = 4800000; contested = 'True' }
    $h = Get-Headline (New-Folder 'row' @((Row @{ words_errored = 2 }), $po))
    $md = ConvertTo-HeadlineMarkdown $h
    Assert-True ($md.Contains('| Grammar | Words tried | C# finished | C# processor time | PanGloss processor time | PanGloss is faster by |')) $md
    Assert-True ($md.Contains('| g | 8 of 500 | 0 | 4,800 s | 0.040 s | at least 120,000× † |')) $md
    Assert-True ($md.Contains('8 cores busy for 10 minutes are 4,800 seconds')) $md
    Assert-True ($md.Contains('as many threads as C# had** (8)') -and $md.Contains('under half a second')) $md
    Assert-True ((ConvertTo-HeadlineData $h) -match '"factorText": "120,000×"')
}
Test-Case 'a finished list is "(all)", has no "at least", and rows go from the largest factor down under their display names' {
    $dir = New-TestTempDir 'sort'
    New-Item -ItemType Directory "$dir/run" | Out-Null
    ConvertTo-Json -Depth 5 @{ cpus = 8; limitMinutes = 10; grammars = @('a', 'b'); names = @{ b = 'Bee' }; notes = @(); columns = @(@{ key = 'k'; label = 'L'; version = '1'; sources = @{ a = 'run'; b = 'run' } }) } |
        Set-Content "$dir/headline.json"
    $rows = foreach ($case in @{ g = 'a'; theirs = 400 }, @{ g = 'b'; theirs = 9000 }) {
        Row @{ grammar = $case.g; words_total = 70; words_attempted = 70; words_finished = 70; stopped_at_limit = 'False'; final = 'True' }
        Row @{ grammar = $case.g; row = 'parse-only'; words_total = 70; words_attempted = 7000; words_finished = 7000; final = 'True'; stopped_at_limit = 'False'
            cpu_ms = 40; work_share_ms = 40; comparator_cpu_ms = $case.theirs }
    }
    $rows | Export-Csv "$dir/run/results.csv"
    $md = ConvertTo-HeadlineMarkdown (Get-Headline $dir)
    Assert-True ($md -match '(?s)\| Bee \| 70 \(all\) \| 70 \| 9\.0 s \| 0\.040 s \| 220× \|
\| a \| 70 \(all\) \| 70 \| 0\.40 s \| 0\.040 s \| 10× \|') $md
}
Test-Case 'a folder without parse-only rows still generates, with no figure' {
    $h = Get-Headline (New-Folder 'old' @((Row @{})))
    $md = ConvertTo-HeadlineMarkdown $h
    Assert-True ($md.Contains('| g | 8 of 500 | 0 | - | - | no claim: there is no parse-only row |')) $md
}
Test-Case 'the committed 2026-12-19 folder still reads' {
    $h = Get-Headline (Join-Path $PSScriptRoot 'results\2026-12-19')
    Assert-Equal 2 $h.columns.Count
    Assert-True ((ConvertTo-HeadlineMarkdown $h) -match 'no claim')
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
