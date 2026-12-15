; Inno Setup. Installiert nur für den angemeldeten Nutzer, ohne Administratorrechte.
#ifndef Version
#define Version "0.1.4"
#endif
[Setup]
AppId={{6C1C6A3E-6C0B-4B0E-9B55-0B6B4B6E5F11}
AppName=Soundboard
AppVersion={#Version}
DefaultDirName={localappdata}\Programs\Soundboard
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
OutputDir=..\dist
OutputBaseFilename=Soundboard-Setup-{#Version}
SetupIconFile=..\crates\app\assets\icon.ico
UninstallDisplayIcon={app}\soundboard.exe
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes
[Languages]
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
[Tasks]
Name: "desktop"; Description: "Symbol auf dem Desktop anlegen"; Flags: unchecked
[Files]
Source: "..\target\release\soundboard.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\Soundboard.streamDeckPlugin"; DestDir: "{app}"; Flags: ignoreversion
[Icons]
Name: "{autoprograms}\Soundboard"; Filename: "{app}\soundboard.exe"
Name: "{autodesktop}\Soundboard"; Filename: "{app}\soundboard.exe"; Tasks: desktop
[Run]
Filename: "{app}\soundboard.exe"; Description: "Soundboard starten"; Flags: nowait postinstall skipifsilent
[Code]
{ Das Soundboard läuft nach dem Schließen des Fensters im Infobereich weiter und hat dann kein Fenster,
  das Windows zum Beenden auffordern könnte. Deshalb beendet es Setup und Deinstallation selbst, sonst
  lässt sich soundboard.exe nicht ersetzen oder löschen (Zugriff verweigert, Code 5). }
procedure StopSoundboard();
var
  R: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM soundboard.exe', '', SW_HIDE, ewWaitUntilTerminated, R);
  if R = 0 then Sleep(800);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopSoundboard();
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  StopSoundboard();
  Result := True;
end;
