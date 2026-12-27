[CmdletBinding()]
param(
    [ValidatePattern('^\d+\.\d+\.\d+\.\d+$')]
    [string]$Version = '0.1.25.0',
    # Build without installing and removing DeskBloom on this computer.
    [switch]$SkipInstallTest
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$root = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$dist = Join-Path $root 'dist'
$stageFromInstaller = Join-Path $dist 'DeskBloom-Release'
$packageStage = Join-Path $dist 'DeskBloom-MSIX'
$manifestTemplate = Join-Path $PSScriptRoot 'Package.appxmanifest'
$packageName = 'DeskBloom_' + $Version + '_x64.msix'
$packagePath = Join-Path $dist $packageName

if (-not $env:RUNNER_TEMP) {
    $env:RUNNER_TEMP = Join-Path ([System.IO.Path]::GetTempPath()) 'DeskBloom-MSIX'
}
New-Item -ItemType Directory -Force -Path $dist | Out-Null

if ($SkipInstallTest) {
    Write-Host 'Building the DeskBloom Windows binaries and runtime files...'
    & (Join-Path $root 'installer\build.ps1')
} else {
    Write-Host 'Building and verifying the existing DeskBloom Windows binaries and runtime files...'
    & (Join-Path $root 'installer\ci-build.ps1')
}
if ($LASTEXITCODE -ne 0) {
    throw "The existing Windows build/installer verification failed with exit code $LASTEXITCODE."
}
if (-not (Test-Path -LiteralPath $stageFromInstaller -PathType Container)) {
    throw "Expected staged installer payload at $stageFromInstaller."
}

$required = @(
    'deskbloom-studio.exe',
    'deskbloom-daemon.exe',
    'LICENSE',
    'THIRD-PARTY-NOTICES.txt'
)
foreach ($relative in $required) {
    $path = Join-Path $stageFromInstaller $relative
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "The existing build did not stage required MSIX content: $relative"
    }
}

if (Test-Path -LiteralPath $packageStage) {
    Remove-Item -LiteralPath $packageStage -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $packageStage | Out-Null
Get-ChildItem -LiteralPath $stageFromInstaller -Force | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination $packageStage -Recurse -Force
}

# The EXE installer can be built without DXC on request. Keep the Store
# package feature-complete by falling back to the verified DXC toolchain
# downloaded by ci-build.ps1.
$dxcFromInstallerStage = Join-Path $packageStage 'tools\dxc'
$dxcFromCi = Join-Path $env:RUNNER_TEMP 'DeskBloom-packaging\dxc'
$dxcSource = if (Test-Path -LiteralPath (Join-Path $dxcFromInstallerStage 'dxc.exe') -PathType Leaf) {
    $dxcFromInstallerStage
} elseif (Test-Path -LiteralPath (Join-Path $dxcFromCi 'dxc.exe') -PathType Leaf) {
    $dxcFromCi
} else {
    throw 'The verified DXC compiler was not available from the installer stage or CI download.'
}
if ($dxcSource -ne $dxcFromInstallerStage) {
    New-Item -ItemType Directory -Force -Path $dxcFromInstallerStage | Out-Null
    Get-ChildItem -LiteralPath $dxcSource -File | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination $dxcFromInstallerStage -Force
    }
}
foreach ($relative in @(
    'dxc.exe',
    'dxcompiler.dll',
    'LICENCE-MIT.txt',
    'LICENSE-LLVM.txt',
    'LICENSE-MS.txt',
    'LICENSE.TXT',
    'ThirdPartyNotices.txt'
)) {
    if (-not (Test-Path -LiteralPath (Join-Path $dxcFromInstallerStage $relative) -PathType Leaf)) {
        throw "MSIX staging is missing DXC runtime or licensing file: $relative"
    }
}

$assets = Join-Path $packageStage 'Assets'
New-Item -ItemType Directory -Force -Path $assets | Out-Null
# The supplied icon exports, used as they are.
Copy-Item -Path (Join-Path $PSScriptRoot 'Assets\*.png') -Destination $assets

