<#
  .DESCRIPTION
  Covers the preland pass receipt (rust/tools/_preland-receipt.ps1): a rerun on the same clean head skips, a dirty tree
  has no key, a failed run is never recorded, a different flag or tool hash is a different key, the store is bounded,
  and pg.ps1 wires the check before admission, honours -Force, and logs no row from the outer process.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_preland-receipt.ps1"

$work = New-TestTempDir
$repo = Join-Path $work 'repo'
New-Item -ItemType Directory -Force -Path $repo | Out-Null
& git -C $repo init -q 2>&1 | Out-Null
& git -C $repo config user.email t@example.invalid
& git -C $repo config user.name t
Set-Content (Join-Path $repo 'a.txt') 'one'
& git -C $repo add -A
& git -C $repo commit -q -m one 2>&1 | Out-Null
$store = Join-Path $work 'store/receipts.json'

Test-Case 'a rerun on the same clean head finds the passed receipt' {
    $key = Get-PrelandReceiptKey -RepoRoot $repo
    Assert-True ($null -ne $key) 'clean tree has a key'
    Assert-True ($null -eq (Find-PrelandReceipt -Key $key -Store $store)) 'nothing recorded yet'
    Assert-True (Save-PrelandReceipt -Key $key -ExitCode 0 -Store $store) 'pass recorded'
    $found = Find-PrelandReceipt -Key (Get-PrelandReceiptKey -RepoRoot $repo) -Store $store
    Assert-True ($null -ne $found) 'second run skips'
    Assert-Equal ((& git -C $repo rev-parse HEAD | Out-String).Trim()) $found.head
}

Test-Case 'a dirty tree has no key, tracked or untracked' {
    Set-Content (Join-Path $repo 'a.txt') 'two'
    Assert-True ($null -eq (Get-PrelandReceiptKey -RepoRoot $repo)) 'tracked change'
    & git -C $repo checkout -q -- a.txt
    Set-Content (Join-Path $repo 'new.txt') 'x'
    Assert-True ($null -eq (Get-PrelandReceiptKey -RepoRoot $repo)) 'untracked file'
    Remove-Item (Join-Path $repo 'new.txt')
    Assert-True ($null -ne (Get-PrelandReceiptKey -RepoRoot $repo)) 'clean again'
}

Test-Case 'a failed run is never recorded' {
    $s = Join-Path $work 'fail/receipts.json'
    $key = Get-PrelandReceiptKey -RepoRoot $repo -Full
    Assert-True (-not (Save-PrelandReceipt -Key $key -ExitCode 42 -Store $s)) 'exit 42 not recorded'
    Assert-True ($null -eq (Find-PrelandReceipt -Key $key -Store $s)) 'not found'
}

Test-Case 'a different flag, base or new head is a different key' {
    $plain = Get-PrelandReceiptKey -RepoRoot $repo
    Assert-True ($plain -ne (Get-PrelandReceiptKey -RepoRoot $repo -Full)) '-Full'
    Assert-True ($plain -ne (Get-PrelandReceiptKey -RepoRoot $repo -All)) '-All'
    Assert-True ($plain -ne (Get-PrelandReceiptKey -RepoRoot $repo -Base origin/other)) '-Base'
    Set-Content (Join-Path $repo 'a.txt') 'three'
    & git -C $repo commit -q -am three 2>&1 | Out-Null
    $next = Get-PrelandReceiptKey -RepoRoot $repo
    Assert-True ($plain -ne $next) 'new head'
    Assert-True ($null -eq (Find-PrelandReceipt -Key $next -Store $store)) 'new head runs normally'
}

