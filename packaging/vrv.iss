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

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Shortcuts:"

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"
Name: "{group}\Uninstall {#AppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "{app}"; Tasks: desktopicon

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
