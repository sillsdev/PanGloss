# Self-test of the stored Machine baseline: the join, the mismatch refusals and the committed 2026-12-14 data.
# Run: pwsh -NoProfile -File tools/bench/baseline.tests.ps1
. (Join-Path $PSScriptRoot '..\..\rust\tools\tests\_test-harness.ps1')
. (Join-Path $PSScriptRoot 'baseline.ps1')
. (Join-Path $PSScriptRoot 'headline.ps1')

function Get-Failure([scriptblock]$Body) { try { & $Body; $null } catch { $_.Exception.Message } }

$words = @('aa', 'bb', 'cc', 'dd')
$entry = [pscustomobject]@{
    machineVersion = '3.9.8'; grammar = 'g'; grammarSha256 = 'abc'; wordsSha256 = (Get-WordsHash $words); wordsTotal = 4; wordsAttempted = 3
    harness = 'h'; date = '2026-12-14'; file = '3.9.8/g.tsv'
    row = [pscustomobject]@{ grammar = 'g'; engine = 'HermitCrab'; version = '3.9.8'; row = 'comparator'; note = 'n'; final = 'True'; contested = 'False' }
}
$baseline = [pscustomobject]@{ entries = @($entry) }

Test-Case 'the word-list hash depends on the words and their order, not on the machine' {
    Assert-Equal (Get-WordsHash @('aa', 'bb')) (Get-WordsHash @('aa', 'bb'))
    Assert-True ((Get-WordsHash @('aa', 'bb')) -ne (Get-WordsHash @('bb', 'aa')))
    Assert-True ((Get-WordsHash @('aa', 'bb')) -ne (Get-WordsHash @('aa')))
}
Test-Case 'a matching grammar, word list and Machine version are accepted' {
    Assert-True ((Find-BaselineEntry $baseline '3.9.8' 'g') -eq $entry)
    Test-BaselineEntry $entry 'abc' $words
}
Test-Case 'another Machine version is refused and names the versions the baseline holds' {
    $m = Get-Failure { Find-BaselineEntry $baseline '3.8.1' 'g' }
    Assert-True ($m -match 'mismatch' -and $m -match '3\.9\.8' -and $m -match '3\.8\.1')
}
Test-Case 'a grammar the baseline does not hold is refused' {
    Assert-True ((Get-Failure { Find-BaselineEntry $baseline '3.9.8' 'other' }) -match "no such grammar")
}
Test-Case 'a changed grammar file is refused with both hashes' {
    $m = Get-Failure { Test-BaselineEntry $entry 'def' $words }
    Assert-True ($m -match 'grammar differs' -and $m -match 'abc' -and $m -match 'def')
}
Test-Case 'a changed word list is refused, whether a word changed or the count did' {
    Assert-True ((Get-Failure { Test-BaselineEntry $entry 'abc' @('aa', 'bb', 'cc', 'xx') }) -match 'word list differs')
    Assert-True ((Get-Failure { Test-BaselineEntry $entry 'abc' @('aa', 'bb', 'cc') }) -match 'word list differs')
}
Test-Case 'the join compares parse counts by index and counts words only one engine finished' {
    $dir = Join-Path ([IO.Path]::GetTempPath()) "bench-bl-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory $dir | Out-Null
    try {
        $tsv = Join-Path $dir 'pg.tsv'
        # PanGloss batch rows: index, word, ms, status, readings ('-' = no parse, ';' separates readings)
        [IO.File]::WriteAllText($tsv, "0`taa`t3`tok`tx|a`n1`tbb`t4`tok`t-`n2`tcc`t5`tSKIPPED`t-`n")
        $machine = @(
            [pscustomobject]@{ Index = 0; Parses = 1; Ms = 10 }, [pscustomobject]@{ Index = 1; Parses = 2; Ms = 11 }, [pscustomobject]@{ Index = 2; Parses = 0; Ms = 12 })
        $j = Join-BaselineWords $machine $tsv
        Assert-Equal 3 $j.Words; Assert-Equal 2 $j.Compared; Assert-Equal 1 $j.Same; Assert-Equal 1 $j.MachineMore; Assert-Equal 0 $j.PanGlossMore
        Assert-Equal 'SKIPPED' $j.Rows[2].PanGlossStatus
    } finally { Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue }
}
Test-Case 'Read-BaselineWords preserves ok 0-parse words and marks unfinished and errored as null parses' {
    $dir = New-TestTempDir 'status-read'
    New-Item -ItemType Directory "$dir/3.9.8" | Out-Null
    Set-Content "$dir/3.9.8/g.tsv" "index`tparses`tms`tstatus`n0`t2`t10`tok`n1`t0`t0`tok`n2`t-`t0`tunfinished`n3`t-`t5`terrored"
    $e4 = [pscustomobject]@{ wordsAttempted = 4; file = '3.9.8/g.tsv' }
    $rows = @(Read-BaselineWords $dir $e4)
    Assert-Equal 4 $rows.Count
    Assert-Equal 'ok' $rows[0].Status; Assert-Equal 2 $rows[0].Parses
    Assert-Equal 'ok' $rows[1].Status; Assert-Equal 0 $rows[1].Parses
    Assert-Equal 'unfinished' $rows[2].Status; Assert-True ($null -eq $rows[2].Parses)
    Assert-Equal 'errored' $rows[3].Status; Assert-True ($null -eq $rows[3].Parses)
    Set-Content "$dir/3.9.8/legacy.tsv" "index`tparses`tms`n0`t1`t7`n1`t0`t0"
    $legacy = @(Read-BaselineWords $dir ([pscustomobject]@{ wordsAttempted = 2; file = '3.9.8/legacy.tsv' }))
    Assert-Equal 'ok' $legacy[0].Status; Assert-Equal 1 $legacy[0].Parses
    Assert-Equal 'ok' $legacy[1].Status; Assert-Equal 0 $legacy[1].Parses
    Set-Content "$dir/3.9.8/bad.tsv" "index`tparses`tms`tstatus`n0`t1`t7`tbogus"
    Assert-True ((Get-Failure { Read-BaselineWords $dir ([pscustomobject]@{ wordsAttempted = 1; file = '3.9.8/bad.tsv' }) }) -match 'invalid status')
    Set-Content "$dir/3.9.8/empty.tsv" "index`tparses`tms`tstatus`n0`t1`t7`t"
    Assert-True ((Get-Failure { Read-BaselineWords $dir ([pscustomobject]@{ wordsAttempted = 1; file = '3.9.8/empty.tsv' }) }) -match 'invalid status')
}
Test-Case 'the join leaves unfinished and errored C# words out of parse comparisons and never counts them as 0' {
    $dir = New-TestTempDir 'status-join'
    $tsv = Join-Path $dir 'pg.tsv'
    [IO.File]::WriteAllText($tsv, "0`ta`t1`tok`t-`n1`tb`t1`tok`tx|a`n2`tc`t1`tok`tx|a`n3`td`t1`tok`t-`n4`te`t1`tok`tx|a;x|b`n5`tf`t1`tSKIPPED`t-`n")
    $machine = @(
        [pscustomobject]@{ Index = 0; Parses = 0; Ms = 0; Status = 'ok' }
        [pscustomobject]@{ Index = 1; Parses = 0; Ms = 3; Status = 'ok' }
        [pscustomobject]@{ Index = 2; Parses = 2; Ms = 4; Status = 'ok' }
        [pscustomobject]@{ Index = 3; Parses = 0; Ms = 0; Status = 'unfinished' }
        [pscustomobject]@{ Index = 4; Parses = 0; Ms = 0; Status = 'errored' }
        [pscustomobject]@{ Index = 5; Parses = $null; Ms = 0; Status = 'unfinished' }
    )
    $j = Join-BaselineWords $machine $tsv
    Assert-Equal 6 $j.Words; Assert-Equal 3 $j.Compared
    Assert-Equal 1 $j.Same; Assert-Equal 1 $j.MachineMore; Assert-Equal 1 $j.PanGlossMore
    Assert-Equal 2 $j.MachineUnfinished; Assert-Equal 1 $j.MachineErrored
    Assert-True ($null -eq $j.Rows[3].MachineParses); Assert-Equal 'unfinished' $j.Rows[3].MachineStatus
    Assert-True ($null -eq $j.Rows[4].MachineParses); Assert-Equal 'errored' $j.Rows[4].MachineStatus
}
Test-Case 'Get-FreshRefusal handles 4-column hc-words.tsv with errored rows and rejects status mismatches' {
    $dir = New-TestTempDir 'fresh-status'
    New-Item -ItemType Directory "$dir/3.9.8" | Out-Null
    Set-Content "$dir/3.9.8/g.tsv" "index`tparses`tms`tstatus`n0`t1`t5`tok`n1`t-`t0`terrored`n2`t0`t2`tok"
    $e = [pscustomobject]@{ wordsTotal = 3; wordsAttempted = 3; file = '3.9.8/g.tsv'; row = [pscustomobject]@{ words_finished = '2' } }
    $row = @{ stopped_at_limit = $false; hit_memory_cap = $false; final = $true; words_attempted = 3; words_finished = 2 }
    Set-Content "$dir/hc.tsv" "aa`t1`t9`tok`nbb`t-`t1`terrored`ncc`t0`t3`tok"
    Assert-Equal '' (Get-FreshRefusal $e $dir $row "$dir/hc.tsv")
    Set-Content "$dir/hc.tsv" "aa`t1`t9`tok`nbb`t0`t1`tok`ncc`t-`t3`terrored"
    Assert-True ((Get-FreshRefusal $e $dir $row "$dir/hc.tsv") -match 'other parse counts than the stored one on 2')
    Set-Content "$dir/hc.tsv" "aa`t1`t9`tbogus`nbb`t-`t1`terrored`ncc`t0`t3`tok"
    Assert-True ((Get-Failure { Get-FreshRefusal $e $dir $row "$dir/hc.tsv" }) -match 'invalid status')
}
Test-Case 'export-baseline writes 4-column status rows and refuses 3-column or unknown status files' {
    $dir = New-TestTempDir 'export-status'
    New-Item -ItemType Directory "$dir/run/g", "$dir/bl" | Out-Null
    Set-Content "$dir/g.xml" '<g/>'
    Set-Content "$dir/run/g/words.txt" "aa`nbb`ncc"
    @{ hermitcrab_version = '3.9.8' } | ConvertTo-Json | Set-Content "$dir/run/g/hc-result.json"
    $header = 'grammar,engine,version,row,comparator,cpus,words_total,words_attempted,words_finished,words_errored,wall_ms,load_ms,parse_ms,exit_code,final,stopped_at_limit,avg_mb,peak_mb,hit_memory_cap,gc_ms,parses,load_before,load_after,contested,cpu_ms,words_gave_up,runs,parse_spread,refused,note'
    Set-Content "$dir/run/results.csv" "$header`ng,HermitCrab,3.9.8,comparator,hermitcrab,1,3,3,1,1,10,1,9,0,True,True,1,1,False,0,1,0,0,False,0,0,,,,"
    ConvertTo-Json @(@{ name = 'g'; project = "$dir/g.xml"; words = "$dir/run/g/words.txt" }) | Set-Content "$dir/grammars.json"
    $exporter = Join-Path $PSScriptRoot 'export-baseline.ps1'
    Set-Content "$dir/run/g/hc-words.tsv" "aa`t1`t2`tok`nbb`t-`t0`tunfinished`ncc`t-`t4`terrored"
    & $exporter -RunDir "$dir/run" -Grammars "$dir/grammars.json" -Date 2026-12-29 -Harness test -BaselineDir "$dir/bl" | Out-Null
    $b = Read-Baseline "$dir/bl"
    $rows = @(Read-BaselineWords "$dir/bl" (Find-BaselineEntry $b '3.9.8' 'g'))
    Assert-Equal 'ok,unfinished,errored' (($rows | ForEach-Object Status) -join ',')
    Assert-Equal 1 $rows[0].Parses; Assert-True ($null -eq $rows[1].Parses); Assert-True ($null -eq $rows[2].Parses)
    Set-Content "$dir/run/g/hc-words.tsv" "aa`t1`t2`nbb`t0`t0`ncc`t0`t4"
    Assert-True ((Get-Failure { & $exporter -RunDir "$dir/run" -Grammars "$dir/grammars.json" -Date 2026-12-29 -Harness test -BaselineDir "$dir/bl" }) -match '4 fields')
    Set-Content "$dir/run/g/hc-words.tsv" "aa`t1`t2`tok`nbb`t-`t0`tbogus`ncc`t-`t4`terrored"
    Assert-True ((Get-Failure { & $exporter -RunDir "$dir/run" -Grammars "$dir/grammars.json" -Date 2026-12-29 -Harness test -BaselineDir "$dir/bl" }) -match "unknown status 'bogus'")
    Set-Content "$dir/run/g/hc-words.tsv" "aa`t-`t2`tok`nbb`t-`t0`tunfinished`ncc`t-`t4`terrored"
    Assert-True ((Get-Failure { & $exporter -RunDir "$dir/run" -Grammars "$dir/grammars.json" -Date 2026-12-29 -Harness test -BaselineDir "$dir/bl" }) -match "non-integer parses '-'")
}
Test-Case 'a fresh Machine row stands for the stored one only with the whole list and the same parse counts' {
    $dir = New-TestTempDir 'fresh'
    New-Item -ItemType Directory "$dir/3.9.8" | Out-Null
    Set-Content "$dir/3.9.8/g.tsv" "index`tparses`tms`n0`t1`t5`n1`t0`t0`n2`t2`t7"
    $e = [pscustomobject]@{ wordsTotal = 3; wordsAttempted = 3; file = '3.9.8/g.tsv'; row = [pscustomobject]@{ words_finished = '2' } }
    $row = @{ stopped_at_limit = $false; hit_memory_cap = $false; final = $true; words_attempted = 3; words_finished = 2 }
    Set-Content "$dir/hc.tsv" "aa`t1`t9`nbb`t0`t0`ncc`t2`t3"
    Assert-Equal '' (Get-FreshRefusal $e $dir $row "$dir/hc.tsv")
    foreach ($case in @{ over = @{ stopped_at_limit = $true }; why = 'did not finish' }, @{ over = @{ words_attempted = 2 }; why = 'tried 2 of 3' }, @{ over = @{ words_finished = 3 }; why = 'finished 3 words' }) {
        $bad = $row.Clone(); foreach ($k in $case.over.Keys) { $bad[$k] = $case.over[$k] }
        Assert-True ((Get-FreshRefusal $e $dir $bad "$dir/hc.tsv") -match $case.why) $case.why
    }
    Set-Content "$dir/hc.tsv" "aa`t1`t9`nbb`t0`t0`ncc`t1`t3"
    Assert-True ((Get-FreshRefusal $e $dir $row "$dir/hc.tsv") -match 'other parse counts than the stored one on 1')
}
Test-Case 'the stored result row comes back as a labelled baseline row' {
    $r = ConvertTo-BaselineRow $entry
    Assert-Equal 'comparator' $r.row; Assert-True ($r.final -is [bool] -and $r.final); Assert-True ($r.contested -is [bool] -and -not $r.contested); Assert-True ($r.note -match 'stored Machine baseline' -and $r.note.StartsWith('n; '))
}
Test-Case 'compare-hermitcrab -PanGlossOnly refuses a changed grammar before it runs anything' {
    $dir = Join-Path ([IO.Path]::GetTempPath()) "bench-bl-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory "$dir\bl" | Out-Null
    try {
        Set-Content "$dir\g.xml" '<changed/>'; Set-Content "$dir\w.txt" "aa`nbb`ncc`ndd"
        ConvertTo-Json -Depth 6 @{ entries = @($entry) } | Set-Content "$dir\bl\baseline.json"
        ConvertTo-Json @(@{ name = 'g'; project = 'g.xml'; words = 'w.txt'; comparator = 'hermitcrab' }) | Set-Content "$dir\list.json"
        $out = & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'compare-hermitcrab.ps1') -Grammars "$dir\list.json" -PanGlossOnly -Baseline "$dir\bl" `
            -MachineVersion 3.9.8 -PanGlossVersion v0.0.0 -TimeLimit 1m -OutDir "$dir\out" *>&1 | Out-String
        Assert-True ($LASTEXITCODE -ne 0); Assert-True ($out -match 'grammar differs')
        Assert-False (Test-Path "$dir\out\results.csv")
        $out = & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'compare-hermitcrab.ps1') -Grammars "$dir\list.json" -PanGlossOnly -Baseline "$dir\bl" `
            -MachineVersion 3.8.1 -PanGlossVersion v0.0.0 -TimeLimit 1m -OutDir "$dir\out" *>&1 | Out-String
        Assert-True ($LASTEXITCODE -ne 0); Assert-True ($out -match 'holds Machine 3\.9\.8')
    } finally { Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue }
}
Test-Case 'compare-hermitcrab -PanGlossOnly refuses -MaxWords, an XAmple comparator and a missing baseline' {
    $dir = Join-Path ([IO.Path]::GetTempPath()) "bench-bl-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory "$dir\bl" | Out-Null
    try {
        Set-Content "$dir\g.xml" '<changed/>'; Set-Content "$dir\w.txt" "aa`nbb`ncc`ndd"
        ConvertTo-Json -Depth 6 @{ entries = @($entry) } | Set-Content "$dir\bl\baseline.json"
        ConvertTo-Json @(@{ name = 'g'; project = 'g.xml'; words = 'w.txt'; comparator = 'hermitcrab' }) | Set-Content "$dir\list.json"
        ConvertTo-Json @(@{ name = 'g'; project = 'g.xml'; words = 'w.txt'; comparator = 'xample' }) | Set-Content "$dir\xample.json"
        $script = Join-Path $PSScriptRoot 'compare-hermitcrab.ps1'
        $common = @('-PanGlossOnly', '-MachineVersion', '3.9.8', '-PanGlossVersion', 'v0.0.0', '-TimeLimit', '1m', '-OutDir', "$dir\out")
        $out = & pwsh -NoProfile -File $script -Grammars "$dir\list.json" -Baseline "$dir\bl" -MaxWords 2 @common *>&1 | Out-String
        Assert-True ($LASTEXITCODE -ne 0 -and $out -match 'MaxWords')
        $out = & pwsh -NoProfile -File $script -Grammars "$dir\xample.json" -Baseline "$dir\bl" @common *>&1 | Out-String
        Assert-True ($LASTEXITCODE -ne 0 -and $out -match 'compared with xample')
        $out = & pwsh -NoProfile -File $script -Grammars "$dir\list.json" -Baseline "$dir\nowhere" @common *>&1 | Out-String
        Assert-True ($LASTEXITCODE -ne 0 -and $out -match 'No Machine baseline')
        Assert-False (Test-Path "$dir\out\results.csv")
    } finally { Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue }
}
Test-Case 'swh 3.8.1: an entry killed at the memory cap has no per-word file, keeps its cap-hit row, and is read as no words' {
    $b = Read-Baseline (Join-Path $PSScriptRoot 'baseline')
    $e = Find-BaselineEntry $b '3.8.1' 'swh'
    Assert-True (-not $e.file); Assert-Equal 178 ([int]$e.wordsAttempted)
    Assert-Equal 0 @(Read-BaselineWords (Join-Path $PSScriptRoot 'baseline') $e).Count
    $r = ConvertTo-BaselineRow $e
    Assert-True ($r.hit_memory_cap -is [bool] -and $r.hit_memory_cap -and $r.note -match 'stored Machine baseline')
}
Test-Case 'the committed baseline: every per-word file matches its entry and reproduces the published Machine rows' {
    $dir = Join-Path $PSScriptRoot 'baseline'
    $b = Read-Baseline $dir
    Assert-True (@($b.entries).Count -ge 16)
    foreach ($e in $b.entries) {
        $rows = Read-BaselineWords $dir $e
        if ($e.file) { Assert-Equal ([int]$e.wordsAttempted) $rows.Count }
        Assert-True ("$($e.grammarSha256)" -match '^[0-9a-f]{64}$' -and "$($e.wordsSha256)" -match '^[0-9a-f]{64}$')
    }
    $h = Get-Headline (Join-Path $PSScriptRoot 'results\2026-12-14')
    foreach ($c in $h.columns) {
        foreach ($r in $c.rows) {
            $e = Find-BaselineEntry $b $c.version $r.grammar
            Assert-Equal "$($r.wordsTried)" "$($e.row.words_attempted)"
            Assert-Equal "$($r.csharpFinished)" "$($e.row.words_finished)"
        }
    }
}
Write-TestSummary
