<#
.SYNOPSIS
  Fetches the GiellaLT North Sami typo list for the speller-measure real-misspelling stream.
.DESCRIPTION
  The file is GPL-3.0 test input: fetched at a pinned commit, checked against a pinned SHA-256, kept under
  rust/.fetched/ (gitignored), and never committed or shipped. Prints the path; pass it to the measurement as
  SPELLER_MEASURE_REAL_TYPOS.
#>
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'

$Repo = 'giellalt/lang-sme'
$Commit = '1443f29e4071a16f31b4c7f36bdc446351e15399'
$Path = 'tools/spellcheckers/test/typos.tsv'
$Sha256 = 'e40de5117d3d7ea0374d9410195ab1c48340baf16d3929ff4cb03056a0a58e6a'

$dest = Join-Path $PSScriptRoot '../.fetched/giellalt-sme-typos.tsv'
New-Item -ItemType Directory -Force -Path (Split-Path $dest) | Out-Null
$hash = { (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash.ToLowerInvariant() }
if (-not ((Test-Path $dest) -and ((& $hash) -eq $Sha256))) {
    $url = "https://raw.githubusercontent.com/$Repo/$Commit/$Path"
    Invoke-WebRequest -Uri $url -OutFile $dest -UseBasicParsing
    if ((& $hash) -ne $Sha256) {
        Remove-Item -LiteralPath $dest -Force
        throw "Checksum mismatch for $url; expected $Sha256. Nothing kept."
    }
}
(Resolve-Path $dest).Path
