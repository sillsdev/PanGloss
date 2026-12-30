# Self-test of the published table (headline.ps1) and of update-numbers.ps1.
# Run: pwsh -NoProfile -File tools/bench/headline.tests.ps1
. (Join-Path $PSScriptRoot '..\..\rust\tools\tests\_test-harness.ps1')
. (Join-Path $PSScriptRoot 'headline.ps1')

function Row([hashtable]$over) {
    $r = [ordered]@{ grammar = 'g'; version = '1'; engine = 'HermitCrab'; row = 'comparator'; cpus = 8; load_ms = 100; words_total = 500; words_attempted = 8; words_finished = 0; words_errored = 0
        exit_code = 0; final = 'False'; stopped_at_limit = 'True'; hit_memory_cap = 'False'; contested = 'False'; cpu_ms = ''; parse_ms = 600000; words_gave_up = 0; runs = ''; parse_spread = '' }
    foreach ($k in $over.Keys) { $r[$k] = $over[$k] }; [pscustomobject]$r
}
function New-Folder([string]$name, $rows) {
    $dir = New-TestTempDir $name
    New-Item -ItemType Directory "$dir/run" | Out-Null
    ConvertTo-Json -Depth 5 @{ cpus = 8; limitMinutes = 10; pangloss = 'v1'; words = @{ g = 500 }; grammars = @('g'); notes = @(); erroredNote = 'errored'; columns = @(@{ key = 'k'; label = 'L'; version = '1'; sources = @{ g = 'run' } }) } |
        Set-Content "$dir/headline.json"
    $rows | Export-Csv "$dir/run/results.csv"
    $dir
}

function Po([hashtable]$over) {
    $r = @{ version = 'v1'; engine = 'PanGloss'; row = 'parse-only'; words_total = 8; words_attempted = 8; words_finished = 8; final = 'True'; stopped_at_limit = 'False'; parse_ms = 80; runs = 5; parse_spread = 0.1 }
    foreach ($k in $over.Keys) { $r[$k] = $over[$k] }; Row $r
}

