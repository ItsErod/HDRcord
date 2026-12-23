#define MyAppName "HDRcord"
#define MyAppVersion GetEnv("HDRCORD_VERSION")
#define MyAppExeName "HDRcord.exe"

#if MyAppVersion == ""
  #define MyAppVersion "1.0.0"
#endif

[Setup]
AppId={{8F3C2A91-6B47-4E1D-9C55-2A7D0B4E91C3}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=HDRcord
AppPublisherURL=https://github.com/ItsErod/HDRcord
DefaultDirName={autopf}\HDRcord
DefaultGroupName=HDRcord
DisableProgramGroupPage=yes
OutputDir=..\dist
OutputBaseFilename=HDRcord-Setup
Compression=lzma
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64
PrivilegesRequired=lowest
WizardStyle=modern
UninstallDisplayIcon={app}\{#MyAppExeName}

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked

[Files]
Source: "..\dist\HDRcord.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\HDRcord"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\HDRcord"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "Launch HDRcord"; Flags: nowait postinstall skipifsilent
