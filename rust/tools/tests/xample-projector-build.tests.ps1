<#
  .DESCRIPTION
  Covers tools/xample-projector/build.ps1 helpers: parser-tests stale bin/obj cleanup stamp and
  refusal-probe fixture construct assertions.
#>
. "$PSScriptRoot\_test-harness.ps1"

$repoRoot = (Resolve-Path "$PSScriptRoot/../../..").Path
$xampleRoot = Join-Path $repoRoot 'tools/xample-projector'
$buildScript = Join-Path $xampleRoot 'build.ps1'

$tokens = $null
$parseErrors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($buildScript, [ref]$tokens, [ref]$parseErrors)
Assert-Equal 0 $parseErrors.Count 'tools/xample-projector/build.ps1 must parse without error'
foreach ($node in $ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] }, $false)) {
	. ([scriptblock]::Create($node.Extent.Text))
}

Test-Case 'build.ps1 resolves pin set, FieldWorks dir, and parser-tests target framework from sources and env' {
	$pinSetCs = Join-Path $xampleRoot 'PinSet.cs'
	$programCs = Join-Path $xampleRoot 'Program.cs'
	$parserCsproj = Join-Path $xampleRoot 'parser-tests/ParserShapeTests.csproj'

	Assert-Equal '9.3.10' (Get-ResolvedFieldWorksPinSet -PinSetCsPath $pinSetCs -EnvValue '') 'default pin set'
	Assert-Equal '9.3.13' (Get-ResolvedFieldWorksPinSet -PinSetCsPath $pinSetCs -EnvValue '9.3.13') 'env pin set'
	Assert-Equal ' 9.3.13 ' (Get-ResolvedFieldWorksPinSet -PinSetCsPath $pinSetCs -EnvValue ' 9.3.13 ') 'env pin set preserves whitespace'
	Assert-Equal 'C:\Program Files\SIL\FieldWorks 9' (Get-ResolvedFieldWorksDir -ProgramCsPath $programCs -EnvValue '') 'default FieldWorks dir'
	Assert-Equal 'D:\FieldWorks' (Get-ResolvedFieldWorksDir -ProgramCsPath $programCs -EnvValue 'D:\FieldWorks') 'env FieldWorks dir'
	Assert-Equal ' D:\FieldWorks ' (Get-ResolvedFieldWorksDir -ProgramCsPath $programCs -EnvValue ' D:\FieldWorks ') 'env FieldWorks dir preserves whitespace'
	Assert-Equal 'net10.0' (Get-ParserTestsTargetFramework -CsprojPath $parserCsproj) 'parser-tests target framework'
}

Test-Case 'Reset-StaleParserTestsOutput writes stamp on fresh dir and preserves outputs when key matches' {
	$dir = New-TestTempDir -Prefix 'xp-stamp-same'
	$binDir = Join-Path $dir 'bin'
	$objDir = Join-Path $dir 'obj'

	$first = Reset-StaleParserTestsOutput -ParserTestsDir $dir -PinSet '9.3.10' -FieldWorksDir 'C:\Program Files\SIL\FieldWorks 9' -TargetFramework 'net10.0'
	Assert-False $first.Cleaned 'fresh dir has nothing to delete'
	Assert-True (Test-Path -LiteralPath $first.StampPath) 'stamp file created in obj/'

	New-Item -ItemType Directory -Path $binDir -Force | Out-Null
	$binMarker = Join-Path $binDir 'keep.dll'
	$objMarker = Join-Path $objDir 'keep.cache'
	Set-Content -LiteralPath $binMarker -Value 'bin'
	Set-Content -LiteralPath $objMarker -Value 'obj'

	$second = Reset-StaleParserTestsOutput -ParserTestsDir $dir -PinSet '9.3.10' -FieldWorksDir 'c:/program files/sil/fieldworks 9/' -TargetFramework 'net10.0'
	Assert-False $second.Cleaned 'normalized identical key must not clean'
	Assert-True (Test-Path -LiteralPath $binMarker) 'bin marker preserved'
	Assert-True (Test-Path -LiteralPath $objMarker) 'obj marker preserved'
}