Test-Case 'a table row from the comparator and parse-only rows' {
    $h = Get-Headline (New-Folder 'row' @((Row @{ words_errored = 2 }), (Po @{ words_finished = 6; contested = 'True' }))) -Publish
    $md = ConvertTo-HeadlineMarkdown $h
    Assert-True ($md.Contains('| Grammar | Words tried | C# finished | C#, 8 cores | PanGloss, 8 cores | PanGloss is faster by |')) $md
    Assert-True ($md.Contains('| g | 8 of 500 | 0 | 600 s | 0.080 s | at least 7,500× † |')) $md
    Assert-True ($md.Contains('**Both had 8 processor cores.**') -and $md.Contains('under half a second') -and $md.Contains('does not define (2 in g)')) $md
    Assert-True ((ConvertTo-HeadlineData $h) -match '"method": "elapsed-parse"')
}
Test-Case 'a finished list is "(all)", has no "at least", and rows go from the largest factor down under their display names' {
    $dir = New-TestTempDir 'sort'
    New-Item -ItemType Directory "$dir/run" | Out-Null
    ConvertTo-Json -Depth 5 @{ cpus = 8; limitMinutes = 10; pangloss = 'v1'; grammars = @('a', 'b'); names = @{ b = 'Bee' }; notes = @(); columns = @(@{ key = 'k'; label = 'L'; version = '1'; sources = @{ a = 'run'; b = 'run' } }) } |
        Set-Content "$dir/headline.json"
    $rows = foreach ($case in @{ g = 'a'; theirs = 800 }, @{ g = 'b'; theirs = 17600 }) {
        Row @{ grammar = $case.g; words_total = 70; words_attempted = 70; words_finished = 70; stopped_at_limit = 'False'; final = 'True'; parse_ms = $case.theirs }
        Po @{ grammar = $case.g; words_total = 70; words_attempted = 70; words_finished = 70 }
    }
    $rows | Export-Csv "$dir/run/results.csv"
    $md = ConvertTo-HeadlineMarkdown (Get-Headline $dir)
    Assert-True ($md -match '(?s)\| Bee \| 70 \(all\) \| 70 \| 18 s \| 0\.080 s \| 220× \|
\| a \| 70 \(all\) \| 70 \| 0\.80 s \| 0\.080 s \| 10× \|') $md
}
Test-Case 'publishing refuses other versions, cores or list lengths, and a column with no figure' {
    foreach ($case in @(
            @{ why = 'compared version'; rows = @((Row @{ version = '2' }), (Po @{})) },
            @{ why = 'ran PanGloss'; rows = @((Row @{}), (Po @{ version = 'v2' })) },
            @{ why = 'cores'; rows = @((Row @{}), (Po @{ cpus = 4 })) },
            @{ why = 'a list of 8 words'; rows = @((Row @{ words_total = 8 }), (Po @{})) },
            @{ why = 'has no figure'; rows = @((Row @{})) })) {
        $dir = New-Folder 'bad' $case.rows
        $message = ''
        try { [void](Get-Headline $dir -Publish) } catch { $message = $_.Exception.Message }
        Assert-True ($message.Contains($case.why)) "$($case.why): $message"
    }
}
Test-Case 'publishing refuses a cell without a figure unless allowed, and an optional column leaves it out' {
    $dir = New-TestTempDir 'cells'
    New-Item -ItemType Directory "$dir/run" | Out-Null
    ConvertTo-Json -Depth 5 @{ cpus = 8; limitMinutes = 10; pangloss = 'v1'; words = @{ g = 500; lost = 500 }; grammars = @('g', 'lost'); notes = @()
        columns = @(@{ key = 'k'; label = 'L'; version = '1'; sources = @{ g = 'run'; lost = 'killed' } },
            @{ key = 'public'; optional = $true; label = 'P'; version = '1'; sources = @{ g = 'run'; lost = 'killed' } },
            @{ key = 'none'; optional = $true; label = 'N'; version = '1'; grammars = @('lost'); sources = @{ lost = 'killed' } }) } |
        Set-Content "$dir/headline.json"
    @((Row @{}), (Po @{})) | Export-Csv "$dir/run/results.csv"
    $message = ''
    try { [void](Get-Headline $dir -Publish) } catch { $message = $_.Exception.Message }
    Assert-True ($message.Contains('1 cell(s) have no figure') -and $message.Contains('k (HermitCrab 1) lost: there is no comparator row') -and $message.Contains('--allow-missing')) $message
    $h = Get-Headline $dir -Publish -AllowMissing
    Assert-Equal 'k,public' (($h.columns.key) -join ',')
    Assert-Equal 'g,lost' (($h.columns[0].rows.grammar) -join ',')
    Assert-Equal 'g' (($h.columns[1].rows.grammar) -join ',')
}
Test-Case 'a folder without parse-only rows still generates, with no figure' {
    $h = Get-Headline (New-Folder 'old' @((Row @{})))
    $md = ConvertTo-HeadlineMarkdown $h
    Assert-True ($md.Contains('| g | 8 of 500 | 0 | 600 s | - | no claim: there is no parse-only row |')) $md
}
Test-Case 'the committed 2026-12-19 folder still reads' {
    $h = Get-Headline (Join-Path $PSScriptRoot 'results\2026-12-19')
    Assert-Equal 2 $h.columns.Count
    Assert-True ((ConvertTo-HeadlineMarkdown $h) -match 'no claim')
}
Test-Case 'update-numbers writes nothing when a target has no markers' {
    $tmp = Join-Path ([IO.Path]::GetTempPath()) "bench-un-$([guid]::NewGuid().ToString('N'))"
    try {
        New-Item -ItemType Directory -Path "$tmp\docs\benchmarks" | Out-Null
        New-Item -ItemType Directory -Path "$tmp\tools\bench" | Out-Null
        $results = New-Folder 'markers' @((Row @{}), (Po @{}))
        Set-Content "$tmp\docs\benchmarks\README.md" "intro`n<!-- bench:begin -->`nold`n<!-- bench:end -->`n"
        Set-Content "$tmp\tools\bench\README.md" 'no markers here'
        $before = (Get-FileHash "$tmp\docs\benchmarks\README.md").Hash
        $message = ''
        try { & (Join-Path $PSScriptRoot 'update-numbers.ps1') -Results $results -Root $tmp } catch { $message = $_.Exception.Message }
        Assert-True ($message -match 'bench:begin') $message
        Assert-Equal $before (Get-FileHash "$tmp\docs\benchmarks\README.md").Hash
        Assert-False (Test-Path "$results/headline.md")
    } finally { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
}
Write-TestSummary
