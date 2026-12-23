
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

function Get-VerifiedDownload($Url, $Path, $ExpectedHash) {
    Invoke-WebRequest -Uri $Url -OutFile $Path -UseBasicParsing
    if ((Get-FileHash -LiteralPath $Path).Hash -ne $ExpectedHash) {
        throw "SHA-256 mismatch for $Url"
    }
}

$root = Split-Path -Parent $PSScriptRoot
$tools = Join-Path $env:RUNNER_TEMP 'DeskBloom-packaging'
New-Item -ItemType Directory -Path $tools -Force | Out-Null

$innoInstaller = Join-Path $tools 'innosetup.exe'
$innoUrl = 'https://github.com/jrsoftware/issrc/releases/download/is-7_1_1/innosetup-7.1.1-x64.exe'
Get-VerifiedDownload $innoUrl $innoInstaller '8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0'

$inno = Join-Path $tools 'inno'
$process = Start-Process -FilePath $innoInstaller -ArgumentList @(
    '/VERYSILENT', '/NORESTART', '/CURRENTUSER', ('/DIR="{0}"' -f $inno)
) -Wait -PassThru -WindowStyle Hidden

if ($process.ExitCode -ne 0) {
    throw "Inno Setup installation failed: $($process.ExitCode)"
}

$dxcZip = Join-Path $tools 'dxc.zip'
$dxcUrl = 'https://github.com/microsoft/DirectXShaderCompiler/releases/download/v1.10.2611/dxc_2026_11_26.zip'
Get-VerifiedDownload $dxcUrl $dxcZip 'c3a3a2ae487b80907671eb2b141749a875fe316f50de228d1bf20eb96374f113'

$dxcArchive = Join-Path $tools 'dxc-archive'
Expand-Archive -LiteralPath $dxcZip -DestinationPath $dxcArchive

$dxc = Join-Path $tools 'dxc'
New-Item -ItemType Directory -Path $dxc | Out-Null

foreach ($name in 'dxc.exe', 'dxcompiler.dll') {
    Copy-Item -LiteralPath (Join-Path $dxcArchive "bin\x64\$name") -Destination $dxc
}

foreach ($name in 'LICENCE-MIT.txt', 'LICENSE-LLVM.txt', 'LICENSE-MS.txt') {
    Copy-Item -LiteralPath (Join-Path $dxcArchive $name) -Destination $dxc
}

$notices = 'https://raw.githubusercontent.com/microsoft/DirectXShaderCompiler/v1.10.2611'

Get-VerifiedDownload "$notices/LICENSE.TXT" (Join-Path $dxc 'LICENSE.TXT') '27a49e35d1da96eba18fba54bc882667ff0ff8c0254f16f2b6e165d605ba7df8'

Get-VerifiedDownload "$notices/ThirdPartyNotices.txt" (Join-Path $dxc 'ThirdPartyNotices.txt') '19512a5d0a015ef16d167272c164da49a604614a786206212a80ad486ed0be6d'

# The executables embed the committed SPIR-V, so it must match its HLSL source.
foreach ($name in 'tidal_memory', 'orbit_garden', 'velvet_aurora') {
    $source = Join-Path $root "assets\shaders\$name.hlsl"
    $compiled = Join-Path $tools "$name.spv"

    & (Join-Path $dxc 'dxc.exe') -spirv -fvk-use-dx-layout -T ps_6_0 -E fs_main -Fo $compiled $source

    if ($LASTEXITCODE -ne 0) {
        throw "Shader compile failed: $name"
    }
    if ((Get-FileHash -LiteralPath $compiled).Hash -ne (Get-FileHash -LiteralPath (Join-Path $root "assets\shaders\$name.spv")).Hash) {
        throw "assets\shaders\$name.spv is out of date. Rebuild it from $name.hlsl with the pinned DXC."
    }
}

& (Join-Path $PSScriptRoot 'build.ps1') -DxcDirectory $dxc -InnoCompiler (Join-Path $inno 'ISCC.exe')

$dist = Join-Path $root 'dist'
$setup = Join-Path $dist 'DeskBloom-Setup.exe'
$checksum = (Get-FileHash -LiteralPath $setup).Hash.ToLowerInvariant()

# Install DeskBloom and wait ONLY for the installer process.
# Do not use Start-Process -Wait because the installer launches
# the DeskBloom daemon as a background child process.

$arguments = '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART'
$installLog = Join-Path $dist 'DeskBloom-install.log'
$installArguments = @($arguments) + @("/LOG=$installLog")

Write-Host 'Starting silent DeskBloom installation...'

