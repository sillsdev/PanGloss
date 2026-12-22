<#
  .DESCRIPTION
  A library with `doctest = false` is left out of the doctest run, so a doc example in it would never be compiled or
  run. This fails such a package as soon as it gains one.
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\preland.ps1"

function ConvertTo-DocLines {
    <# .DESCRIPTION Rewrites block doc comments and literal #[doc = "..."] strings as /// lines, so one reader covers all of them. #>
    param([Parameter(Mandatory)][AllowEmptyString()][string]$Text)
    $asLines = {
        param([string]$body)
        $rows = @($body -split "`n" | ForEach-Object { $_ -replace '^\s*\*(?!\S)', '' })
        $indents = @($rows | Select-Object -Skip 1 | Where-Object { $_.Trim() } | ForEach-Object { $_.Length - $_.TrimStart().Length })
        $indent = if ($indents.Count) { ($indents | Measure-Object -Minimum).Minimum } else { 0 }
        $out = for ($i = 0; $i -lt $rows.Count; $i++) {
            $row = $rows[$i]
            if ($i -gt 0 -and $row.Length -ge $indent) { $row = $row.Substring($indent) }
            "/// $row"
        }
        $out -join "`n"
    }
    $Text = [regex]::Replace($Text, '(?s)/\*(?:\*(?![*/])|!)(.*?)\*/', { param($m) & $asLines $m.Groups[1].Value })
    return [regex]::Replace($Text, '(?s)#!?\[\s*(?:cfg_attr\s*\([^\]"]*?,\s*)?doc\s*=\s*(?:r(#*)"(.*?)"\1|"((?:\\.|[^"\\])*)")[^\]]*\]', {
            param($m)
            $body = if ($m.Groups[3].Success) { $m.Groups[3].Value.Replace('\n', "`n").Replace('\"', '"') } else { $m.Groups[2].Value }
            & $asLines $body
        })
}

function Get-RunnableDocExamples {
    <# .DESCRIPTION "line: text" for each doc-comment block rustdoc would compile: a Rust fence, an indented block, or an included file. #>
    param([Parameter(Mandatory)][AllowEmptyString()][string[]]$Lines)
    $Lines = (ConvertTo-DocLines -Text ($Lines -join "`n")) -split "`n"
    $fence = $null; $blank = $true; $list = $false; $number = 0
    foreach ($line in $Lines) {
        $number++
        if ($line -match '#!?\[doc\s*=\s*include_str!') { "${number}: $($line.Trim())"; continue }
        if ($line -notmatch '^\s*//[/!](?!/)(.*)$') { $fence = $null; $blank = $true; $list = $false; continue }
        $text = $Matches[1] -replace '^ ', ''
        if ($text -match '^\s*(```+|~~~+)\s*(.*)$') {
            if ($fence) { $fence = $null }
            else {
                $fence = $Matches[1]
                $tags = @($Matches[2] -split '[,\s]+' | Where-Object { $_ })
                $rust = @($tags | Where-Object { $_ -notmatch '^(rust|should_panic|no_run|compile_fail|edition\d+|E\d{4}|standalone_crate|test_harness)$' }).Count -eq 0
                if ($rust) { "${number}: $($line.Trim())" }
            }
        } elseif (-not $fence) {
            if ($blank -and -not $list -and $text -match '^ {4,}\S') { "${number}: $($line.Trim())" }
            if ($text -match '^\s*([-*+]|\d+\.)\s') { $list = $true } elseif ($text -match '^\S') { $list = $false }
        }
        $blank = -not $text.Trim()
    }
}

function Test-DoctestOff {
    param([Parameter(Mandatory)][string]$Manifest)
    $section = ''
    foreach ($line in [IO.File]::ReadAllLines($Manifest)) {
        if ($line -match '^\s*\[+([^\]]+)\]+') { $section = $Matches[1] }
        elseif ($section -eq 'lib' -and $line -match '^\s*doctest\s*=\s*false') { return $true }
    }
    return $false
}

Test-Case 'Rust fences, indented blocks and included files count as runnable examples; text and ignored fences do not' {
    Assert-Equal 1 @(Get-RunnableDocExamples -Lines '/// ```', '/// let a = 1;', '/// ```').Count 'bare fence'
    Assert-Equal 1 @(Get-RunnableDocExamples -Lines '//! ```no_run', '//! ```').Count 'no_run is still compiled'
    Assert-Equal 1 @(Get-RunnableDocExamples -Lines '/// Text.', '///', '///     let a = 1;').Count 'indented block'
    Assert-Equal 1 @(Get-RunnableDocExamples -Lines '#![doc = include_str!("../README.md")]').Count 'included file'
    Assert-Equal 0 @(Get-RunnableDocExamples -Lines '/// ```text', '/// a', '/// ```', '/// ```ignore', '/// ```').Count 'text and ignore'
    Assert-Equal 0 @(Get-RunnableDocExamples -Lines '/// - item', '///', '///     more of the item', 'let s = "```";').Count 'list continuation and code'
}

Test-Case 'block doc comments and literal doc attributes are read too' {
    Assert-Equal 1 @(Get-RunnableDocExamples -Lines '/** Text.', ' * ```', ' * let a = 1;', ' * ```', ' */').Count 'outer block'
    Assert-Equal 1 @(Get-RunnableDocExamples -Lines '/*!', '```', 'let a = 1;', '```', '*/').Count 'inner block'
    Assert-Equal 1 @(Get-RunnableDocExamples -Lines '#[doc = "```\nlet a = 1;\n```"]', 'fn f() {}').Count 'escaped string'
    Assert-Equal 1 @(Get-RunnableDocExamples -Lines '#![doc = r#"', '```', 'let a = "1";', '```', '"#]').Count 'raw string'
    Assert-Equal 1 @(Get-RunnableDocExamples -Lines '#[doc = "```"]', '#[doc = "let a = 1;"]', '#[doc = "```"]').Count 'one block over several attributes'
    Assert-Equal 0 @(Get-RunnableDocExamples -Lines '/* ```', '``` */', '/*** ```', '``` */', '/** ```text', ' * a', ' * ```', ' */').Count 'ordinary comments and text blocks'
}

Test-Case 'no library with doctest = false has a runnable doc example' {
    $folder = 'crates'
    $crates = Join-Path $PSScriptRoot "../../$folder"
    $off = @(Get-ChildItem -LiteralPath $crates -Directory | Where-Object { (Test-Path (Join-Path $_.FullName 'Cargo.toml')) -and (Test-DoctestOff (Join-Path $_.FullName 'Cargo.toml')) })
    Assert-True ($off.Name -contains 'pg-ffi') 'the manifest setting is read'
    foreach ($crate in $off) {
        Assert-True (Test-PrelandPathTrigger -ChangedPaths @("rust/crates/$($crate.Name)/src/lib.rs") -Roots $script:PrelandDoctestOffRoots) "add rust/crates/$($crate.Name)/src/ to PrelandDoctestOffRoots, or a change there does not run this"
    }
    $found = foreach ($crate in $off) {
        foreach ($file in Get-ChildItem -LiteralPath (Join-Path $crate.FullName 'src') -Recurse -Filter '*.rs') {
            Get-RunnableDocExamples -Lines ([IO.File]::ReadAllLines($file.FullName)) | ForEach-Object { "$($crate.Name)/$($file.Name):$_" }
        }
    }
    Assert-Equal '' ($found -join '; ') 'remove `doctest = false` from that package, or mark the block ```text'
}

Write-TestSummary
