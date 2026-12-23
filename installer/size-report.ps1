# Report what a package is made of and enforce the release size limits.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Stage,
    [Parameter(Mandatory)][string]$Package
)

$ErrorActionPreference = 'Stop'
$preferredBytes = 40000000 # 40 MB: above this, check what grew.
$maximumBytes = 50000000   # 50 MB: above this needs the owner's approval.

function Format-Size([long]$Bytes) {
    '{0:N0} bytes ({1:N1} MB)' -f $Bytes, ($Bytes / 1000000)
}

$packageFile = Get-Item -LiteralPath $Package
$stageRoot = (Resolve-Path -LiteralPath $Stage).Path
$files = @(Get-ChildItem -LiteralPath $stageRoot -Recurse -File | Sort-Object Length -Descending)
$total = ($files | Measure-Object Length -Sum).Sum

$lines = @(
    "### $($packageFile.Name)",
    '',
    '| Item | Size |',
    '| --- | --- |',
    "| **Package** | **$(Format-Size $packageFile.Length)** |",
    "| Contents before compression | $(Format-Size $total) |"
)
foreach ($file in $files) {
    $lines += "| $($file.FullName.Substring($stageRoot.Length + 1)) | $(Format-Size $file.Length) |"
}
$lines += ''
$lines | Write-Host
if ($env:GITHUB_STEP_SUMMARY) {
    $lines | Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Encoding utf8
}

if ($packageFile.Length -gt $maximumBytes) {
    throw "$($packageFile.Name) is $(Format-Size $packageFile.Length), over the $(Format-Size $maximumBytes) limit."
}
if ($packageFile.Length -gt $preferredBytes) {
    Write-Warning "$($packageFile.Name) is $(Format-Size $packageFile.Length), over the preferred $(Format-Size $preferredBytes)."
}
