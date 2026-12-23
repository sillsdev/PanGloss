. "$PSScriptRoot\_test-harness.ps1"

$tools = (Resolve-Path "$PSScriptRoot\..").Path
$rust = (Resolve-Path "$tools\..").Path
$guards = Join-Path $rust 'crates/pg-repo-guards'

Test-Case 'preland runs the complete CI source-guard target without a filter' {
    $manifest = Get-Content -Raw (Join-Path $guards 'Cargo.toml')
    $workspace = Get-Content -Raw (Join-Path $rust 'Cargo.toml')
    Assert-True ($workspace -match '(?s)default-members\s*=\s*\[[^\]]*"crates/pg-repo-guards"') 'CI runs the default members, so the guard crate must be one'
    Assert-True ($manifest -match '(?s)\[\[test\]\]\s*name = "source_guards"\s*path = "tests/harnesses/source_guards.rs"\s*(?=\[|$)') 'CI must discover an unconditional source_guards target'
    $tokens = $null
    $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path $tools 'preland.ps1'), [ref]$tokens, [ref]$errors)
    Assert-Equal 0 $errors.Count 'preland must parse'
    $calls = @($ast.FindAll({ param($node)
        $node -is [Management.Automation.Language.CommandAst] -and
        $node.GetCommandName() -eq 'Invoke-PrelandPg' -and
        $node.Extent.Text.Contains("'pg-repo-guards'")
    }, $true))
    Assert-Equal 1 $calls.Count 'preland must invoke the CI source-guard target exactly once'
    Assert-Equal '-PgArgs' $calls[0].CommandElements[1].Extent.Text
    $args = $calls[0].CommandElements[2].SafeGetValue()
    Assert-Equal '-Mode,test,-Package,pg-repo-guards' ($args -join ',') 'preland must execute every source guard without filtering'
    $parent = $calls[0].Parent
    $conditions = @()
    while ($parent) {
        if ($parent -is [Management.Automation.Language.IfStatementAst]) {
            $conditions += @($parent.Clauses | ForEach-Object { $_.Item1.Extent.Text })
        }
        $parent = $parent.Parent
    }
    Assert-Equal "Add-ReusedPass 'source-guards',`$compiles" ($conditions -join ',') 'only a pass on this same tree, or a failed compile, may stop the source guards running'
}

Test-Case 'CI and preland share every registered source-guard module' {
    $harness = Get-Content -Raw (Join-Path $guards 'tests/harnesses/source_guards.rs')
    $modules = @([regex]::Matches($harness, '#\[path = "\.\./([^"/]+\.rs)"\]\s*mod (\w+);'))
    Assert-True ($modules.Count -ge 5) 'the shared target must retain the source and dependency guards'
    $registered = @($modules | ForEach-Object { $_.Groups[1].Value })
    $onDisk = @(Get-ChildItem -LiteralPath (Join-Path $guards 'tests') -Filter '*.rs' -File | ForEach-Object Name)
    Assert-Equal (($onDisk | Sort-Object) -join ',') (($registered | Sort-Object) -join ',') 'every guard file must be registered in the harness'
    $all = Get-Content -Raw (Join-Path $rust 'crates/pg-cli/tests/harnesses/all.rs')
    foreach ($module in $modules) {
        $file = $module.Groups[1].Value
        Assert-True (Test-Path (Join-Path $guards "tests/$file")) "missing guard source: $file"
        Assert-False ($all.Contains("../$file")) "guard duplicated in the general harness: $file"
    }
    Assert-True ($harness.Contains('../fixture_pins_never_self_skip.rs')) 'the guard missed by preland in #336 must run'
}

Write-TestSummary
