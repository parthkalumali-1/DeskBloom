#define AppName "DeskBloom"
#define AppVersion "0.1.24"
#define AppPublisher "Parth Kalumali"

[Setup]
AppId={{3C340616-EDCC-4B0B-9A6C-D0D853B35921}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
DefaultDirName={localappdata}\Programs\DeskBloom
DefaultGroupName=DeskBloom
DisableProgramGroupPage=yes
DisableWelcomePage=yes
DisableReadyMemo=yes
DisableDirPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=DeskBloom-Setup
SetupIconFile=..\assets\brand\deskbloom_app.ico
UninstallDisplayIcon={app}\deskbloom-studio.exe
WizardStyle=modern
MinVersion=10.0.17763
Compression=lzma2/ultra64
SolidCompression=yes
CloseApplications=yes
CloseApplicationsFilter=*.exe
RestartApplications=no
SetupLogging=yes
Uninstallable=yes
VersionInfoDescription=DeskBloom Setup
VersionInfoProductName=DeskBloom
VersionInfoProductVersion={#AppVersion}

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "startup"; Description: "Start DeskBloom automatically with Windows"; Flags: checkedonce

[Files]
Source: "..\dist\DeskBloom-Release\deskbloom-daemon.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\DeskBloom-Release\deskbloom-studio.exe"; DestDir: "{app}"; Flags: ignoreversion
#ifdef IncludeDxc
Source: "..\dist\DeskBloom-Release\tools\dxc\dxc.exe"; DestDir: "{app}\tools\dxc"; Flags: ignoreversion
Source: "..\dist\DeskBloom-Release\tools\dxc\dxcompiler.dll"; DestDir: "{app}\tools\dxc"; Flags: ignoreversion
Source: "..\dist\DeskBloom-Release\tools\dxc\LICENCE-MIT.txt"; DestDir: "{app}\tools\dxc"; Flags: ignoreversion
Source: "..\dist\DeskBloom-Release\tools\dxc\LICENSE-LLVM.txt"; DestDir: "{app}\tools\dxc"; Flags: ignoreversion
Source: "..\dist\DeskBloom-Release\tools\dxc\LICENSE-MS.txt"; DestDir: "{app}\tools\dxc"; Flags: ignoreversion
Source: "..\dist\DeskBloom-Release\tools\dxc\LICENSE.TXT"; DestDir: "{app}\tools\dxc"; Flags: ignoreversion
Source: "..\dist\DeskBloom-Release\tools\dxc\ThirdPartyNotices.txt"; DestDir: "{app}\tools\dxc"; Flags: ignoreversion
#endif
Source: "..\dist\DeskBloom-Release\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\DeskBloom-Release\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion

[InstallDelete]
; Files shipped by earlier releases. Name each one so a file the user added is kept.
Type: files; Name: "{app}\wallpapers\dark-crusader-lords-of-the-fallen-ii.1920x1080.mp4"
Type: files; Name: "{app}\wallpapers\gta-6-vice-city-sunset.3840x2160.mp4"
Type: files; Name: "{app}\wallpapers\saber-and-subaru-brz.3840x2160.mp4"
Type: files; Name: "{app}\wallpapers\saber-summer-drive.3840x2160.mp4"
Type: files; Name: "{app}\wallpapers\subaru-awa-garage.3840x2160.mp4"
Type: dirifempty; Name: "{app}\wallpapers"
Type: files; Name: "{app}\shaders\examples\tidal_memory.hlsl"
Type: files; Name: "{app}\shaders\examples\tidal_memory.spv"
Type: files; Name: "{app}\shaders\examples\orbit_garden.hlsl"
Type: files; Name: "{app}\shaders\examples\orbit_garden.spv"
Type: files; Name: "{app}\shaders\examples\velvet_aurora.hlsl"
Type: files; Name: "{app}\shaders\examples\velvet_aurora.spv"
Type: files; Name: "{app}\shaders\examples\anime_multiverse.hlsl"
Type: files; Name: "{app}\shaders\examples\anime_multiverse.spv"
Type: files; Name: "{app}\shaders\examples\nebula_drift.hlsl"
Type: files; Name: "{app}\shaders\examples\nebula_drift.spv"
Type: files; Name: "{app}\shaders\examples\synthwave_grid.hlsl"
Type: files; Name: "{app}\shaders\examples\synthwave_grid.spv"
Type: dirifempty; Name: "{app}\shaders\examples"
Type: dirifempty; Name: "{app}\shaders"

[Icons]
Name: "{autoprograms}\DeskBloom"; Filename: "{app}\deskbloom-studio.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\DeskBloom"; Filename: "{app}\deskbloom-studio.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\deskbloom-daemon.exe"; Parameters: "--enable-startup"; Tasks: startup; Flags: runhidden waituntilterminated
Filename: "{app}\deskbloom-daemon.exe"; WorkingDir: "{app}"; Flags: nowait skipifnotsilent
Filename: "{app}\deskbloom-studio.exe"; Description: "Launch DeskBloom"; WorkingDir: "{app}"; Flags: postinstall nowait skipifsilent
Filename: "{app}\deskbloom-studio.exe"; WorkingDir: "{app}"; Flags: nowait; Check: ShouldRelaunchStudio

[UninstallRun]
Filename: "{app}\deskbloom-daemon.exe"; Parameters: "--exit"; RunOnceId: "StopDeskBloomDaemon"; Flags: runhidden waituntilterminated
Filename: "{app}\deskbloom-daemon.exe"; Parameters: "--disable-startup"; RunOnceId: "RemoveDeskBloomStartup"; Flags: runhidden waituntilterminated

[Code]
function ShouldRelaunchStudio(): Boolean;
begin
  Result := ExpandConstant('{param:RELAUNCHSTUDIO|0}') = '1';
end;

const
  WM_CLOSE = $0010;
  StopTimeoutMs = 15000;
  StopPollMs = 100;

var
  EngineStopped: Boolean;
  Installed: Boolean;

{ Windows refuses write access to a program file while any process runs it. }
function IsProgramFree(const FileName: string): Boolean;
var
  Stream: TFileStream;
begin
  Result := True;
  if not FileExists(FileName) then
    Exit;
  try
    Stream := TFileStream.Create(FileName, fmOpenReadWrite or fmShareDenyNone);
    Stream.Free;
  except
    Result := False;
  end;
end;

procedure StopDeskBloomProcesses();
var
  DaemonPath: string;
  StudioPath: string;
  StudioHwnd: HWND;
  ResultCode: Integer;
  Waited: Integer;
begin
  DaemonPath := ExpandConstant('{app}\deskbloom-daemon.exe');
  StudioPath := ExpandConstant('{app}\deskbloom-studio.exe');
  if CheckForMutexes('Local\DeskBloomDaemon') and FileExists(DaemonPath) then
  begin
    EngineStopped := True;
    Exec(DaemonPath, '--exit', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  end;

  StudioHwnd := FindWindowByWindowName('DeskBloom');
  if StudioHwnd <> 0 then
    PostMessage(StudioHwnd, WM_CLOSE, 0, 0);

  { The mutexes go away shortly before the processes do. Setup aborts a silent
    update when a program is still closing, so wait for the files as well. }
  Waited := 0;
  while (Waited < StopTimeoutMs) and
    (CheckForMutexes('Local\DeskBloomDaemon,Local\DeskBloomStudio') or
     (FindWindowByWindowName('DeskBloom') <> 0) or
     not IsProgramFree(DaemonPath) or not IsProgramFree(StudioPath)) do
  begin
    Sleep(StopPollMs);
    Waited := Waited + StopPollMs;
  end;
  if Waited >= StopTimeoutMs then
    Log('DeskBloom was still closing when the wait ended.');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopDeskBloomProcesses();
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then
    StopDeskBloomProcesses();
  if CurStep = ssPostInstall then
    Installed := True;
end;

{ A cancelled or failed setup must not leave the desktop without a wallpaper. }
procedure DeinitializeSetup();
var
  DaemonPath: string;
  ResultCode: Integer;
begin
  if not EngineStopped or Installed then
    Exit;
  DaemonPath := ExpandConstant('{app}\deskbloom-daemon.exe');
  if FileExists(DaemonPath) then
    Exec(DaemonPath, '', ExpandConstant('{app}'), SW_SHOWNORMAL, ewNoWait, ResultCode);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    StopDeskBloomProcesses();
end;
