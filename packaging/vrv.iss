; VRV (REBORN MP) installer (Inno Setup 6). Built by `cargo xtask package --installer`,
; which passes /DStage=<staged app folder> /DOutDir=<output> /DIconFile=<vrv.ico>.
; Per-user install (no admin prompt); the user can switch to all-users in the wizard.

#ifndef Stage
  #define Stage "C:\anime-build\dist\VRV REBORN MP"
#endif
#ifndef OutDir
  #define OutDir "C:\anime-build\dist"
#endif
#ifndef IconFile
  #define IconFile "..\ui\brand\vrv.ico"
#endif
#define AppName "VRV (REBORN MP)"
#define AppExe "vrv-reborn.exe"
; xtask passes /DAppVersion=... (cargo xtask package --version X); else today's date.
#ifndef AppVersion
  #define AppVersion GetDateTimeString('yyyy.mm.dd', '', '')
#endif

[Setup]
AppId={{6F3B2C1A-9D4E-4B7A-8C21-5E0F1A2B3C4D}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=K0NL (unofficial personal project)
AppPublisherURL=https://github.com/K0NL/VRV-REBORN-MP
DefaultDirName={autopf}\VRV REBORN MP
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#OutDir}
OutputBaseFilename=VRV-REBORN-MP-Setup
SetupIconFile={#IconFile}
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
; ultra64 + 4 threads ran the 32-bit compiler out of memory on ~470 MB of
; input; max in a separate process, one thread, fits.
Compression=lzma2/max
SolidCompression=yes
LZMAUseSeparateProcess=yes
LZMANumBlockThreads=1
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
; Explorer re-reads "Open with" after install and uninstall ([Registry]).
ChangesAssociations=yes

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Shortcuts:"

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"
Name: "{group}\Uninstall {#AppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"; Tasks: desktopicon
#if FileExists(Stage + "\server\VRV Server.exe")
; The media server by itself, for a PC that only serves. It's the same one as
; VRV's (Settings > Media server), with the same data.
Name: "{group}\VRV Server"; Filename: "{app}\server\VRV Server.exe"; WorkingDir: "{app}\server"
#endif

; File Explorer: VRV in "Open with" for video files, and in Settings > Apps >
; Default apps. Nothing becomes VRV's on its own: you choose that (Open with >
; Always, or Default apps). Explorer starts VRV with the file; a VRV already
; open takes it from there (src/shell.rs). The types are the ones VRV plays
; (src/library.rs PLAYS; a test in src/shell.rs keeps them the same).
#dim VideoTypes[5] {"mkv", "mp4", "m4v", "mov", "webm"}
; Registered by versions up to 2026.12.22.3, whose engine played them.
#dim FormerTypes[5] {"avi", "ts", "m2ts", "wmv", "flv"}
#define RegKey "Software\VRV REBORN MP"
#define TypeIndex 0
#sub RegisterVideoType
Root: HKA; Subkey: "Software\Classes\VRVREBORNMP.{#VideoTypes[TypeIndex]}"; ValueType: string; ValueName: ""; ValueData: "{#UpperCase(VideoTypes[TypeIndex])} video"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\VRVREBORNMP.{#VideoTypes[TypeIndex]}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#AppExe},0"
Root: HKA; Subkey: "Software\Classes\VRVREBORNMP.{#VideoTypes[TypeIndex]}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" ""%1"""
Root: HKA; Subkey: "Software\Classes\.{#VideoTypes[TypeIndex]}\OpenWithProgids"; ValueType: string; ValueName: "VRVREBORNMP.{#VideoTypes[TypeIndex]}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}\SupportedTypes"; ValueType: string; ValueName: ".{#VideoTypes[TypeIndex]}"; ValueData: ""
Root: HKA; Subkey: "{#RegKey}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".{#VideoTypes[TypeIndex]}"; ValueData: "VRVREBORNMP.{#VideoTypes[TypeIndex]}"
#endsub

#sub ForgetVideoType
Root: HKA; Subkey: "Software\Classes\VRVREBORNMP.{#FormerTypes[TypeIndex]}"; ValueType: none; Flags: deletekey
Root: HKA; Subkey: "Software\Classes\.{#FormerTypes[TypeIndex]}\OpenWithProgids"; ValueType: none; ValueName: "VRVREBORNMP.{#FormerTypes[TypeIndex]}"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}\SupportedTypes"; ValueType: none; ValueName: ".{#FormerTypes[TypeIndex]}"; Flags: deletevalue
Root: HKA; Subkey: "{#RegKey}\Capabilities\FileAssociations"; ValueType: none; ValueName: ".{#FormerTypes[TypeIndex]}"; Flags: deletevalue
#endsub

[Registry]
#for {TypeIndex = 0; TypeIndex < DimOf(FormerTypes); TypeIndex++} ForgetVideoType
#for {TypeIndex = 0; TypeIndex < DimOf(VideoTypes); TypeIndex++} RegisterVideoType
; "Open with" lists VRV by this name, for the types above (SupportedTypes).
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#AppName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" ""%1"""
; Settings > Apps > Default apps.
Root: HKA; Subkey: "{#RegKey}"; Flags: uninsdeletekey
Root: HKA; Subkey: "{#RegKey}\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#AppName}"
Root: HKA; Subkey: "{#RegKey}\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Plays your anime, films and shows, with NVIDIA's RTX effects where the graphics card has them."
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "{#AppName}"; ValueData: "{#RegKey}\Capabilities"; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#AppExe}"; Description: "Start {#AppName}"; Flags: nowait postinstall skipifsilent
; An update from inside VRV (/LAUNCH=1): start it again (see update.iss).
Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"; Flags: nowait; Check: LaunchAfterUpdate

[UninstallDelete]
; Folders the app may create next to itself. Your library/settings in
; %APPDATA%\VRV-REBORN are kept (reinstalling picks them up again).
Type: filesandordirs; Name: "{app}\logs"
; NVIDIA components the app downloaded (Settings > NVIDIA features).
Type: filesandordirs; Name: "{app}\runtime_local"
; What older versions put beside the exe and this one doesn't need: the UI as
; web files, and until 2026.12.22 the former video engine with FFmpeg and its
; shaders. By name, so nothing else in the folder is touched. NVIDIA's files in
; runtime_local stay.
[InstallDelete]
Type: filesandordirs; Name: "{app}\ui"
Type: filesandordirs; Name: "{app}\shaders"
Type: filesandordirs; Name: "{app}\licenses"
Type: files; Name: "{app}\avcodec-63.dll"
Type: files; Name: "{app}\avfilter-12.dll"
Type: files; Name: "{app}\avformat-63.dll"
Type: files; Name: "{app}\avutil-61.dll"
Type: files; Name: "{app}\swresample-7.dll"
Type: files; Name: "{app}\swscale-10.dll"
Type: files; Name: "{app}\concrt140.dll"
Type: files; Name: "{app}\dav1d.dll"
Type: files; Name: "{app}\dovi.dll"
Type: files; Name: "{app}\fribidi-0.dll"
Type: files; Name: "{app}\msvcp140_1.dll"
Type: files; Name: "{app}\msvcp140_2.dll"
Type: files; Name: "{app}\msvcp140_atomic_wait.dll"
Type: files; Name: "{app}\msvcp140_codecvt_ids.dll"
Type: files; Name: "{app}\pkgconf-8.dll"
Type: files; Name: "{app}\vccorlib140.dll"
Type: files; Name: "{app}\vcruntime140_threads.dll"
Type: files; Name: "{app}\veyra_capi.dll"
Type: files; Name: "{app}\z.dll"

#include "update.iss"

#define RunKey "Software\Microsoft\Windows\CurrentVersion\Run"
[Code]
{ The media server keeps running when VRV is closed. It has to end before its
  files, and those of the RTX program it uses, can be replaced or removed;
  one that ran is started again after an update. }
var
  ServerRan: Boolean;

function Server(): String;
begin
  Result := ExpandConstant('{app}\server\VRV Server.exe');
end;

function ServerData(): String;
begin
  Result := '--data "' + ExpandConstant('{userappdata}\VRV-REBORN\server') + '"';
end;

function StopServer(): Boolean;
var
  Code: Integer;
begin
  Result := False;
  if FileExists(Server()) then
    if Exec(Server(), ServerData() + ' --stop', '', SW_HIDE, ewWaitUntilTerminated, Code) then
      Result := Code = 0;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  ServerRan := StopServer();
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if (CurStep = ssPostInstall) and ServerRan and FileExists(Server()) then
    Exec(Server(), ServerData() + ' --app "' + ExpandConstant('{userappdata}\VRV-REBORN') + '" --quiet', '', SW_SHOWNORMAL, ewNoWait, Code);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Command: String;
begin
  if CurUninstallStep = usUninstall then
  begin
    StopServer();
    { It may have been set to start with Windows: this one, not a copy of the
      server that lies somewhere else. }
    if RegQueryStringValue(HKEY_CURRENT_USER, '{#RunKey}', 'VRV Server', Command) then
      if Pos(Lowercase(ExpandConstant('{app}\server\')), Lowercase(Command)) > 0 then
        RegDeleteValue(HKEY_CURRENT_USER, '{#RunKey}', 'VRV Server');
  end;
end;
