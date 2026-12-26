<#
  .DESCRIPTION
  Covers Resolve-DotnetRoot, Initialize-DotnetRoot, and pg.ps1's pre-build DOTNET_ROOT setup (#1570).
#>
. "$PSScriptRoot\_test-harness.ps1"
. "$PSScriptRoot\..\_common.ps1"

$exeName = if ($IsWindows) { 'dotnet.exe' } else { 'dotnet' }
$rootDir = New-TestTempDir -Prefix 'pg-dotnet-root'
$savedDotnetRoot = $env:DOTNET_ROOT

try {
    Test-Case 'an explicit DOTNET_ROOT is preserved unchanged' {
        $custom = Join-Path $rootDir 'explicit-dotnet'
        $env:DOTNET_ROOT = $custom
        $result = Initialize-DotnetRoot -HasDotnetCommand -DotnetCommand $null -HomeDir (Join-Path $rootDir 'empty-home')
        Assert-True $result.Ok 'explicit DOTNET_ROOT should succeed'
        Assert-Equal $custom $result.Root
        Assert-Equal $custom $env:DOTNET_ROOT
    }

    Test-Case 'DOTNET_ROOT is derived from dotnet on PATH when unset' {
        $installDir = Join-Path $rootDir 'path-dotnet'
        New-Item -ItemType Directory -Force -Path $installDir | Out-Null
        $binPath = Join-Path $installDir $exeName
        Set-Content -LiteralPath $binPath -Value 'stub' -NoNewline
        $env:DOTNET_ROOT = $null
        $result = Initialize-DotnetRoot -HasDotnetCommand -DotnetCommand $binPath -HomeDir (Join-Path $rootDir 'empty-home')
        Assert-True $result.Ok 'PATH dotnet should succeed'
        Assert-Equal $installDir $result.Root
        Assert-Equal $installDir $env:DOTNET_ROOT
    }

    Test-Case 'DOTNET_ROOT resolves symlinks on PATH to the real installation directory' {
        $realDir = Join-Path $rootDir 'real-dotnet'
        $shimDir = Join-Path $rootDir 'shim-bin'
        New-Item -ItemType Directory -Force -Path $realDir, $shimDir | Out-Null
        $realBin = Join-Path $realDir $exeName
        Set-Content -LiteralPath $realBin -Value 'stub' -NoNewline
        $linkPath = Join-Path $shimDir $exeName
        try {
            New-Item -ItemType SymbolicLink -Path $linkPath -Target $realBin -ErrorAction Stop | Out-Null
        } catch {
            if ($IsWindows) {
                # Windows runners without symlink privilege still check non-symlink fallback above.
                return
            }
            throw
        }
        $resolved = Resolve-DotnetRoot -Current '' -HasDotnetCommand -DotnetCommand $linkPath -HomeDir (Join-Path $rootDir 'empty-home')
        Assert-Equal $realDir $resolved
    }

    Test-Case 'DOTNET_ROOT falls back to ~/.dotnet when dotnet is not on PATH' {
        $fakeHome = Join-Path $rootDir 'home-with-dotnet'
        $homeDotnet = Join-Path $fakeHome '.dotnet'
        New-Item -ItemType Directory -Force -Path $homeDotnet | Out-Null
        Set-Content -LiteralPath (Join-Path $homeDotnet $exeName) -Value 'stub' -NoNewline
        $env:DOTNET_ROOT = $null
        $result = Initialize-DotnetRoot -HasDotnetCommand -DotnetCommand $null -HomeDir $fakeHome
        Assert-True $result.Ok '~/.dotnet fallback should succeed'
        Assert-Equal $homeDotnet $result.Root
        Assert-Equal $homeDotnet $env:DOTNET_ROOT
    }

    Test-Case 'missing DOTNET_ROOT, PATH dotnet, and ~/.dotnet fails with one line naming DOTNET_ROOT' {
        $emptyHome = Join-Path $rootDir 'home-without-dotnet'
        New-Item -ItemType Directory -Force -Path $emptyHome | Out-Null
        $env:DOTNET_ROOT = $null
        $result = Initialize-DotnetRoot -HasDotnetCommand -DotnetCommand $null -HomeDir $emptyHome
        Assert-False $result.Ok 'missing dotnet should fail'
        Assert-True ($result.Message -match 'DOTNET_ROOT') "message should name DOTNET_ROOT: $($result.Message)"
        Assert-False ($result.Message -match '[\r\n]') "message should be one line: $($result.Message)"
        Assert-True ([string]::IsNullOrEmpty($env:DOTNET_ROOT)) 'DOTNET_ROOT should stay unset on failure'
    }

    Test-Case 'pg.ps1 initializes DOTNET_ROOT before the first build step and exits non-zero when unavailable' {
        $pg = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\pg.ps1')
        $initIdx = $pg.IndexOf('Initialize-DotnetRoot')
        $fmtIdx = $pg.IndexOf('Invoke-RustFmt -RustRoot')
        Assert-True ($initIdx -gt 0) 'pg.ps1 should call Initialize-DotnetRoot'
        Assert-True ($fmtIdx -gt 0) 'pg.ps1 should call Invoke-RustFmt'
        Assert-True ($initIdx -lt $fmtIdx) 'DOTNET_ROOT check must run before the first build step'
        Assert-True ($pg -match 'if \(-not \$dotnetInit\.Ok\)') 'pg.ps1 should fail early when Initialize-DotnetRoot fails'
    }
} finally {
    $env:DOTNET_ROOT = $savedDotnetRoot
}

Write-TestSummary -DeclaredCases 6
