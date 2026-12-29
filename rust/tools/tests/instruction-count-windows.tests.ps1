<#
  .DESCRIPTION
  Covers: the refusals and arithmetic of rust/tools/instruction-count-windows.ps1 and the trace tally of its python half.
  Starts no trace and no scheduled task.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\instruction-count-windows.ps1"

$profileText = [IO.File]::ReadAllText($PmcProfile)
$good = @(Get-PmcTaskSpecs)
function New-Report([hashtable]$Change = @{}) {
    $r = @{ rc = 0; events_lost = 0; buffers_lost = 0; callback_errors = 0; switches = 9; counters = 1; gaps_on_target = 0
        instructions = [PSCustomObject]@{ '1' = 5; '2' = 7 }
    }
    foreach ($k in $Change.Keys) { $r[$k] = $Change[$k] }
    return [PSCustomObject]$r
}

Test-Case 'dot-sourcing keeps the helpers of instruction-count.ps1' {
    Assert-True ((Get-WordListProblem -Lines @("a`tb")) -match 'TAB')
    Assert-True ([bool](Get-Command Get-ReadingsProblem))
}

Test-Case 'missing or changed tasks and profile are refused' {
    Assert-Equal $null (Get-PmcSetupProblem -Tasks $good -Installed $profileText.Replace("`n", "`r`n") -Expected $profileText)
    Assert-True ((Get-PmcSetupProblem -Installed $profileText -Expected $profileText) -match 'not registered')
    $other = @($good[0], [PSCustomObject]@{ Name = $good[1].Name; Arguments = '-cancel' })
    Assert-True ((Get-PmcSetupProblem -Tasks $other -Installed $profileText -Expected $profileText) -match 'expected')
    Assert-True ((Get-PmcSetupProblem -Tasks $good -Installed '' -Expected $profileText) -match 'missing')
    Assert-True ((Get-PmcSetupProblem -Tasks $good -Installed '<x/>' -Expected $profileText) -match 'differs')
}

Test-Case 'the profile records the one counter the reader takes' {
    $counters = @(([xml]$profileText).SelectNodes('//HardwareCounter/Counters/Counter'))
    Assert-Equal 'InstructionRetired' (($counters | ForEach-Object Value) -join ',')
}

Test-Case 'an intact trace passes; lost events, no counter, gaps, a missed or shared pid are refused' {
    Assert-Equal $null (Get-TraceProblem -Report (New-Report) -Pids 1, 2)
    Assert-True ((Get-TraceProblem -Report (New-Report @{ events_lost = 3 }) -Pids 1) -match 'lost events')
    Assert-True ((Get-TraceProblem -Report (New-Report @{ buffers_lost = 1 }) -Pids 1) -match 'lost events')
    Assert-True ((Get-TraceProblem -Report (New-Report @{ counters = 0 }) -Pids 1) -match 'not available')
    Assert-True ((Get-TraceProblem -Report (New-Report @{ gaps_on_target = 1 }) -Pids 1) -match 'gap')
    Assert-True ((Get-TraceProblem -Report (New-Report @{ callback_errors = 1 }) -Pids 1) -match 'could not be processed')
    Assert-True ((Get-TraceProblem -Report (New-Report) -Pids 1, 3) -match 'no instructions')
    Assert-True ((Get-TraceProblem -Report (New-Report) -Pids 1, 1) -match 'same process id')
}

Test-Case 'the known loop passes within 1% of its length and is refused outside it' {
    Assert-Equal $null (Get-KnownLoopProblem -Short 2.1e9 -Long 6.102e9)
    Assert-True ((Get-KnownLoopProblem -Short 2.1e9 -Long 6.2e9) -match 'does not count')
}

Test-Case 'the parse is the full run minus the empty run of its round, refused where the load swamps it' {
    Assert-Equal '90;92' ((Get-NetCounts -Full 100, 103 -Empty 10, 11 -MaxRatio 8) -join ';')
    foreach ($case in @(@(10, 10, 'no parse'), @(100, 90, 'MaxLoadRatio'))) {
        $said = ''
        try { Get-NetCounts -Full $case[0] -Empty $case[1] -MaxRatio 8 | Out-Null } catch { $said = $_.Exception.Message }
        Assert-True ($said -match $case[2]) $said
    }
}

Test-Case 'a run off Windows says so, exits 2 and prints no figure' -LinuxOnly 'on Windows it would start a real count' -Body {
    $out = (& pwsh -NoProfile -File "$PSScriptRoot\..\instruction-count-windows.ps1" -Before a -After b -Grammar g -Words w 2>&1) -join "`n"
    Assert-Equal 2 $LASTEXITCODE
    Assert-True ($out -match 'REFUSED: the hardware counters need Windows') $out
    Assert-False ($out -match 'change')
}

Test-Case 'the tally counts only the last process of a pid, per thread switched in and out, and records gaps' {
    $python = if (Get-Command python3 -ErrorAction SilentlyContinue) { 'python3' } else { 'python' }
    $code = @'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("t", sys.argv[1])
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
t = m.Tally([7])
t.process_start(7); t.thread_start(7, 100)
t.cswitch(0, 100, 1, (0,)); t.cswitch(0, 1, 100, (40,))
t.process_start(7); t.thread_start(7, 100); t.thread_start(9, 200)
t.cswitch(0, 100, 1, (50,)); t.cswitch(0, 200, 100, (80,)); t.cswitch(0, 100, 200, (500,))
t.cswitch(0, 1, 100, (505,))
r = t.report()
print(r["instructions"]["7"], r["gaps_on_target"])
t.cswitch(0, 1, 100, (600,))
print(t.report()["gaps_on_target"])
'@
    $out = $code | & $python -I - "$PSScriptRoot/../instruction-count-windows.py"
    Assert-Equal '35 0;1' ($out -join ';')
}

Write-TestSummary