$manifest = (Get-Content -LiteralPath $manifestTemplate -Raw).Replace('__VERSION__', $Version)
$manifestPath = Join-Path $packageStage 'AppxManifest.xml'
[System.IO.File]::WriteAllText(
    $manifestPath,
    $manifest,
    [System.Text.UTF8Encoding]::new($false)
)

$programFilesX86 = [Environment]::GetFolderPath('ProgramFilesX86')
$sdkRoot = Join-Path $programFilesX86 'Windows Kits\10\bin'
$makeAppx = Get-ChildItem -LiteralPath $sdkRoot -Filter 'MakeAppx.exe' -Recurse -File -ErrorAction SilentlyContinue |
    Where-Object { $_.Directory.Name -eq 'x64' } |
    Sort-Object { [version]$_.Directory.Parent.Name } -Descending |
    Select-Object -First 1
if (-not $makeAppx) {
    throw "MakeAppx.exe was not found under $sdkRoot. Install the Windows 10/11 SDK."
}

# Without an index Windows would ignore the scaled icons.
$makePri = Join-Path $makeAppx.DirectoryName 'makepri.exe'
$priPath = Join-Path $packageStage 'resources.pri'
# Index a folder that holds only the icons, so that they keep their Assets\ path.
$priRoot = Join-Path $dist 'DeskBloom-PRI'
if (Test-Path -LiteralPath $priRoot) {
    Remove-Item -LiteralPath $priRoot -Recurse -Force
}
New-Item -ItemType Directory -Path $priRoot | Out-Null
Copy-Item -LiteralPath $assets -Destination $priRoot -Recurse
& $makePri new /pr $priRoot /cf (Join-Path $PSScriptRoot 'priconfig.xml') /mn $manifestPath /of $priPath /o
if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $priPath -PathType Leaf)) {
    throw "MakePri could not index the package icons (exit code $LASTEXITCODE)."
}

# Every icon named in the manifest must be found through the index.
$priDump = Join-Path $dist 'DeskBloom-PRI.xml'
& $makePri dump /if $priPath /of $priDump /o
if ($LASTEXITCODE -ne 0) {
    throw "MakePri could not read the icon index (exit code $LASTEXITCODE)."
}
$indexed = @(([xml](Get-Content -LiteralPath $priDump -Raw)).SelectNodes('//NamedResource') | ForEach-Object { $_.uri })
foreach ($match in [regex]::Matches($manifest, 'Assets\\[^"<]+\.png')) {
    $uri = 'ms-resource://ParthKalumali.DeskBloom/Files/' + $match.Value.Replace('\', '/')
    if ($indexed -notcontains $uri) {
        throw "The icon index does not contain $($match.Value)."
    }
}

# Partner Center also looks for the files under the exact names in the manifest.
# They are added after the index is made, so Windows still picks the scaled icons.
foreach ($match in [regex]::Matches($manifest, 'Assets\\[^"<]+\.png')) {
    $plain = Join-Path $packageStage $match.Value
    Copy-Item -LiteralPath ($plain -replace '\.png$', '.scale-100.png') -Destination $plain -Force
}

if (Test-Path -LiteralPath $packagePath) {
    Remove-Item -LiteralPath $packagePath -Force
}
Write-Host "Packaging $packageName with $($makeAppx.FullName)..."
& $makeAppx.FullName pack /d $packageStage /p $packagePath /o
if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $packagePath -PathType Leaf)) {
    throw "MakeAppx failed to create $packagePath (exit code $LASTEXITCODE)."
}

$verifyDir = Join-Path $dist 'DeskBloom-MSIX-Verify'
if (Test-Path -LiteralPath $verifyDir) {
    Remove-Item -LiteralPath $verifyDir -Recurse -Force
}
& $makeAppx.FullName unpack /p $packagePath /d $verifyDir /o
if ($LASTEXITCODE -ne 0) {
    throw "MakeAppx could not unpack the newly generated MSIX (exit code $LASTEXITCODE)."
}

$verifiedManifest = [xml](Get-Content -LiteralPath (Join-Path $verifyDir 'AppxManifest.xml') -Raw)
$identity = $verifiedManifest.Package.Identity
if ($identity.Name -ne 'ParthKalumali.DeskBloom' -or
    $identity.Publisher -ne 'CN=8301FADE-34B4-429B-B7D4-769191ABCDF8' -or
    $identity.Version -ne $Version -or
    $identity.ProcessorArchitecture -ne 'x64') {
    throw 'The generated MSIX identity does not match the reserved Microsoft Store identity.'
}

