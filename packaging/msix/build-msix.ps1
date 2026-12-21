[CmdletBinding()]
param(
    [ValidatePattern('^\d+\.\d+\.\d+\.\d+$')]
    [string]$Version = '0.1.21.0'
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

Write-Host 'Building and verifying the existing DeskBloom Windows binaries and runtime files...'
& (Join-Path $root 'installer\ci-build.ps1')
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
    'THIRD-PARTY-NOTICES.txt',
    'shaders\examples\tidal_memory.hlsl',
    'shaders\examples\tidal_memory.spv',
    'shaders\examples\orbit_garden.hlsl',
    'shaders\examples\orbit_garden.spv',
    'shaders\examples\velvet_aurora.hlsl',
    'shaders\examples\velvet_aurora.spv'
)
foreach ($relative in $required) {
    $path = Join-Path $stageFromInstaller $relative
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "The existing build did not stage required MSIX content: $relative"
    }
}

$wallpapers = @(Get-ChildItem -LiteralPath (Join-Path $stageFromInstaller 'wallpapers') -File -Filter '*.mp4' -ErrorAction Stop)
if ($wallpapers.Count -ne 5) {
    throw "Expected five bundled MP4 wallpapers, found $($wallpapers.Count)."
}

if (Test-Path -LiteralPath $packageStage) {
    Remove-Item -LiteralPath $packageStage -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $packageStage | Out-Null
Get-ChildItem -LiteralPath $stageFromInstaller -Force | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination $packageStage -Recurse -Force
}

# The EXE installer may omit DXC to meet its own size cap. Keep the Store
# package feature-complete by sourcing the verified DXC toolchain downloaded
# by ci-build.ps1 rather than inheriting that installer-specific omission.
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
$sourceLogo = Join-Path $root 'assets\brand\deskbloom_logo_512.png'
if (-not (Test-Path -LiteralPath $sourceLogo -PathType Leaf)) {
    throw "Missing DeskBloom source logo: $sourceLogo"
}

Add-Type -AssemblyName System.Drawing
$sourceImage = [System.Drawing.Image]::FromFile($sourceLogo)
try {
    foreach ($entry in @(
        @{ Name = 'StoreLogo.png'; Size = 50 },
        @{ Name = 'Square44x44Logo.png'; Size = 44 },
        @{ Name = 'Square150x150Logo.png'; Size = 150 }
    )) {
        $bitmap = [System.Drawing.Bitmap]::new(
            $entry.Size,
            $entry.Size,
            [System.Drawing.Imaging.PixelFormat]::Format32bppArgb
        )
        try {
            $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
            try {
                $graphics.Clear([System.Drawing.Color]::Transparent)
                $graphics.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
                $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
                $graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
                $graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
                $graphics.DrawImage($sourceImage, 0, 0, $entry.Size, $entry.Size)
            } finally {
                $graphics.Dispose()
            }
            $bitmap.Save((Join-Path $assets $entry.Name), [System.Drawing.Imaging.ImageFormat]::Png)
        } finally {
            $bitmap.Dispose()
        }
    }
} finally {
    $sourceImage.Dispose()
}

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

foreach ($relative in @('deskbloom-studio.exe', 'deskbloom-daemon.exe', 'Assets\StoreLogo.png', 'Assets\Square44x44Logo.png', 'Assets\Square150x150Logo.png')) {
    if (-not (Test-Path -LiteralPath (Join-Path $verifyDir $relative) -PathType Leaf)) {
        throw "The generated MSIX is missing required content: $relative"
    }
}
$verifiedWallpapers = @(Get-ChildItem -LiteralPath (Join-Path $verifyDir 'wallpapers') -File -Filter '*.mp4')
if ($verifiedWallpapers.Count -ne 5) {
    throw "Generated MSIX has $($verifiedWallpapers.Count) wallpapers instead of five."
}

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
