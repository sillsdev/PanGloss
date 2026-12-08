<#
  .DESCRIPTION
  Covers: .claude/hooks/block-large-write.py -- the PreToolUse hook that refuses a `Write` overwriting an
  existing file of more than 500 lines (#975). Each case runs the REAL hook as a subprocess with a
  synthetic PreToolUse payload on stdin, as the harness does.
#>
. "$PSScriptRoot\_test-harness.ps1"

$script:HookPath = Join-Path $PSScriptRoot '..\..\..\.claude\hooks\block-large-write.py'
$script:Dir = New-TestTempDir -Prefix 'large-write'

function New-LinesFile {
    param([string]$Name, [int]$Lines)
    $path = Join-Path $script:Dir $Name
    [System.IO.File]::WriteAllText($path, ("x`n" * $Lines))
    return $path
}

function Invoke-WriteHook {
    param([string]$FilePath, [switch]$AllowEscapeHatch)
    $payload = (@{ tool_name = 'Write'; tool_input = @{ file_path = $FilePath; content = 'new' } } | ConvertTo-Json -Compress)
    if ($AllowEscapeHatch) {
        $prior = $env:PANGLOSS_ALLOW_LARGE_WRITE
        $env:PANGLOSS_ALLOW_LARGE_WRITE = '1'
        try { return ($payload | python $script:HookPath) }
        finally { $env:PANGLOSS_ALLOW_LARGE_WRITE = $prior }
    }
    return ($payload | python $script:HookPath)
}

Test-Case 'refuses overwriting an existing 501-line file and names Edit, the split and the escape hatch' {
    $out = Invoke-WriteHook -FilePath (New-LinesFile 'big.rs' 501)
    Assert-True ($out -match '"permissionDecision":\s*"deny"') "expected a deny (got: $out)"
    Assert-True ($out.Contains('only the person running the session')) 'the refusal must say an agent cannot set the hatch'
    Assert-True ($out.Contains('split')) 'the refusal must point at splitting'
    Assert-True ($out.Contains('PANGLOSS_ALLOW_LARGE_WRITE=1')) 'the refusal must name the escape hatch'
}

Test-Case 'allows overwriting an existing 500-line file' {
    $out = Invoke-WriteHook -FilePath (New-LinesFile 'edge.rs' 500)
    Assert-True ([string]::IsNullOrEmpty($out)) "expected no output (got: $out)"
}

Test-Case 'allows overwriting a small existing file' {
    $out = Invoke-WriteHook -FilePath (New-LinesFile 'small.rs' 20)
    Assert-True ([string]::IsNullOrEmpty($out)) "expected no output (got: $out)"
}

Test-Case 'allows creating a new file' {
    $out = Invoke-WriteHook -FilePath (Join-Path $script:Dir 'does-not-exist.rs')
    Assert-True ([string]::IsNullOrEmpty($out)) "expected no output (got: $out)"
}

Test-Case 'PANGLOSS_ALLOW_LARGE_WRITE=1 allows an otherwise-refused write' {
    $out = Invoke-WriteHook -FilePath (New-LinesFile 'hatch.rs' 900) -AllowEscapeHatch
    Assert-True ([string]::IsNullOrEmpty($out)) "expected the escape hatch to suppress the refusal (got: $out)"
}

Test-Case 'malformed JSON on stdin is not treated as a refusal' {
    $out = 'not json' | python $script:HookPath
    Assert-True ([string]::IsNullOrEmpty($out)) "expected no output for unparseable input (got: $out)"
}

Write-TestSummary
