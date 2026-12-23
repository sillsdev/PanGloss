. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$pgScript = Get-Content -Raw -LiteralPath (Join-Path $repoRoot 'rust\tools\pg.ps1')

Test-Case 'the local clippy invocation denies warnings over every target and example feature' {
    $inv = @(Get-ClippyInvocation -ExamplePackages @('pg-foma', 'pg-cli'))
    Assert-Equal 'clippy' $inv[0] 'clippy must be the cargo verb'
    Assert-Contains $inv '--all-targets' 'tests and examples must be linted'
    Assert-Contains $inv '--workspace' 'a run that names no package lints every member'
    Assert-Contains $inv 'pg-foma/examples,pg-cli/examples,pg-conformance-fixtures/conformance-adapter' 'every examples and gated feature must be on'
    $sep = [array]::IndexOf($inv, '--')
    Assert-True ($sep -gt 0) 'clippy flags must follow a -- separator'
    Assert-Equal '-D warnings' (($inv[($sep + 1)..($inv.Count - 1)]) -join ' ') 'warnings must be denied, last'
}

Test-Case 'a narrowed clippy run keeps only that package''s examples feature' {
    $inv = @(Get-ClippyInvocation -Package 'pg-cli' -ExamplePackages @('pg-foma', 'pg-cli'))
    Assert-Contains $inv 'pg-cli/examples' 'the narrowed package keeps its examples feature'
    Assert-False ($inv -contains 'pg-foma/examples,pg-cli/examples') 'other packages'' features must be dropped'
    Assert-False ($inv -contains '--workspace') 'a narrowed run must not lint the whole workspace'
    Assert-Equal '-D' $inv[-2] 'extra args must not displace -D warnings from the end'
}

Test-Case 'a clippy run narrowed to several packages names each and keeps only their features' {
    $inv = @(Get-ClippyInvocation -Package @('pg-cli', 'pg-service') -ExamplePackages @('pg-foma', 'pg-cli'))
    Assert-Contains $inv 'pg-cli/examples' 'only the named packages'' features'
    Assert-False ($inv -contains '--workspace') 'a narrowed run must not lint the whole workspace'
    Assert-Equal 'pg-cli pg-service' (($inv | Select-String -SimpleMatch '-p' -Context 0, 1 | ForEach-Object { $_.Context.PostContext }) -join ' ')
}

Test-Case 'pg.ps1 lints the affected packages on an -Affected run and the whole workspace otherwise' {
    $ast = [System.Management.Automation.Language.Parser]::ParseInput($pgScript, [ref]$null, [ref]$null)
    $code = foreach ($start in @('$lintPackages = @($Package)', 'if ($Affected) {', "if (`$Mode -in @('build', 'test'")) {
        $ast.Find({ param($n) $n -is [System.Management.Automation.Language.StatementAst] -and $n.Extent.Text.StartsWith($start) }, $true).Extent.Text
    }
    $lint = {
        param([bool]$Affected, $Scope)
        function Get-WorkspacePackages { }
        function Get-ChangedPaths { }
        function Get-AffectedScope { $Scope }
        $Mode = 'test'; $Package = ''; $ExtraArgs = @(); $useNextest = $true; $HygieneBootstrap = $false
        . ([scriptblock]::Create($code -join "`n")) 6>$null
        $lintArgs -join ' '
    }
    $narrow = [pscustomobject]@{ Global = $false; Changed = @('pg-cli'); Test = @('pg-cli', 'pg-service') }
    Assert-True ((& $lint $true $narrow) -match '-p pg-cli -p pg-service') 'an -Affected run lints what it tests'
    foreach ($whole in @((& $lint $false $null), (& $lint $true ([pscustomobject]@{ Global = $true })))) {
        Assert-True ($whole -match '--workspace' -and $whole -notmatch ' -p ') "a full run lints the workspace: $whole"
    }
}

Test-Case 'extra args go before the -- separator so they reach cargo, not clippy' {
    $inv = @(Get-ClippyInvocation -ExtraArgs @('--locked') -ExamplePackages @())
    Assert-True ([array]::IndexOf($inv, '--locked') -lt [array]::IndexOf($inv, '--')) '--locked must precede --'
}