Test-Case 'Reset-StaleParserTestsOutput cleans bin and obj when pin set, FieldWorks dir, or target framework changes' {
	$dir = New-TestTempDir -Prefix 'xp-stamp-change'
	$binDir = Join-Path $dir 'bin'
	$objDir = Join-Path $dir 'obj'

	$seed = {
		New-Item -ItemType Directory -Path $binDir -Force | Out-Null
		New-Item -ItemType Directory -Path $objDir -Force | Out-Null
		Set-Content -LiteralPath (Join-Path $binDir 'stale.dll') -Value 'stale'
		Set-Content -LiteralPath (Join-Path $objDir 'project.assets.json') -Value '{}'
	}

	[void](Reset-StaleParserTestsOutput -ParserTestsDir $dir -PinSet '9.3.10' -FieldWorksDir 'C:\FW9310' -TargetFramework 'net10.0')
	& $seed
	$byPin = Reset-StaleParserTestsOutput -ParserTestsDir $dir -PinSet '9.3.13' -FieldWorksDir 'C:\FW9310' -TargetFramework 'net10.0'
	Assert-True $byPin.Cleaned 'pin set change must clean'
	Assert-False (Test-Path -LiteralPath $binDir) 'bin removed on pin set change'
	Assert-False (Test-Path -LiteralPath (Join-Path $objDir 'project.assets.json')) 'stale obj removed on pin set change'
	Assert-True (Test-Path -LiteralPath $byPin.StampPath) 'stamp rewritten after pin set change'

	& $seed
	$byDir = Reset-StaleParserTestsOutput -ParserTestsDir $dir -PinSet '9.3.13' -FieldWorksDir 'C:\FW9313' -TargetFramework 'net10.0'
	Assert-True $byDir.Cleaned 'FieldWorks dir change must clean'
	Assert-False (Test-Path -LiteralPath $binDir) 'bin removed on FieldWorks dir change'
	Assert-True (Test-Path -LiteralPath $byDir.StampPath) 'stamp rewritten after FieldWorks dir change'

	& $seed
	$byTfm = Reset-StaleParserTestsOutput -ParserTestsDir $dir -PinSet '9.3.13' -FieldWorksDir 'C:\FW9313' -TargetFramework 'net11.0'
	Assert-True $byTfm.Cleaned 'target framework change must clean'
	Assert-False (Test-Path -LiteralPath $binDir) 'bin removed on target framework change'
	Assert-True (Test-Path -LiteralPath $byTfm.StampPath) 'stamp rewritten after target framework change'
}

Test-Case 'Reset-StaleParserTestsOutput cleans pre-stamp bin directory when stamp file is missing' {
	$dir = New-TestTempDir -Prefix 'xp-stamp-missing'
	$binDir = Join-Path $dir 'bin'
	New-Item -ItemType Directory -Path $binDir -Force | Out-Null
	Set-Content -LiteralPath (Join-Path $binDir 'old.dll') -Value 'old'

	$res = Reset-StaleParserTestsOutput -ParserTestsDir $dir -PinSet '9.3.10' -FieldWorksDir 'C:\FW9310' -TargetFramework 'net10.0'
	Assert-True $res.Cleaned 'missing stamp with existing bin/ must clean'
	Assert-False (Test-Path -LiteralPath $binDir) 'stale bin/ removed'
	Assert-True (Test-Path -LiteralPath $res.StampPath) 'stamp created'
}

Test-Case 'Assert-RefusalProbeFixtureContains passes on match and fails naming missing file or construct' {
	$dir = New-TestTempDir -Prefix 'xp-probe-assert'
	$good = Join-Path $dir 'good.xml'
	$bad = Join-Path $dir 'bad.xml'
	$missing = Join-Path $dir 'missing.xml'
	Set-Content -LiteralPath $good -Value '<MorphemeCoOccurrenceRule type="require" />'
	Set-Content -LiteralPath $bad -Value '<MorphemeCoOccurrenceRule type="exclude" />'

	Assert-RefusalProbeFixtureContains -Path $good -Pattern '\btype\s*=\s*"require"' -Construct 'type="require"' -Label 'require probe'

	$badError = $null
	try {
		Assert-RefusalProbeFixtureContains -Path $bad -Pattern '\btype\s*=\s*"require"' -Construct 'type="require"' -Label 'require probe'
	}
	catch { $badError = $_.Exception.Message }
	Assert-True ($null -ne $badError) 'fixture without construct must throw'
	Assert-True ($badError -match 'does not contain type="require"') "error should name missing construct: $badError"
	Assert-True ($badError -match [regex]::Escape($bad)) "error should name fixture path: $badError"

	$missingError = $null
	try {
		Assert-RefusalProbeFixtureContains -Path $missing -Pattern '\bMPRFeatures\s*=' -Construct 'MPRFeatures' -Label 'MPR probe'
	}
	catch { $missingError = $_.Exception.Message }
	Assert-True ($null -ne $missingError) 'missing fixture must throw'
	Assert-True ($missingError -match 'not found') "error should name missing fixture: $missingError"
}

Test-Case 'build.ps1 runs self-contained MPRFeatures and type=require probes and resets stale parser-tests before dotnet run' {
	$text = [System.IO.File]::ReadAllText($buildScript, [System.Text.Encoding]::UTF8)
	Assert-False ($text -match 'prefixal-discontinuous-slot-dependency') 'stale MPRFeatures fixture path removed'
	Assert-False ($text -match 'suffixing-evidential-adjacency-chain') 'stale require fixture path removed'
	Assert-False ($text -match 'SKIPPED \(MPRFeatures refusal probe\)') 'MPRFeatures probe is never skipped'
	Assert-False ($text -match 'SKIPPED \(type=`"require`" refusal probe\)') 'type=require probe is never skipped'
	Assert-True ($text -match 'Assert-RefusalProbeFixtureContains -Path \$mprRefusalGrammarPath') 'MPRFeatures probe pre-checks construct'
	Assert-True ($text -match 'Assert-RefusalProbeFixtureContains -Path \$requireRefusalGrammarPath') 'require probe pre-checks construct'
	Assert-True ($text -match 'Reset-StaleParserTestsOutput\s+-ParserTestsDir[\s\S]*dotnet run --project \$parserTestsCsproj') 'stale parser-tests reset runs before dotnet run'
}

Write-TestSummary
