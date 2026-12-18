; Inno Setup script for the NotepadRS Windows installer.
;
; Build from the repository root (Inno Setup 6):
;   iscc packaging/windows/notepadrs.iss /DAppVersion=0.1.0
;
; Optional defines:
;   AppVersion   human readable version shown in the wizard (default 0.1.0)
;   VersionNum   numeric x.y.z[.w] version for file properties (default AppVersion)
;   SourceDir    directory containing notepadrs.exe (default ..\..\target\release)
;   OutputDir    directory for the setup .exe (default ..\..\dist)
;   RepoRoot     repository root with README.md / samples / packaging (default ..\..)
;   ArchSuffix   architecture suffix in the setup file name (default x86_64)
;   AllowedArch  Inno Setup architecture expression (default x64compatible;
;                use arm64 for the native Windows on ARM build)
; Paths are resolved relative to this script when not overridden.

#define MyAppName "NotepadRS"
#define MyAppPublisher "NotepadRS contributors"
#define MyAppURL "https://github.com/luckzylp/notepadrs"
#define MyAppExeName "notepadrs.exe"

#ifndef AppVersion
  #define AppVersion "0.2.3"
#endif
#ifndef VersionNum
  #define VersionNum AppVersion
#endif
#ifndef RepoRoot
  #define RepoRoot "..\.."
#endif
#ifndef SourceDir
  #define SourceDir "..\..\target\release"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif
#ifndef ArchSuffix
  #define ArchSuffix "x86_64"
#endif
#ifndef AllowedArch
  #define AllowedArch "x64compatible"
#endif

[Setup]
AppId={{8E4B7D3A-6C42-4F0B-9E2A-5D3B7C1F9A64}
AppName={#MyAppName}
AppVersion={#AppVersion}
AppVerName={#MyAppName} {#AppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}
VersionInfoVersion={#VersionNum}
VersionInfoProductName={#MyAppName}
VersionInfoProductVersion={#VersionNum}
VersionInfoDescription={#MyAppName} Setup
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
DisableWelcomePage=no
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir={#OutputDir}
OutputBaseFilename=notepadrs-{#AppVersion}-windows-{#ArchSuffix}-setup
SetupIconFile={#RepoRoot}\packaging\icons\notepadrs.ico
UninstallDisplayIcon={app}\notepadrs.ico
UninstallDisplayName={#MyAppName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed={#AllowedArch}
ArchitecturesInstallIn64BitMode={#AllowedArch}
MinVersion=10.0.17763
ChangesAssociations=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "filecontextmenu"; Description: "Add 'Open with NotepadRS' to the file context menu"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#SourceDir}\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\packaging\icons\notepadrs.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\samples\*"; DestDir: "{app}\samples"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\notepadrs.ico"
Name: "{group}\{cm:UninstallProgram,{#MyAppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\notepadrs.ico"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Classes\*\shell\NotepadRS"; ValueType: string; ValueData: "Open with NotepadRS"; Flags: uninsdeletekey; Tasks: filecontextmenu
Root: HKCU; Subkey: "Software\Classes\*\shell\NotepadRS"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\notepadrs.exe,0"; Flags: uninsdeletevalue; Tasks: filecontextmenu
Root: HKCU; Subkey: "Software\Classes\*\shell\NotepadRS\command"; ValueType: string; ValueData: """{app}\notepadrs.exe"" ""%1"""; Flags: uninsdeletekey; Tasks: filecontextmenu

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
