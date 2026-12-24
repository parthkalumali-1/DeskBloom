# Install the published 0.1.21, give it a used library, upgrade to the new
# setup, and check what happened to the bundled files and library entries.
# Replaces any DeskBloom install and settings of the current user: CI only.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

if (-not $env:CI) {
    throw 'This test overwrites DeskBloom settings and runs only on CI.'
}

$root = Split-Path -Parent $PSScriptRoot
$newSetup = Join-Path $root 'dist\DeskBloom-Setup.exe'
$oldSetup = Join-Path $env:RUNNER_TEMP 'DeskBloom-0.1.21.exe'
$app = Join-Path $env:LOCALAPPDATA 'Programs\DeskBloom'
$data = Join-Path $env:APPDATA 'DeskBloom'
$configPath = Join-Path $data 'config.json'

function Assert($Condition, [string]$Message) {
    if (-not $Condition) { throw "Upgrade test failed: $Message" }
    Write-Host "ok: $Message"
}

function Invoke-Silent([string]$Path) {
    # Wait for this process only; setup leaves the daemon running.
    $process = Start-Process -FilePath $Path -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -PassThru -WindowStyle Hidden
    if (-not $process.WaitForExit(180000)) { throw "$Path timed out" }
    $process.Refresh()
    if ($process.ExitCode -ne 0) { throw "$Path failed: $($process.ExitCode)" }
}

function Stop-Daemon {
    Start-Process -FilePath (Join-Path $app 'deskbloom-daemon.exe') -ArgumentList '--exit' -Wait
    $deadline = (Get-Date).AddSeconds(30)
    while (Get-Process 'deskbloom-daemon' -ErrorAction SilentlyContinue) {
        if ((Get-Date) -gt $deadline) { throw 'The daemon did not exit' }
        Start-Sleep -Milliseconds 300
    }
}

function New-Item121([string]$Id, [string]$Title, [string]$Kind, [string]$Path) {
    [ordered]@{
        id = $Id; title = $Title; kind = $Kind; path = $Path; favorite = $true
        width = 3840; height = 2160; fps = $null; thumbnail = $null
    }
}

Invoke-WebRequest -Uri 'https://github.com/parthkalumali-1/DeskBloom/releases/download/v0.1.21/DeskBloom-Setup.exe' -OutFile $oldSetup -UseBasicParsing
if ((Get-FileHash -LiteralPath $oldSetup).Hash -ne '3d4be60cda7d9568422929ecc4d79b32bcc292bb03c980fe05ecfd8a2fa0ee25') {
    throw 'SHA-256 mismatch for the 0.1.21 setup'
}
Invoke-Silent $oldSetup
Assert (@(Get-ChildItem (Join-Path $app 'wallpapers') -Filter '*.mp4').Count -eq 5) '0.1.21 installed five videos'

# Let first-run setup finish so that it cannot overwrite the prepared library.
$deadline = (Get-Date).AddSeconds(90)
while (-not ((Test-Path $configPath) -and (Get-Content $configPath -Raw | ConvertFrom-Json).seeded_wallpaper_pack)) {
    if ((Get-Date) -gt $deadline) { throw '0.1.21 did not finish its first run' }
    Start-Sleep -Seconds 1
}
Stop-Daemon

$kinds = @{}
foreach ($item in (Get-Content $configPath -Raw | ConvertFrom-Json).library) { $kinds[[IO.Path]::GetExtension($item.path)] = $item.kind }
$ownVideo = Join-Path $app 'wallpapers\my-own.mp4'
Set-Content -LiteralPath $ownVideo -Value 'user file'
$config = Get-Content $configPath -Raw | ConvertFrom-Json
$config.library = @(
    (New-Item121 'video-1' 'Bundled video' $kinds['.mp4'] (Join-Path $app 'wallpapers\gta-6-vice-city-sunset.3840x2160.mp4')),
    (New-Item121 'shader-1' 'My renamed shader' $kinds['.hlsl'] (Join-Path $app 'shaders\examples\orbit_garden.hlsl')),
    (New-Item121 'own-1' 'My own video' $kinds['.mp4'] $ownVideo)
)
$config.current = 'video-1'
$config.assignments = [pscustomobject]@{ 'display-a' = 'video-1'; 'display-b' = 'own-1' }
[IO.File]::WriteAllText($configPath, ($config | ConvertTo-Json -Depth 8))
$cache = Join-Path $data 'playback-cache'
New-Item -ItemType Directory -Force -Path $cache | Out-Null
Set-Content -LiteralPath (Join-Path $cache '0000000000000000-1920x1080.mp4') -Value 'converted copy'

