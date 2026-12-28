# Builds the published speed table from the committed run outputs. Dot-sourced by update-numbers.ps1 and headline.tests.ps1.
# Every figure is decided by Get-SpeedFigure in claim.ps1; this file only reads files and formats text.
. (Join-Path $PSScriptRoot 'claim.ps1')

function Get-Headline {
    # $Results: a results folder holding headline.json (the manifest) and the run folders it names, each with a results.csv.
    # -Publish throws on anything that must not reach a published table: a run of another version or core count, or of a
    # shortened word list, and a cell without a figure. -AllowMissing lets such cells through as "no claim". A column
    # marked optional instead leaves them out and names them.
    param([Parameter(Mandatory)][string]$Results, [switch]$Publish, [switch]$AllowMissing)
    $m = Get-Content -Raw -LiteralPath (Join-Path $Results 'headline.json') | ConvertFrom-Json
    $csvs = @{}
    $refused = [System.Collections.Generic.List[string]]::new()
    $columns = foreach ($c in $m.columns) {
        $optional = [bool]($c.PSObject.Properties['optional'] -and $c.optional)
        $grammars = if ($c.PSObject.Properties['grammars']) { $c.grammars } else { $m.grammars }
        $rows = foreach ($g in $grammars) {
            $dir = $c.sources.$g
            if (-not $dir) { throw "headline.json: no source run for $g under $($c.key)" }
            if (-not $csvs.ContainsKey($dir)) {
                $csv = Join-Path $Results $dir 'results.csv'
                # A run that was killed or never started has no folder.
                $csvs[$dir] = @(if (-not $Publish -or (Test-Path -LiteralPath $csv)) { Import-Csv -LiteralPath $csv })
            }
            $mine = @($csvs[$dir] | Where-Object { $_.grammar -eq $g })
            $cmp = @($mine | Where-Object { $_.row -eq 'comparator' }) | Select-Object -First 1
            $po = @($mine | Where-Object { $_.row -eq 'parse-only' }) | Select-Object -First 1
            $figure = Get-SpeedFigure $cmp $po
            if ($Publish -and $cmp) {
                $where = "$($c.key)/$g ($dir/results.csv)"
                if ($cmp.version -ne $c.version) { throw "$where compared version $($cmp.version), the column says $($c.version)" }
                if ($po -and $po.version -ne $m.pangloss) { throw "$where ran PanGloss $($po.version), headline.json says $($m.pangloss)" }
                foreach ($row in @($cmp, $po | Where-Object { $_ })) { if ([int]$row.cpus -ne [int]$m.cpus) { throw "$where ran on $($row.cpus) cores, headline.json says $($m.cpus)" } }
                $lists = if ($c.PSObject.Properties['words']) { $c.words } else { $m.words }
                if ([int]$cmp.words_total -ne [int]$lists.$g) { throw "$where ran a list of $($cmp.words_total) words, headline.json says $($lists.$g)" }
            }
            $has = { param($row, $name) if ($row) { Get-RowValue $row $name } }
            $name = if ($m.PSObject.Properties['names'] -and $m.names.PSObject.Properties[$g]) { $m.names.$g } else { $g }
            $skipped = if ($po -and $figure.Claim) { [int]$po.words_attempted - [int]$po.words_finished } else { 0 }
            [pscustomobject]@{
                grammar = $g; name = $name; run = $dir; claim = $figure.Claim; reason = $figure.Reason; atLeast = $figure.AtLeast
                wordsTotal = & $has $cmp 'words_total'; wordsTried = & $has $cmp 'words_attempted'; csharpFinished = & $has $cmp 'words_finished'
                csharpTime = Format-Time (& $has $cmp 'parse_ms'); panglossTime = if ($po) { Format-Time $po.parse_ms } else { '-' }
                factor = $figure.Factor; factorText = if ($figure.Claim) { Format-Factor $figure.Factor } else { $null }
                loadMs = & $has $po 'load_ms'; skipped = $skipped
                csharpCpuMs = & $has $cmp 'cpu_ms'; panglossCpuMs = & $has $po 'cpu_ms'
                errored = [double](ConvertTo-Number (& $has $cmp 'words_errored')) -gt 0
                contested = [bool](@($cmp, $po | Where-Object { $_ -and (Test-RowFlag $_ 'contested') }).Count)
            }
        }
        if ($Publish) {
            $without = @($rows | Where-Object { -not $_.claim } | ForEach-Object { "$($c.key) (HermitCrab $($c.version)) $($_.grammar): $($_.reason)" })
            if ($optional) {
                foreach ($w in $without) { Write-Host "LEFT OUT $w" }
                $rows = @($rows | Where-Object { $_.claim })
                if (-not $rows.Count) { continue }
            } else {
                foreach ($w in $without) { $refused.Add($w) }
                if (-not @($rows | Where-Object { $_.claim }).Count) { throw "column $($c.key) has no figure: $($without -join '; ')" }
            }
        }
        [pscustomobject]@{ key = $c.key; label = $c.label; version = $c.version; rows = @($rows) }
    }
    foreach ($w in $refused) { Write-Host "$(if ($AllowMissing) { 'ALLOWED without a figure' } else { 'REFUSED' }) $w" }
    if ($refused.Count -and -not $AllowMissing) { throw "$($refused.Count) cell(s) have no figure; nothing was written (publish anyway with --allow-missing): $($refused -join '; ')" }
    [pscustomobject]@{ manifest = $m; columns = @($columns) }
}

