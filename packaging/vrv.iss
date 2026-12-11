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

; File Explorer: VRV in "Open with" for video files, and in Settings > Apps >
; Default apps. Nothing becomes VRV's on its own: you choose that (Open with >
; Always, or Default apps). Explorer starts VRV with the file; a VRV already
; open takes it from there (src/shell.rs). The types are the ones VRV calls
; video (src/library.rs VIDEO_EXT; a test in src/shell.rs keeps them the same).
#dim VideoTypes[10] {"mkv", "mp4", "m4v", "avi", "mov", "webm", "ts", "m2ts", "wmv", "flv"}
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

[Registry]
#for {TypeIndex = 0; TypeIndex < DimOf(VideoTypes); TypeIndex++} RegisterVideoType
; "Open with" lists VRV by this name, for the types above (SupportedTypes).
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#AppName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExe}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" ""%1"""
; Settings > Apps > Default apps.
Root: HKA; Subkey: "{#RegKey}"; Flags: uninsdeletekey
Root: HKA; Subkey: "{#RegKey}\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#AppName}"
Root: HKA; Subkey: "{#RegKey}\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Plays your anime and other videos with Veyra's video engine."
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
; Older versions had the UI as web files next to the exe; this one has it
; compiled in, so remove those on upgrade.
[InstallDelete]
Type: filesandordirs; Name: "{app}\ui"

#include "update.iss"