foreach ($relative in @('deskbloom-studio.exe', 'deskbloom-daemon.exe', 'resources.pri', 'Assets\StoreLogo.scale-100.png', 'Assets\Square44x44Logo.scale-100.png', 'Assets\Square44x44Logo.targetsize-32_altform-unplated.png', 'Assets\Square150x150Logo.scale-100.png')) {
    if (-not (Test-Path -LiteralPath (Join-Path $verifyDir $relative) -PathType Leaf)) {
        throw "The generated MSIX is missing required content: $relative"
    }
}
foreach ($program in @('deskbloom-studio.exe', 'deskbloom-daemon.exe')) {
    $built = (Get-Item -LiteralPath (Join-Path $verifyDir $program)).VersionInfo.ProductVersion
    if ($built -ne ($Version -replace '\.0$', '')) {
        throw "$program is version $built, not $Version."
    }
}
foreach ($match in [regex]::Matches($manifest, 'Assets\\[^"<]+\.png')) {
    if (-not (Test-Path -LiteralPath (Join-Path $verifyDir $match.Value) -PathType Leaf)) {
        throw "The generated MSIX does not contain $($match.Value)."
    }
}
$media = @(Get-ChildItem -LiteralPath $verifyDir -Recurse -File | Where-Object { $_.Extension -in '.mp4', '.webm', '.mkv' })
if ($media.Count -ne 0) {
    throw "The generated MSIX contains bundled video files: $($media.Name -join ', ')"
}

& (Join-Path $root 'installer\size-report.ps1') -Stage $packageStage -Package $packagePath

# Partner Center recommends an .msixupload container. It is a ZIP containing
# the package; public symbols are optional, but without them Store crash analytics
# will not have app symbol data.
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$uploadFolder = Join-Path $dist 'DeskBloom-MSIX-Upload'
if (Test-Path -LiteralPath $uploadFolder) {
    Remove-Item -LiteralPath $uploadFolder -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $uploadFolder | Out-Null
Copy-Item -LiteralPath $packagePath -Destination $uploadFolder
$uploadPath = Join-Path $dist ([System.IO.Path]::ChangeExtension($packageName, 'msixupload'))
if (Test-Path -LiteralPath $uploadPath) {
    Remove-Item -LiteralPath $uploadPath -Force
}
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $uploadFolder,
    $uploadPath,
    [System.IO.Compression.CompressionLevel]::Optimal,
    $false
)
$uploadArchive = [System.IO.Compression.ZipFile]::OpenRead($uploadPath)
try {
    $uploadEntry = $uploadArchive.Entries | Where-Object { $_.FullName -eq $packageName }
    if (-not $uploadEntry) {
        throw 'The .msixupload archive does not contain the generated MSIX at its root.'
    }
} finally {
    $uploadArchive.Dispose()
}

$hash = (Get-FileHash -LiteralPath $packagePath -Algorithm SHA256).Hash.ToLowerInvariant()
$uploadHash = (Get-FileHash -LiteralPath $uploadPath -Algorithm SHA256).Hash.ToLowerInvariant()
@(
    "$hash *$packageName"
    "$uploadHash *$(Split-Path -Leaf $uploadPath)"
) | Set-Content -LiteralPath (Join-Path $dist 'DeskBloom-MSIX-SHA256SUMS.txt') -Encoding ascii
$sizeMiB = [math]::Round((Get-Item -LiteralPath $packagePath).Length / 1MB, 2)
$uploadMiB = [math]::Round((Get-Item -LiteralPath $uploadPath).Length / 1MB, 2)
Write-Host ''
Write-Host 'MSIX package generated and structurally verified:'
Write-Host "  MSIX:       $packagePath ($sizeMiB MiB)"
Write-Host "  MSIXUPLOAD: $uploadPath ($uploadMiB MiB)"
Write-Host "  SHA-256:    $hash"
Write-Host "  SHA-256 upload: $uploadHash"
Write-Host 'The MSIX is intentionally unsigned for Store submission; Microsoft signs Store-delivered packages.'
