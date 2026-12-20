; Inno Setup. Installiert nur für den angemeldeten Nutzer, ohne Administratorrechte.
#ifndef Version
#define Version "0.1.15"
#endif
[Setup]
AppId={{6C1C6A3E-6C0B-4B0E-9B55-0B6B4B6E5F11}
AppName=Decoy
AppVersion={#Version}
DefaultDirName={localappdata}\Programs\Decoy
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
OutputDir=..\dist
OutputBaseFilename=Decoy-Setup-{#Version}
SetupIconFile=..\crates\app\assets\icon.ico
UninstallDisplayIcon={app}\Decoy.exe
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
Source: "..\target\release\Decoy.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\Decoy.streamDeckPlugin"; DestDir: "{app}"; Flags: ignoreversion
; Bis 0.1.4 hieß das Programm Soundboard: alte Datei und Verknüpfungen entfernen. Einstellungen und Sounds
; liegen woanders und bleiben.
[InstallDelete]
Type: files; Name: "{app}\Lizenzen.txt"
Type: files; Name: "{app}\soundboard.exe"
Type: files; Name: "{app}\Soundboard.streamDeckPlugin"
Type: files; Name: "{autoprograms}\Soundboard.lnk"
Type: files; Name: "{autodesktop}\Soundboard.lnk"
[Icons]
Name: "{autoprograms}\Decoy"; Filename: "{app}\Decoy.exe"
Name: "{autodesktop}\Decoy"; Filename: "{app}\Decoy.exe"; Tasks: desktop
; Autostart: so erscheint Decoy in den Windows-Einstellungen unter Apps, Autostart. Ein- und ausgeschaltet wird es
; dort. Windows merkt sich das getrennt von diesem Eintrag, ein Update ändert die Wahl also nicht.
[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Decoy"; ValueData: """{app}\Decoy.exe"" --autostart"; Flags: uninsdeletevalue
[Run]
Filename: "{app}\Decoy.exe"; Description: "Decoy starten"; Flags: nowait postinstall skipifsilent
; Update aus Decoy heraus: still installiert, danach startet Decoy wieder
Filename: "{app}\Decoy.exe"; Flags: nowait; Check: RestartAfterUpdate
[Code]
{ Decoy läuft nach dem Schließen des Fensters im Infobereich weiter und hat dann kein Fenster, das Windows
  zum Beenden auffordern könnte. Deshalb beenden Setup und Deinstallation es selbst, sonst lässt sich die
  Programmdatei nicht ersetzen oder löschen (Zugriff verweigert, Code 5). Auch die alte soundboard.exe. }
procedure StopSoundboard();
var
  R: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM Decoy.exe /IM soundboard.exe', '', SW_HIDE, ewWaitUntilTerminated, R);
  Sleep(800);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopSoundboard();
  Result := '';
end;

{ Decoy startet das Setup für ein Update mit /neustart=1 }
function RestartAfterUpdate(): Boolean;
begin
  Result := ExpandConstant('{param:neustart|0}') = '1';
end;

{ Beim Deinstallieren auch vergessen, ob der Autostart an oder aus war }
procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usPostUninstall then
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run', 'Decoy');
end;

function InitializeUninstall(): Boolean;
begin
  StopSoundboard();
  Result := True;
end;
