# Every PowerShell script under rust/tools must parse: a test that dot-sources only a helper does not notice a broken entry script.
. "$PSScriptRoot/_test-harness.ps1"

Test-Case 'every rust/tools/*.ps1 parses without error' {
    $bad = @()
    foreach ($f in Get-ChildItem (Join-Path $PSScriptRoot '..') -Filter '*.ps1' -File) {
        $tokens = $null; $errors = $null
        [void][System.Management.Automation.Language.Parser]::ParseFile($f.FullName, [ref]$tokens, [ref]$errors)
        foreach ($e in $errors) { $bad += "$($f.Name) line $($e.Extent.StartLineNumber): $($e.Message)" }
    }
    Assert-Equal 0 $bad.Count ($bad -join '; ')
}

Write-TestSummary