Test-Case 'the local clippy gate matches the clippy command CI runs' {
    $gates = Get-Content -Raw -LiteralPath (Join-Path $repoRoot '.github\workflows\rust-gates.yml')
    $ciLine = [regex]::Match($gates, '(?m)^\s*run:\s*(cargo clippy .+)$').Groups[1].Value
    Assert-True $ciLine 'rust-gates.yml must contain a cargo clippy run line'
    $ciFeatures = [regex]::Match($ciLine, '--features\s+(\S+)').Groups[1].Value -split ',' | Sort-Object
    $localFeatures = @(@(Get-ExampleFeaturePackages | ForEach-Object { "$_/examples" }) + $script:ClippyGatedFeatures) | Sort-Object
    Assert-Equal ($ciFeatures -join ',') ($localFeatures -join ',') 'CI lints every examples feature and every gated one, as the local run does'
    Assert-True ($ciLine -match '--all-targets') 'CI must lint all targets'
    Assert-True ($ciLine -match '--workspace') 'CI must lint every member'
    Assert-True ($ciLine -match '--\s+-D warnings\s*$') 'CI must deny warnings'
}

Test-Case 'check runs clippy and every other cargo mode runs the lint gate first' {
    Assert-True ($pgScript -match "'check'\s*\{\s*#[^\n]*\n\s*\`$cargoArgs = @\(Get-ClippyInvocation") `
        'check mode must build its command from Get-ClippyInvocation'
    Assert-True ($pgScript -match "\`$Mode -in @\('build', 'test', 'corpus-test', 'conformance-test', 'release'\)[^\n]*\n\s*\`$lintArgs = @\(Get-ClippyInvocation") `
        'every other cargo mode must set the lint gate'
    Assert-True ($pgScript -match '\$code = \$script:ExitCodeLint') 'a failed lint gate must exit with ExitCodeLint'
}

Test-Case 'the lint gate passes the selected Cargo features and no runner args' {
    $split = Split-CargoFeatureArgs -ExtraArgs @('--features', 'developer-tools', '-F', 'x', '--features=y', '--all-features', '--no-default-features', '--no-capture', '--', '--features', 'late')
    $lint = @(Get-ClippyInvocation -Package pg-cli -ExtraArgs $split.CargoArgs -ExamplePackages @())
    $selected = [array]::IndexOf($lint, 'developer-tools')
    Assert-True ($selected -gt 0 -and $lint[$selected - 1] -eq '--features') 'the selected feature list must reach clippy'
    foreach ($a in @('-F', '--features=y', '--all-features', '--no-default-features')) { Assert-Contains $lint $a "$a must reach clippy" }
    Assert-False ($lint -contains '--no-capture') 'runner flags cannot reach clippy'
    Assert-False ($lint -contains 'late') 'nothing after the libtest separator reaches clippy'
    Assert-True ([array]::IndexOf($lint, 'developer-tools') -lt [array]::IndexOf($lint, '--')) 'features must precede the -- separator'
}

Test-Case 'pg.ps1 feeds the selected features into the pre-build lint gate' {
    Assert-True ($pgScript -match '\$lintArgs = @\(Get-ClippyInvocation [^\n]*-ExtraArgs @\(\(Split-CargoFeatureArgs -ExtraArgs \$ExtraArgs\)\.CargoArgs\)\)') `
        'the lint gate must receive the features selected for the build/test command'
}

Test-Case 'comment hygiene is fatal in every compile mode' {
    Assert-True ($pgScript -match "(?s)Invoke-CommentHygieneReport -ToolRoot \`$PSScriptRoot\)\)\s*\{.{0,300}exit \`$script:ExitCodeCommentHygiene") `
        'a hygiene violation must exit with ExitCodeCommentHygiene before cargo starts'
    Assert-Equal 40 $script:ExitCodeLint 'lint gate exit code'
    Assert-Equal 41 $script:ExitCodeCommentHygiene 'comment hygiene exit code'
}

