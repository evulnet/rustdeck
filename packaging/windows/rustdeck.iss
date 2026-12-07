; Inno Setup 6 script for the Windows installer (rustdeck-VERSION-windows-x64-setup.exe).
; The release workflow builds it from the release exes:
;   iscc /DAppVersion=1.0.0 /DSrc=<dir with the exes and docs> /O<outdir> packaging\windows\rustdeck.iss
;
; Per-user: no admin prompt, installs under %LOCALAPPDATA%\Programs\rustdeck.
; "Start at login" writes the same Run-key value the tray's own menu item does
; (sd-config autostart.rs), so either can turn it off again. Uninstalling
; leaves the config (profiles, tokens, images) where it is.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef Src
  #define Src "..\..\target\release"
#endif

[Setup]
; Never change the AppId: upgrades and the uninstall entry are keyed on it.
AppId={{6B0E2C1D-7F43-4B7A-9C55-2E1D8A6F3B90}
AppName=rustdeck
AppVersion={#AppVersion}
AppVerName=rustdeck {#AppVersion}
AppPublisher=evulnet
AppPublisherURL=https://github.com/evulnet/rustdeck
AppSupportURL=https://github.com/evulnet/rustdeck/issues
PrivilegesRequired=lowest
DefaultDirName={autopf}\rustdeck
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=rustdeck.ico
UninstallDisplayIcon={app}\rustdeck-tray.exe
UninstallDisplayName=rustdeck
ChangesEnvironment=yes
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
OutputBaseFilename=rustdeck-{#AppVersion}-windows-x64-setup

[Tasks]
Name: autostart; Description: "Start rustdeck when I sign in"
Name: addtopath; Description: "Add streamdeck-cli to my PATH"; Flags: unchecked

[Files]
Source: "{#Src}\rustdeck-tray.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Src}\streamdeck-ui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Src}\streamdeck-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Src}\streamdeckd.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Src}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#Src}\README.md"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#Src}\install.md"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist

[Icons]
Name: "{autoprograms}\rustdeck"; Filename: "{app}\rustdeck-tray.exe"; Comment: "Stream Deck keys, in the notification area"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "rustdeck"; ValueData: """{app}\rustdeck-tray.exe"""; Tasks: autostart
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: addtopath; Check: NotInPath(ExpandConstant('{app}'))

[Run]
; The tray opens the window itself the first time (no config yet).
Filename: "{app}\rustdeck-tray.exe"; Description: "Start rustdeck now"; Flags: nowait postinstall skipifsilent

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  EnvKey = 'Environment';

// The tray, window and daemon hold the exes open (and the tray the deck).
procedure StopRustdeck();
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'),
    '/F /IM rustdeck-tray.exe /IM streamdeck-ui.exe /IM streamdeckd.exe',
    '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRustdeck();
  Result := '';
end;

function NotInPath(Dir: string): Boolean;
var
  P: string;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', P) then
    Result := True
  else
    Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(P) + ';') = 0;
end;

procedure RemoveFromPath(Dir: string);
var
  P, U, D: string;
  I: Integer;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', P) then
    exit;
  U := ';' + P + ';';
  D := ';' + Dir + ';';
  I := Pos(Uppercase(D), Uppercase(U));
  if I = 0 then
    exit;
  // Drop ";Dir", keeping the separator after it.
  Delete(U, I, Length(D) - 1);
  RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Copy(U, 2, Length(U) - 2));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  V: string;
begin
  if CurUninstallStep = usUninstall then
  begin
    StopRustdeck();
    // Set by this installer or by the tray's "Start at login"; leave one
    // that starts some other copy (a build of your own, say).
    if RegQueryStringValue(HKCU, RunKey, 'rustdeck', V) and
       (Pos(Uppercase(ExpandConstant('{app}\rustdeck-tray.exe')), Uppercase(V)) > 0) then
      RegDeleteValue(HKCU, RunKey, 'rustdeck');
    RemoveFromPath(ExpandConstant('{app}'));
  end;
end;