Test-Case 'the store keeps the newest 200 entries and a disabled store records nothing' {
    $s = Join-Path $work 'big/receipts.json'
    1..205 | ForEach-Object { $null = Save-PrelandReceipt -Key "k$_|x" -ExitCode 0 -Store $s }
    $all = @(Read-PrelandReceipts -Store $s)
    Assert-Equal 200 $all.Count
    Assert-Equal 'k205|x' $all[-1].key
    Assert-Equal 'k6|x' $all[0].key
    Assert-True ($null -eq (Get-PrelandReceiptStore -Override 'off')) 'off'
    Assert-True (-not (Save-PrelandReceipt -Key 'k|x' -ExitCode 0 -Store $null)) 'no store'
}

Test-Case 'pg.ps1 checks the receipt before admission, honours -Force, and the outer run logs no row' {
    $pg = Get-Content -Raw "$PSScriptRoot\..\pg.ps1"
    Assert-True ($pg -match '(?s)Find-PrelandReceipt.{0,300}already passed.{0,1200}Invoke-PgUnderStileRun') 'check precedes admission'
    Assert-True ($pg -match '-not \$Force -and \$env:PANGLOSS_ADMITTED') '-Force skips the check'
    Assert-True ($pg -match '(?s)Save-PgRunReceipt -ExitCode \$prelandCode.{0,300}Complete-PrelandReceipt') 'pass recorded after the run'
    Assert-True ($pg -match '(?s)\$wrapped = Invoke-PgUnderStileRun[^\r\n]*\r?\n\s*if \(\$null -ne \$wrapped\) \{.{0,400}exit \$wrapped \}') 'outer exits without a receipt row, after saving its report'
}

Test-Case 'a changed scope environment is a different key and does not skip' {
    $s = Join-Path $work 'env/receipts.json'
    $old = $env:PANGLOSS_CONFORMANCE_SCOPE
    try {
        $env:PANGLOSS_CONFORMANCE_SCOPE = $null
        $k1 = Get-PrelandReceiptKey -RepoRoot $repo
        $null = Save-PrelandReceipt -Key $k1 -ExitCode 0 -Store $s
        $env:PANGLOSS_CONFORMANCE_SCOPE = 'one-fixture'
        $k2 = Get-PrelandReceiptKey -RepoRoot $repo
        Assert-True ($k1 -ne $k2) 'scope changes the key'
        Assert-True ($null -eq (Find-PrelandReceipt -Key $k2 -Store $s)) 'runs normally'
    } finally { $env:PANGLOSS_CONFORMANCE_SCOPE = $old }
}

Test-Case 'a moved base sha is a different key' {
    $k1 = Get-PrelandReceiptKey -RepoRoot $repo -Base HEAD
    Set-Content (Join-Path $repo 'a.txt') 'four'
    & git -C $repo commit -q -am four 2>&1 | Out-Null
    & git -C $repo branch -f basebr HEAD~1 2>&1 | Out-Null
    $b1 = Get-PrelandReceiptKey -RepoRoot $repo -Base basebr
    & git -C $repo branch -f basebr HEAD 2>&1 | Out-Null
    Assert-True ($b1 -ne (Get-PrelandReceiptKey -RepoRoot $repo -Base basebr)) 'base moved'
}

Test-Case 'a tree edited mid-run leaves no receipt, an unchanged one does' {
    $s = Join-Path $work 'mid/receipts.json'
    $start = Get-PrelandReceiptKey -RepoRoot $repo
    Set-Content (Join-Path $repo 'a.txt') 'edited during the run'
    $end = Get-PrelandReceiptKey -RepoRoot $repo
    $why = Complete-PrelandReceipt -StartKey $start -EndKey $end -ExitCode 0 -Store $s
    Assert-True ($why -match 'changed during the run') 'says why'
    Assert-True (-not (Test-Path $s)) 'no receipt file'
    & git -C $repo checkout -q -- a.txt
    $end = Get-PrelandReceiptKey -RepoRoot $repo
    Assert-True ($null -eq (Complete-PrelandReceipt -StartKey $start -EndKey $end -ExitCode 0 -Store $s)) 'unchanged records'
    Assert-True ($null -ne (Find-PrelandReceipt -Key $start -Store $s)) 'found'
}

Write-TestSummary
