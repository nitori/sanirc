; Inno Setup script for the Windows installer (docs/releasing.md).
;
;   iscc /DAppVersion=0.1.0 /DSourceExe=path\to\sanirc.exe /O<output dir> sanirc.iss
;
; Installs per user by default (no admin prompt), or for everyone if chosen.
; Never installs portable.txt: an installed sanirc keeps its files in the
; usual per-user folders, which uninstalling leaves alone.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\..\target\release\sanirc.exe"
#endif

[Setup]
; Identifies the app for upgrades and uninstalling. Never change it.
AppId={{45260E98-872E-4E2C-9EF5-CB413DF126C9}
AppName=sanirc
AppVersion={#AppVersion}
AppVerName=sanirc {#AppVersion}
DefaultDirName={autopf}\sanirc
DefaultGroupName=sanirc
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\assets\carrot.ico
UninstallDisplayIcon={app}\sanirc.exe
OutputBaseFilename=sanirc-{#AppVersion}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\sanirc"; Filename: "{app}\sanirc.exe"
Name: "{autodesktop}\sanirc"; Filename: "{app}\sanirc.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\sanirc.exe"; Description: "{cm:LaunchProgram,sanirc}"; Flags: nowait postinstall skipifsilent