$install = Start-Process -FilePath $setup -ArgumentList $installArguments -PassThru -WindowStyle Hidden

if (-not $install.WaitForExit(180000)) {
    Write-Host 'Installer timed out after 3 minutes. Terminating process tree...'

    & taskkill.exe /PID $install.Id /T /F | Out-Null

    if (Test-Path -LiteralPath $installLog) {
        Get-Content -LiteralPath $installLog -Tail 80 | ForEach-Object {
            Write-Host $_
        }
    }

    throw 'DeskBloom installation timed out.'
}

$install.Refresh()

if ($install.ExitCode -ne 0) {
    if (Test-Path -LiteralPath $installLog) {
        Get-Content -LiteralPath $installLog -Tail 80 | ForEach-Object {
            Write-Host $_
        }
    }

    throw "DeskBloom installation failed: $($install.ExitCode)"
}

Write-Host 'Silent installation completed successfully.'

$app = Join-Path $env:LOCALAPPDATA 'Programs\DeskBloom'
$stage = Join-Path $dist 'DeskBloom-Release'

Write-Host 'Verifying installed file hashes...'

foreach ($file in Get-ChildItem -LiteralPath $stage -Recurse -File) {
    $relative = $file.FullName.Substring($stage.Length + 1)

    if ((Get-FileHash -LiteralPath (Join-Path $app $relative)).Hash -ne (Get-FileHash -LiteralPath $file.FullName).Hash) {
        throw "Installed file does not match: $relative"
    }
}

$expectedDaemon = Join-Path $app 'deskbloom-daemon.exe'

$task = Get-ScheduledTask -TaskName 'DeskBloom' -ErrorAction SilentlyContinue

if ($task) {
    if ($task.State -eq 'Disabled' -or
        $task.Actions.Execute -ne $expectedDaemon -or
        $task.Settings.DisallowStartIfOnBatteries -or
        $task.Settings.StopIfGoingOnBatteries -or
        $task.Settings.ExecutionTimeLimit -ne 'PT0S' -or
        $task.Triggers[0].CimClass.CimClassName -ne 'MSFT_TaskLogonTrigger') {

        throw 'Unexpected DeskBloom startup task'
    }

    Write-Host 'Installed file hashes and startup scheduled task verified.'
} else {
    $runKeyPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'

    $runValue = (Get-ItemProperty -Path $runKeyPath -Name 'DeskBloom' -ErrorAction SilentlyContinue).DeskBloom

    if (-not $runValue -or $runValue.Trim('"') -ne $expectedDaemon) {
        throw 'Missing DeskBloom startup scheduled task and HKCU Run fallback'
    }

    Write-Host 'Installed file hashes and HKCU Run startup fallback verified.'
}

# Uninstall verification

Write-Host 'Starting DeskBloom uninstallation...'

$uninstaller = Join-Path $app 'unins000.exe'

$uninstallLog = Join-Path $dist 'DeskBloom-uninstall.log'
$uninstallArguments = @($arguments) + @("/LOG=$uninstallLog")

$uninstall = Start-Process -FilePath $uninstaller -ArgumentList $uninstallArguments -PassThru -WindowStyle Hidden

if (-not $uninstall.WaitForExit(180000)) {
    Write-Host 'Uninstaller timed out after 3 minutes. Terminating process tree...'

    & taskkill.exe /PID $uninstall.Id /T /F | Out-Null

    if (Test-Path -LiteralPath $uninstallLog) {
        Get-Content -LiteralPath $uninstallLog -Tail 80 | ForEach-Object {
            Write-Host $_
        }
    }

    throw 'DeskBloom uninstallation timed out.'
}

$uninstall.Refresh()

$remainingTask = Get-ScheduledTask -TaskName 'DeskBloom' -ErrorAction SilentlyContinue

$remainingRunValue = (Get-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'DeskBloom' -ErrorAction SilentlyContinue).DeskBloom

if ($uninstall.ExitCode -ne 0 -or
    $remainingTask -or
    $remainingRunValue -or
    (Test-Path -LiteralPath $expectedDaemon)) {

    throw 'DeskBloom uninstall did not remove the app and startup entry'
}

Write-Host 'Uninstall removed the application and startup entry.'

# Final checksum verification

if ((Get-FileHash -LiteralPath $setup).Hash.ToLowerInvariant() -ne $checksum) {
    throw 'Setup hash changed during verification'
}

"$checksum *DeskBloom-Setup.exe" | Set-Content -LiteralPath (Join-Path $dist 'SHA256SUMS.txt') -Encoding ascii

Write-Host 'DeskBloom Windows build verification completed successfully.'