function ConvertTo-HeadlineMarkdown {
    param($Headline)
    $m = $Headline.manifest
    $o = [System.Collections.Generic.List[string]]::new()
    $o.Add("PanGloss $($m.pangloss) against the C# HermitCrab, the parser it is a port of. Both read the same words with the same grammars. **Each had $($m.cpus) processor cores.**")
    $con = $false
    $count = { param($v) if ("$v" -eq '') { '-' } else { ([int]$v).ToString('N0', [Globalization.CultureInfo]::InvariantCulture) } }
    foreach ($col in $Headline.columns) {
        $o.Add(''); $o.Add("**Against HermitCrab $($col.version)** ($($col.label))"); $o.Add('')
        $o.Add("| Grammar | Words tried | C# finished | C#, $($m.cpus) cores | PanGloss, $($m.cpus) cores | PanGloss is faster by |"); $o.Add('|---|---:|---:|---:|---:|---:|')
        foreach ($r in @($col.rows | Sort-Object -Stable -Descending { if ($_.claim) { $_.factor } else { -1 } })) {
            $tried = if ("$($r.wordsTried)" -eq '') { '-' } elseif ("$($r.wordsTried)" -eq "$($r.wordsTotal)") { "$(& $count $r.wordsTried) (all)" } else { "$(& $count $r.wordsTried) of $(& $count $r.wordsTotal)" }
            $last = if (-not $r.claim) { "no claim: $($r.reason)" } elseif ($r.atLeast) { "at least $($r.factorText)" } else { $r.factorText }
            if ($r.contested) { $last += ' †'; $con = $true }
            $o.Add("| $($r.name) | $tried | $(& $count $r.csharpFinished) | $($r.csharpTime) | $($r.panglossTime) | $last |")
        }
    }
    $o.Add('')
    $o.Add('**How to read the numbers**')
    $o.Add('')
    $all = @($Headline.columns | ForEach-Object { $_.rows })
    $loads = @($all | Where-Object { "$($_.loadMs)" -ne '' } | ForEach-Object { [double]$_.loadMs })
    $load = ''
    if ($loads.Count) {
        $max = ($loads | Measure-Object -Maximum).Maximum
        $within = if ($max -lt 500) { 'under half a second' } else { "at most $([math]::Ceiling($max / 1000)) s" }
        $load = " PanGloss loads each of these grammars in $within."
    }
    $o.Add("- **The times cover parsing only.** Loading the grammar is left out on both sides.$load")
    $o.Add("- **Both had $($m.cpus) processor cores.** Each time is the time that passed while the parser worked through the words.")
    $o.Add("- **C# had $($m.limitMinutes) minutes and $($m.memoryCapGB) GB of memory for each grammar.** `"N of M`" means that it had started N words when its time or memory ran out. PanGloss is timed on those same N words. Where C# stopped with words left, the true difference is larger: **at least**. `"(all)`" means that C# started every word of the list.")
    $o.Add('- **PanGloss times** are one pass over those words, the median of five runs (one run when it takes over a minute). There is no figure where the five differ by more than 30%.')
    if ("$($m.erroredNote)") { $o.Add("- **Words that C# did not finish** $($m.erroredNote)") }
    $skips = [ordered]@{}
    foreach ($r in $all) { if ($r.skipped -gt 0 -and $r.skipped -gt [int]$skips[$r.name]) { $skips[$r.name] = $r.skipped } }
    $which = ''
    if ($skips.Count) { $which = ' (' + (($skips.Keys | ForEach-Object { "$($skips[$_].ToString('N0', [Globalization.CultureInfo]::InvariantCulture)) in $_" }) -join ', ') + ')' }
    $o.Add("- **PanGloss reached no limit** in any row with a figure. The only words it did not parse have letters that the grammar does not define$which. C# does not parse those either.")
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
        method = 'elapsed-parse'; date = $m.date; harness = $m.harness; pangloss = $m.pangloss; machine = $m.machine
        limitMinutes = $m.limitMinutes; memoryCapGB = $m.memoryCapGB; cpus = $m.cpus; resultsPath = $m.resultsPath; resultsUrl = $m.resultsUrl; erroredNote = $m.erroredNote; notes = @($m.notes)
        columns = @($Headline.columns)
    } | ConvertTo-Json -Depth 8
}