Test-Case 'the oversized-file ratchet is fatal in every compile mode with exit 45' {
    Assert-True ($pgScript -match "(?s)oversized-gate\.ps1'\) -RepoRoot \`$repoRoot\s*if \(\`$LASTEXITCODE -ne 0\) \{.{0,400}exit \`$script:ExitCodeOversizedFile") `
        'an oversized-file violation must exit with ExitCodeOversizedFile before cargo starts'
    Assert-Equal 45 $script:ExitCodeOversizedFile 'oversized-file exit code'
}


Test-Case 'the CI lint job runs the doc gate' {
    $workflow = Get-Content -Raw -LiteralPath (Join-Path $repoRoot '.github\workflows\rust-gates.yml')
    Assert-True ($workflow -match '(?m)^\s*run: bash rust/tools/ci-doc-gate\.sh') 'the lint job must run the doc gate'
}

Test-Case '[full-ci] in the title or the full-ci label opts a pull request in, without a labeled trigger' {
    $ci = Get-Content -Raw (Join-Path $PSScriptRoot '..\..\..\.github\workflows\rust-ci.yml')
    Assert-False ($ci -match '(?ms)on:\s*\r?\n\s*pull_request:.*?types:\s*\[[^\]]*\blabeled\b') 'pull_request.types must not include labeled so triage labels never cancel in-flight runs'
    Assert-True ($ci -match "contains\(github\.event\.pull_request\.title,\s*'\[full-ci\]'\)") 'rust-ci.yml must support [full-ci] in PR title'
    Assert-True ($ci -match "contains\(github\.event\.pull_request\.labels\.\*\.name,\s*'full-ci'\)") 'rust-ci.yml must support full-ci PR label'
    Assert-True ($ci -match 'full_ci: \$\{\{ steps\.filter\.outputs\.full_ci \}\}') 'changes job must expose full_ci output'
    Assert-True ($ci -match 'defer_reason: \$\{\{ steps\.filter\.outputs\.defer_reason \}\}') 'changes job must expose defer_reason output'
}

Test-Case 'a default pull request runs lint and the script tests only; full-ci and the merge queue keep every job' -LinuxOnly 'runs the workflow shell' {
    $ci = Get-Content -Raw (Join-Path $PSScriptRoot '../../../.github/workflows/rust-ci.yml')
    Assert-True ($ci -match '(?ms)^( +defer_reason=""\r?\n.*?)^ +\{\r?\n +echo "code=') 'the deferral step'
    $step = $Matches[1]
    $jobs = 'lint', 'test', 'fst', 'conformance', 'containment', 'wasm', 'windows', 'scripts'
    $script = "set -euo pipefail`nGITHUB_STEP_SUMMARY=/dev/null`n$(($jobs | ForEach-Object { "$_=true" }) -join "`n")`n$step`necho $(($jobs | ForEach-Object { "`$$_" }) -join ' ')"
    foreach ($case in @('pull_request false true false false false false false false true', 'pull_request true true true true true true true true true', 'merge_group true true true true true true true true true')) {
        $event, $fullCi, $expected = $case -split ' ', 3
        $got = "EVENT=$event`nfull_ci=$fullCi`n$script" | bash
        Assert-Equal $expected "$got" "$event with full_ci=$fullCi"
    }
}

Test-Case 'the merge queue runs the FST tests and the C# suite that no local step runs' {
    $workflow = Get-Content -Raw (Join-Path $PSScriptRoot '..\..\..\.github\workflows\rust-gates.yml')
    Assert-True ($workflow -match 'name: FST build \+ test \(required\)') 'the queue FST job was renamed'
    Assert-True ($workflow -match 'name: conformance suite \(default engine\)') 'the queue conformance step was renamed'
    $ci = Get-Content -Raw (Join-Path $PSScriptRoot '..\..\..\.github\workflows\rust-ci.yml')
    # The queue runs FST for any diff a named preflight rule does not skip.
    Assert-True ($ci -match "run_fst: \$\{\{ [^}]*needs\.changes\.outputs\.fst == 'true'") 'the FST job must follow the changes job fst output'
    Assert-True ($ci -match '\[\[ "\$EVENT" == merge_group \]\] && fst=true') 'the merge queue must run the FST job for any diff that is not skipped by a preflight rule'
    Assert-True (Test-Path (Join-Path $PSScriptRoot '..\..\crates\pg-analyzer\tests\wordmaker_parity.rs')) 'wordmaker_parity is an ordinary pg-analyzer test, which CI nextest runs'
}

Test-Case 'the Linux script tests run for a change to any file a script test reads' {
    $ci = Get-Content -Raw (Join-Path $PSScriptRoot '..\..\..\.github\workflows\rust-ci.yml')
    Assert-True ($ci -match "script_inputs='([^']+)'") 'the path filter'
    $filter = $Matches[1]
    foreach ($path in 'rust/tools/pg.ps1', '.claude/hooks/block-root-find.py', 'AGENTS.md', 'THIRD_PARTY_NOTICES.md', 'docs/development/agent-build-loop.md', 'docs/research/optimization/README.md') {
        Assert-True ($path -cmatch $filter) "$path must run them"
    }
    foreach ($path in 'rust/crates/pg-parse/src/lib.rs', 'docs/README.md') { Assert-False ($path -cmatch $filter) "$path need not" }
}

Write-TestSummary
