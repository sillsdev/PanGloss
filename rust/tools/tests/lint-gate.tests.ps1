. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$pgScript = Get-Content -Raw -LiteralPath (Join-Path $repoRoot 'rust\tools\pg.ps1')

Test-Case 'the local clippy invocation denies warnings over every target and example feature' {
    $inv = @(Get-ClippyInvocation -ExamplePackages @('pg-foma', 'pg-cli'))
    Assert-Equal 'clippy' $inv[0] 'clippy must be the cargo verb'
    Assert-Contains $inv '--all-targets' 'tests and examples must be linted'
    Assert-False ($inv -contains '--workspace') 'an ordinary run must honor Cargo default-members'
    Assert-Contains $inv 'pg-foma/examples,pg-cli/examples,pg-cli/foma-tools,pg-ffi/screen,pg-wasm/screen' 'every examples feature and the gated foma-tools feature must be on'
    $sep = [array]::IndexOf($inv, '--')
    Assert-True ($sep -gt 0) 'clippy flags must follow a -- separator'
    Assert-Equal '-D warnings' (($inv[($sep + 1)..($inv.Count - 1)]) -join ' ') 'warnings must be denied, last'
}

Test-Case 'a narrowed clippy run keeps only that package''s examples feature' {
    $inv = @(Get-ClippyInvocation -Package 'pg-cli' -ExamplePackages @('pg-foma', 'pg-cli'))
    Assert-Contains $inv 'pg-cli/examples,pg-cli/foma-tools' 'the narrowed package keeps its examples and gated features'
    Assert-False ($inv -contains 'pg-foma/examples,pg-cli/examples,pg-cli/foma-tools') 'other packages'' features must be dropped'
    Assert-False ($inv -contains '--workspace') 'a narrowed run must not lint the whole workspace'
    Assert-Equal '-D' $inv[-2] 'extra args must not displace -D warnings from the end'
}

Test-Case 'a clippy run narrowed to pg-service keeps the screen feature the full run gives it' {
    $inv = @(Get-ClippyInvocation -Package 'pg-service' -ExamplePackages @())
    Assert-Contains $inv 'pg-service/screen' 'a narrowed lint must not compile pg-service a second way'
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
    $localFeatures = @(@(Get-ExampleFeaturePackages -DefaultOnly | ForEach-Object { "$_/examples" }) + $script:ClippyGatedFeatures) | Sort-Object
    Assert-Equal ($ciFeatures -join ',') ($localFeatures -join ',') 'local and CI examples features must agree'
    Assert-True ($ciLine -match '--all-targets') 'CI must lint all targets'
    Assert-True ($ciLine -match '--\s+-D warnings\s*$') 'CI must deny warnings'
}

Test-Case 'check runs clippy and every other cargo mode runs the lint gate first' {
    Assert-True ($pgScript -match "'check'\s*\{\s*#[^\n]*\n\s*\`$cargoArgs = @\(Get-ClippyInvocation") `
        'check mode must build its command from Get-ClippyInvocation'
    Assert-True ($pgScript -match "\`$Mode -in @\('quick', 'build', 'test', 'corpus-test', 'conformance-test', 'release'\)[^\n]*\n\s*\`$lintArgs = @\(Get-ClippyInvocation") `
        'every other cargo mode must set the lint gate'
    Assert-True ($pgScript -match '\$code = \$script:ExitCodeLint') 'a failed lint gate must exit with ExitCodeLint'
}

Test-Case 'the lint gate passes the selected Cargo features and no runner args' {
    $split = Split-CargoFeatureArgs -ExtraArgs @('--features', 'developer-tools', '-F', 'x', '--features=y', '--all-features', '--no-default-features', '--no-capture', '--', '--features', 'late')
    $lint = @(Get-ClippyInvocation -Package pg-cli -ExtraArgs $split.CargoArgs -ExamplePackages @())
    $selected = [array]::IndexOf($lint, 'developer-tools')
    Assert-True ($selected -gt 0 -and $lint[$selected - 1] -eq '--features') 'the selected feature list must reach clippy'
    Assert-Contains $lint 'pg-cli/foma-tools' 'the gated feature stays on beside the selected list'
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

Test-Case 'pg.ps1 refuses an unlisted test source with exit 44 before rustfmt and cargo' {
    $gateAt = $pgScript.IndexOf('Get-TestSourceMappingProblems', [StringComparison]::Ordinal)
    $exitAt = $pgScript.IndexOf('exit $script:ExitCodeTestInventory', [StringComparison]::Ordinal)
    $fmtAt = $pgScript.IndexOf('Invoke-RustFmt -RustRoot $rustRoot', [StringComparison]::Ordinal)
    Assert-True ($gateAt -gt 0 -and $gateAt -lt $exitAt -and $exitAt -lt $fmtAt) 'the inventory gate must exit before rustfmt runs'
    Assert-True ($pgScript -match '(?s)if \(-not \$warmHit -and \$Mode -in[^\n]*\{\s*\$inventoryProblems') 'the gate must be skipped on a warm hit only'
    Assert-Equal 44 $script:ExitCodeTestInventory 'the documented exit code'
}

Test-Case 'the oversized-file ratchet is fatal in every compile mode with exit 45' {
    Assert-True ($pgScript -match "(?s)oversized-gate\.ps1'\) -RepoRoot \`$repoRoot\s*if \(\`$LASTEXITCODE -ne 0\) \{.{0,400}exit \`$script:ExitCodeOversizedFile") `
        'an oversized-file violation must exit with ExitCodeOversizedFile before cargo starts'
    Assert-Equal 45 $script:ExitCodeOversizedFile 'oversized-file exit code'
}


Test-Case 'the CI feature-set clippy is read from rust-gates.yml, not copied' {
    $inv = @(Get-CiFeatureClippyInvocation)
    $gates = Get-Content -Raw -LiteralPath (Join-Path $repoRoot '.github\workflows\rust-gates.yml')
    $ciLine = [regex]::Match($gates, '(?m)^\s*run:\s*(cargo clippy -p .+)$').Groups[1].Value
    Assert-True $ciLine 'rust-gates.yml must contain the feature-set clippy line'
    $ciTokens = @($ciLine -split '\s+' | Select-Object -Skip 1)
    $without = @($inv | Where-Object { $_ -ne '--profile' -and $_ -ne $script:TestOptProfile -and $_ -ne 'pg-test-opt' })
    Assert-Equal ($ciTokens -join ' ') ($without -join ' ') 'the local command must be the workflow command plus only the profile'
    Assert-True ($inv -join ' ' -match 'pg-foma/examples') 'the pg-foma examples feature must be linted'
    Assert-Equal 'warnings' $inv[-1] 'warnings must be denied, last'
}

Test-Case 'an un-narrowed check runs the CI feature-set clippy and the CI lint job runs the doc gate' {
    Assert-True ($pgScript -match 'Get-CiFeatureClippyInvocation') 'pg.ps1 must build the second lint from the workflow'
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

Test-Case 'a named profile wins over the mode''s profile, and -Mode build lints in the test profile' {
    $lint = @(Get-ClippyInvocation -ProfileName 'pg-test-local' -ExamplePackages @())
    Assert-Equal 'pg-test-local' $lint[([array]::IndexOf($lint, '--profile') + 1)]
    Assert-True ($pgScript -match "\`$lintProfile = if \(\`$Mode -eq 'build'\) \{ \(Get-PgTestProfile -Mode 'check'") 'build mode must lint in the profile check uses'
    Assert-True ($pgScript -match '-ProfileName \$lintProfile ') 'the lint gate must be given that profile'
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
