# Builds the published speed table from the committed run outputs. Dot-sourced by update-numbers.ps1 and headline.tests.ps1.
# Every figure is decided by Get-SpeedFigure in claim.ps1; this file only reads files and formats text.
. (Join-Path $PSScriptRoot 'claim.ps1')

function Get-Headline {
    # $Results: a results folder holding headline.json (the manifest) and the run folders it names, each with a results.csv.
    param([Parameter(Mandatory)][string]$Results)
    $m = Get-Content -Raw -LiteralPath (Join-Path $Results 'headline.json') | ConvertFrom-Json
    $csvs = @{}
    $columns = foreach ($c in $m.columns) {
        $grammars = if ($c.PSObject.Properties['grammars']) { $c.grammars } else { $m.grammars }
        $rows = foreach ($g in $grammars) {
            $dir = $c.sources.$g
            if (-not $dir) { throw "headline.json: no source run for $g under $($c.key)" }
            if (-not $csvs.ContainsKey($dir)) { $csvs[$dir] = @(Import-Csv -LiteralPath (Join-Path $Results $dir 'results.csv')) }
            $mine = @($csvs[$dir] | Where-Object { $_.grammar -eq $g })
            $cmp = @($mine | Where-Object { $_.row -eq 'comparator' }) | Select-Object -First 1
            $po = @($mine | Where-Object { $_.row -eq 'parse-only' }) | Select-Object -First 1
            $figure = Get-SpeedFigure $cmp $po
            $has = { param($row, $name) if ($row) { Get-RowValue $row $name } }
            $name = if ($m.PSObject.Properties['names'] -and $m.names.PSObject.Properties[$g]) { $m.names.$g } else { $g }
            [pscustomobject]@{
                grammar = $g; name = $name; loadMs = & $has $po 'load_ms'; wordsTotal = & $has $cmp 'words_total'; run = $dir; claim = $figure.Claim; reason = $figure.Reason
                wordsTried = & $has $cmp 'words_attempted'; csharpFinished = & $has $cmp 'words_finished'
                csharpCpu = Format-CpuTime (& $has $po 'comparator_cpu_ms'); panglossCpu = Format-CpuTime (& $has $po 'cpu_ms')
                factor = $figure.Factor; factorText = if ($figure.Claim) { Format-Factor $figure.Factor } else { $null }
                errored = [double](ConvertTo-Number (& $has $cmp 'words_errored')) -gt 0
                contested = [bool](@($cmp, $po | Where-Object { $_ -and (Test-RowFlag $_ 'contested') }).Count)
            }
        }
        [pscustomobject]@{ key = $c.key; label = $c.label; version = $c.version; rows = @($rows) }
    }
    [pscustomobject]@{ manifest = $m; columns = @($columns) }
}

function ConvertTo-HeadlineMarkdown {
    param($Headline)
    $m = $Headline.manifest
    $o = [System.Collections.Generic.List[string]]::new()
    $o.Add("PanGloss $($m.pangloss) against the C# HermitCrab, the parser it is a port of. Both read the same words with the same grammars.")
    $con = $false
    $count = { param($v) if ("$v" -eq '') { '-' } else { ([int]$v).ToString('N0', [Globalization.CultureInfo]::InvariantCulture) } }
    foreach ($col in $Headline.columns) {
        $o.Add(''); $o.Add("**Against HermitCrab $($col.version)** ($($col.label))"); $o.Add('')
        $o.Add('| Grammar | Words tried | C# finished | C# processor time | PanGloss processor time | PanGloss is faster by |'); $o.Add('|---|---:|---:|---:|---:|---:|')
        foreach ($r in @($col.rows | Sort-Object -Stable -Descending { if ($_.claim) { $_.factor } else { -1 } })) {
            $all = "$($r.wordsTried)" -eq "$($r.wordsTotal)"
            $tried = if ("$($r.wordsTried)" -eq '') { '-' } elseif ($all) { "$(& $count $r.wordsTried) (all)" } else { "$(& $count $r.wordsTried) of $(& $count $r.wordsTotal)" }
            $last = if (-not $r.claim) { "no claim: $($r.reason)" } elseif ($all) { $r.factorText } else { "at least $($r.factorText)" }
            if ($r.contested) { $last += ' †'; $con = $true }
            $o.Add("| $($r.name) | $tried | $(& $count $r.csharpFinished) | $($r.csharpCpu) | $($r.panglossCpu) | $last |")
        }
    }
    $o.Add('')
    $o.Add('**How to read the numbers**')
    $o.Add('')
    $loads = @($Headline.columns | ForEach-Object { $_.rows } | Where-Object { "$($_.loadMs)" -ne '' } | ForEach-Object { [double]$_.loadMs })
    $load = ''
    if ($loads.Count) {
        $max = ($loads | Measure-Object -Maximum).Maximum
        $within = if ($max -lt 500) { 'under half a second' } else { "at most $([math]::Ceiling($max / 1000)) s" }
        $load = " PanGloss loads each of these grammars in $within."
    }
    $core = ([int]$m.cpus * [int]$m.limitMinutes * 60).ToString('N0', [Globalization.CultureInfo]::InvariantCulture)
    $o.Add("- **Processor time** is the work of all processor cores added up: $($m.cpus) cores busy for $($m.limitMinutes) minutes are $core seconds. It covers parsing only; loading the grammar is left out on both sides.$load")
    $o.Add("- **C# had $($m.limitMinutes) minutes, $($m.cpus) cores and $($m.memoryCapGB) GB of memory for each grammar.** `"N of M`" means that it had started N words when its time or memory ran out. PanGloss is timed on those same words. C# had not finished all of them, so the true difference is larger: **at least**.")
    $o.Add('- **"(all)"** means that C# reached the end of the list. Its time is then the sum of its times for the single words.')
    $o.Add("- **PanGloss ran with as many threads as C# had** ($($m.cpus)). Its words are repeated, the whole list at a time, until they take at least 3 seconds of processor time, and the time is divided by the repeats; short runs are the best of three. As a check, the words' share of the counted work of the whole list must agree within 30%, or there is no figure.")
    $o.Add("- **Words that C# did not finish** $($m.erroredNote) PanGloss finishes at least as many words in every row with a figure.")
    $o.Add('- **Same answers:** the known differences between the two parsers are listed in [docs/divergences](https://github.com/sillsdev/PanGloss/blob/main/docs/divergences/README.md).')
    $o.Add('- Factors are rounded down to two figures.')
    if ($con) { $o.Add('- † Other programs made the machine busier during this run.') }
    $o.Add('')
    $keep = @($m.notes) -join ' '
    $lead = if ($keep) { "**What to keep in mind:** $keep " } else { '' }
    $o.Add("$($lead)$($m.date), harness ``$($m.harness)``, $($m.machine). Data: [``$($m.resultsPath)``]($($m.resultsUrl)).")
    ($o -join "`n")
}

function ConvertTo-HeadlineData {
    # The machine-readable form the pitch deck reads.
    param($Headline)
    $m = $Headline.manifest
    [ordered]@{
        date = $m.date; harness = $m.harness; pangloss = $m.pangloss; machine = $m.machine
        limitMinutes = $m.limitMinutes; memoryCapGB = $m.memoryCapGB; cpus = $m.cpus; resultsPath = $m.resultsPath; resultsUrl = $m.resultsUrl; erroredNote = $m.erroredNote; notes = @($m.notes)
        columns = @($Headline.columns)
    } | ConvertTo-Json -Depth 8
}