Invoke-Silent $newSetup
$deadline = (Get-Date).AddSeconds(60)
do {
    Start-Sleep -Seconds 1
    $config = Get-Content $configPath -Raw | ConvertFrom-Json
} until ($config.registered_builtins -or (Get-Date) -gt $deadline)
Write-Host ($config | ConvertTo-Json -Depth 8)

Assert ($config.registered_builtins.Count -eq 7) 'the new daemon migrated the library'
Assert ((@(Get-ChildItem (Join-Path $app 'wallpapers') -File).Name -join ',') -eq 'my-own.mp4') 'only the user''s own file is left in the wallpapers folder'
Assert (-not (Test-Path (Join-Path $app 'shaders'))) 'old shader files are gone'
Assert (-not (Get-ChildItem $cache -Filter '*.mp4')) 'converted copies are gone'
$expected = 'deskbloom-quiet-valley,deskbloom-resonance,deskbloom-emberfield,deskbloom-polar-veil,deskbloom-neon-current,deskbloom-block-grid,deskbloom-glass-circle,own-1'
Assert (($config.library.id -join ',') -eq $expected) 'library keeps the user''s video and holds the seven new wallpapers'
Assert ($config.current -eq 'deskbloom-quiet-valley') 'the video is replaced by a built-in shader'
Assert ($config.assignments.'display-a' -eq 'deskbloom-quiet-valley' -and $config.assignments.'display-b' -eq 'own-1') 'display choices are kept'
Assert ($config.notice) 'Studio has a notice to show'

Start-Sleep -Seconds 5
Assert (Get-Process 'deskbloom-daemon' -ErrorAction SilentlyContinue) 'the daemon is running'
$statusPath = Join-Path $env:RUNNER_TEMP 'deskbloom-status.json'
Start-Process -FilePath (Join-Path $app 'deskbloom-daemon.exe') -ArgumentList '--status' -Wait -RedirectStandardOutput $statusPath
Write-Host 'Playback status on this runner (informational):'
(Get-Content $statusPath -Raw | ConvertFrom-Json).snapshot.telemetry | ConvertTo-Json | Write-Host
Get-Content (Join-Path $data 'logs\daemon.log') -Tail 20 -ErrorAction SilentlyContinue | Write-Host

function Wait-Daemon {
    $deadline = (Get-Date).AddSeconds(20)
    while (-not (Get-Process 'deskbloom-daemon' -ErrorAction SilentlyContinue)) {
        if ((Get-Date) -gt $deadline) { return $false }
        Start-Sleep -Milliseconds 300
    }
    $true
}

# Setup used to abort now and then because the old daemon was still closing.
foreach ($round in 1..8) {
    Invoke-Silent $newSetup
    Assert (Wait-Daemon) "silent update $round over a running daemon"
    Start-Sleep -Seconds 2
}

# Make setup fail after it stopped the daemon: keep a program file locked.
$lock = [IO.File]::Open((Join-Path $app 'deskbloom-studio.exe'), 'Open', 'Read', 'Read')
try {
    $process = Start-Process -FilePath $newSetup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/NOCLOSEAPPLICATIONS' -PassThru -WindowStyle Hidden
    if (-not $process.WaitForExit(180000)) { throw 'The blocked setup timed out' }
    $process.Refresh()
    Assert ($process.ExitCode -ne 0) 'setup reports the locked file'
} finally {
    $lock.Dispose()
}
Assert (Wait-Daemon) 'the daemon runs again after a failed setup'

Invoke-Silent (Join-Path $app 'unins000.exe')
Write-Host 'Upgrade from 0.1.21 verified.'
