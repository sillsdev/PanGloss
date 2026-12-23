<#
  .DESCRIPTION
  Covers: what rust/tools/instruction-count.ps1 reads from callgrind and batch output, and its refusals. Starts no valgrind run.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\instruction-count.ps1"

function New-Rows([string[]]$Lines) { @(Get-Readings -Lines $Lines) }

Test-Case 'the callgrind total is read from totals, else summary, else refused' {
    Assert-Equal 12 (Get-CallgrindTotal -Lines @('summary: 10', '', 'totals: 12'))
    Assert-Equal 10 (Get-CallgrindTotal -Lines @('summary: 10 3'))
    $threw = $false
    try { Get-CallgrindTotal -Lines @('events: Ir') | Out-Null } catch { $threw = $true }
    Assert-True $threw
}

Test-Case 'readings leave out the word, the time and STARTED lines, and follow the word order' {
    $rows = New-Rows "1`tb`t7`tok`tz", "0`ta`tSTARTED", "0`ta`t3`tok`tx"
    Assert-Equal '0 ok x;1 ok z' (($rows | ForEach-Object Text) -join ';')
}

Test-Case 'equal parsed readings pass; a difference, a SKIPPED word or a missing row is refused' {
    $a = New-Rows "0`ta`t3`tok`tx"
    Assert-Equal $null (Get-ReadingsProblem -First $a -Other (New-Rows "0`ta`t9`tok`tx") -WordCount 1)
    Assert-True ((Get-ReadingsProblem -First $a -Other (New-Rows "0`ta`t3`tok`tX") -WordCount 1) -match '1 word\(s\) differ')
    $skip = New-Rows "0`ta`t0`tSKIPPED`t-"
    Assert-True ((Get-ReadingsProblem -First $skip -Other $skip -WordCount 1) -match 'SKIPPED')
    Assert-True ((Get-ReadingsProblem -First $a -Other $a -WordCount 2) -match 'result rows')
    Assert-True ((Get-ReadingsProblem -WordCount 0) -match 'empty')
}

Test-Case 'a word list line with a TAB is refused, since batch would shift its result columns' {
    Assert-True ((Get-WordListProblem -Lines @('a', "b`t1", '')) -match '1 line\(s\).*TAB')
    Assert-Equal $null (Get-WordListProblem -Lines @('a', "b`t", '', "`t"))
}

Test-Case 'round spread is in percent of the smaller count' {
    Assert-Equal 1 (Get-RoundSpread -Counts 101, 100)
}

Write-TestSummary
