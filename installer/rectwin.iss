; Inno Setup script for rectwin. Build with installer\build.ps1, which passes
; the version from Cargo.toml:  ISCC /DAppVersion=0.1.0 installer\rectwin.iss
;
; Per-user install: no admin rights, no UAC prompt.
;   %LocalAppData%\Programs\rectwin, Start menu shortcut, optional autostart,
;   an entry under Settings > Apps > Installed apps.
; Silent:  rectwin-<ver>-x64-setup.exe /VERYSILENT /SUPPRESSMSGBOXES
;          add /TASKS="" to skip the autostart entry.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
; Never change AppId: it is how upgrades find the previous install.
AppId={{6B0E1C52-3D0B-4B8E-9E55-7A1D0C2F4A61}
AppName=rectwin
AppVersion={#AppVersion}
AppVerName=rectwin {#AppVersion}
AppPublisher=rectwin
AppComments=Hotkey window snapping. Rust port of RectangleWin.
VersionInfoVersion={#AppVersion}
VersionInfoDescription=rectwin setup

PrivilegesRequired=lowest
DefaultDirName={autopf}\rectwin
DisableProgramGroupPage=yes
DisableDirPage=auto
DisableReadyPage=yes
ArchitecturesAllowed=x64compatible
MinVersion=10.0.17763

SourceDir=..
OutputDir=dist
OutputBaseFilename=rectwin-{#AppVersion}-x64-setup
SetupIconFile=assets\rectwin.ico
UninstallDisplayIcon={app}\rectwin.exe
UninstallDisplayName=rectwin
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes

; The running instance is closed by the [Code] below, so Restart Manager and
; its "close applications" page are not needed.
CloseApplications=no

[Tasks]
Name: "autostart"; Description: "Start rectwin when I sign in"

[Files]
Source: "target\release\rectwin.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "NOTICE"; DestDir: "{app}"; DestName: "NOTICE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\rectwin"; Filename: "{app}\rectwin.exe"; Comment: "Hotkey window snapping"

[Registry]
; Same value the tray menu's "Run on startup" writes: the quoted exe path.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; \
  ValueName: "rectwin"; ValueData: """{app}\rectwin.exe"""; Tasks: autostart

[Run]
; No skipifsilent: a silent install or upgrade also (re)starts rectwin.
Filename: "{app}\rectwin.exe"; Description: "Start rectwin now"; Flags: nowait postinstall

[Code]
const
  WM_CLOSE = $0010;
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

{ rectwin has no visible window; its hidden one has the class "rectwin" and
  exits cleanly (removing the tray icon) on WM_CLOSE. }
function CloseRectwin(): Boolean;
var
  Wnd: HWND;
  Tries: Integer;
begin
  Wnd := FindWindowByClassName('rectwin');
  if Wnd <> 0 then
    PostMessage(Wnd, WM_CLOSE, 0, 0);
  Tries := 0;
  while (FindWindowByClassName('rectwin') <> 0) and (Tries < 50) do
  begin
    Sleep(100);
    Tries := Tries + 1;
  end;
  { Give the process a moment to exit and release the exe after the window is gone. }
  if Wnd <> 0 then
    Sleep(300);
  Result := FindWindowByClassName('rectwin') = 0;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if not CloseRectwin() then
    Result := 'rectwin is still running. Quit it from the tray icon and run setup again.';
end;

function InitializeUninstall(): Boolean;
begin
  Result := CloseRectwin();
  if not Result then
    MsgBox('rectwin is still running. Quit it from the tray icon and try again.', mbError, MB_OK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  { The autostart value may have been written by the tray menu instead of by
    setup, so remove it explicitly. }
  if CurUninstallStep = usUninstall then
    RegDeleteValue(HKEY_CURRENT_USER, RunKey, 'rectwin');
end;
