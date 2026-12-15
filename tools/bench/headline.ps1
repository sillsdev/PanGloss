# Builds the published headline from the committed run outputs. Dot-sourced by update-numbers.ps1 and headline.tests.ps1.
# Every figure is decided by Get-HeadlineRow in claim.ps1; this file only reads files and formats text.
. (Join-Path $PSScriptRoot 'claim.ps1')

function Get-Headline {
    # $Results: a results folder holding headline.json (the manifest) and the run folders it names, each with a results.csv.
    param([Parameter(Mandatory)][string]$Results)
    $m = Get-Content -Raw -LiteralPath (Join-Path $Results 'headline.json') | ConvertFrom-Json
    $csvs = @{}
    $columns = foreach ($c in $m.columns) {
        $rows = foreach ($g in $m.grammars) {
            $dir = $c.sources.$g
            if (-not $dir) { throw "headline.json: no source run for $g under $($c.key)" }
            if (-not $csvs.ContainsKey($dir)) { $csvs[$dir] = @(Import-Csv -LiteralPath (Join-Path $Results $dir 'results.csv')) }
            $mine = @($csvs[$dir] | Where-Object { $_.grammar -eq $g })
            $h = Get-HeadlineRow $mine
            [pscustomobject]@{ grammar = $g; run = $dir; result = $h }
        }
        [pscustomobject]@{ key = $c.key; label = $c.label; version = $c.version; rows = @($rows) }
    }
    [pscustomobject]@{ manifest = $m; columns = @($columns) }
}

function Format-HeadlineCells($h) {
    # Returns the three cells as text, or $null when there is no claim.
    if (-not $h.Claim) { return $null }
    $c = $h.Cmp; $p = $h.Pg
    $mach = '{0:N0} words in {1}' -f [int]$c.words_finished, (Format-Seconds ([double]$c.wall_ms))
    if ($h.Stop) { $mach += " ($($h.Stop))" }
    if ($h.Errored) { $mach += ' ‡' }
    if ($h.Contested) { $mach += ' †' }
    $pgText = '{0:N0} words in {1}' -f [int]$p.words_finished, (Format-Seconds ([double]$p.wall_ms))
    $x = '{0:N0}x' -f $h.Factor
    if ($h.ZeroWords) { $x += ' §' }
    @($mach, $pgText, $x)
}

function ConvertTo-HeadlineMarkdown {
    param($Headline)
    $m = $Headline.manifest
    $o = [System.Collections.Generic.List[string]]::new()
    $o.Add("Harness ``$($m.harness)``, $($m.date). $($m.machine). $($m.limitMinutes)-minute limit per engine, $($m.memoryCapGB) GB memory cap, $($m.cpus) CPUs. HermitCrab for every grammar. PanGloss $($m.pangloss).")
    $o.Add('')
    $o.Add('Total wall time, grammar loading included. PanGloss is timed on exactly the words the Machine run attempted and finished at least as many. "Faster" is rounded down.')
    $used = @{ err = $false; con = $false; zero = $false }
    foreach ($col in $Headline.columns) {
        $o.Add(''); $o.Add("**$($col.label)** (HermitCrab $($col.version))"); $o.Add('')
        $o.Add('| grammar | Machine | PanGloss, same words | PanGloss faster by at least |'); $o.Add('|---|---|---|---:|')
        foreach ($r in $col.rows) {
            $cells = Format-HeadlineCells $r.result
            if ($null -eq $cells) { $o.Add("| $($r.grammar) | no claim: $($r.result.Reason) | | |"); continue }
            if ($r.result.Errored) { $used.err = $true }; if ($r.result.Contested) { $used.con = $true }; if ($r.result.ZeroWords) { $used.zero = $true }
            $o.Add("| $($r.grammar) | $($cells[0]) | $($cells[1]) | $($cells[2]) |")
        }
    }
    $o.Add('')
    $o.Add('Read with these:')
    $o.Add('')
    foreach ($n in $m.notes) { $o.Add("- $n") }
    if ($used.err) { $o.Add("- ‡ $($m.erroredNote)") }
    if ($used.con) { $o.Add('- † Other load on the machine rose while this Machine row ran (a contested row).') }
    if ($used.zero) { $o.Add('- § Machine finished 0 words, so this is a ratio of times, not of work done.') }
    $o.Add("- Run data and the manifest that picks each row: [$($m.resultsPath)]($($m.resultsUrl)).")
    ($o -join "`n")
}

function ConvertTo-HeadlineData {
    # The machine-readable form the pitch deck reads.
    param($Headline)
    $m = $Headline.manifest
    [ordered]@{
        date = $m.date; harness = $m.harness; pangloss = $m.pangloss; machine = $m.machine
        limitMinutes = $m.limitMinutes; memoryCapGB = $m.memoryCapGB; cpus = $m.cpus; resultsPath = $m.resultsPath; resultsUrl = $m.resultsUrl; erroredNote = $m.erroredNote; notes = @($m.notes)
        columns = @($Headline.columns | ForEach-Object {
            [ordered]@{ key = $_.key; label = $_.label; version = $_.version; rows = @($_.rows | ForEach-Object {
                $cells = Format-HeadlineCells $_.result
                [ordered]@{
                    grammar = $_.grammar; run = $_.run; claim = [bool]$_.result.Claim; reason = $_.result.Reason
                    machine = if ($cells) { $cells[0] } else { $null }; pangloss = if ($cells) { $cells[1] } else { $null }
                    factor = if ($cells) { [double]$_.result.Factor } else { $null }; factorText = if ($cells) { $cells[2] } else { $null }
                    errored = [bool]$_.result.Errored; contested = [bool]$_.result.Contested; zeroWords = [bool]$_.result.ZeroWords
                }
            }) }
        })
    } | ConvertTo-Json -Depth 8
}
