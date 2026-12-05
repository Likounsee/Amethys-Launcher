#ifndef AppVersion
  #error AppVersion must be supplied by the release workflow.
#endif
#define AppName "Amethys Launcher"
#define AppExeName "amethys-launcher.exe"
#define RepoRoot GetEnv("GITHUB_WORKSPACE")
#define StageRoot RepoRoot + "\dist\Amethys"
[Setup]
AppId={{A7B2C7D8-3E49-4F60-9A1B-5C6D7E8F9012}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Amethys Launcher
DefaultDirName={localappdata}\Programs\Amethys Launcher
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#RepoRoot}\dist\installers
OutputBaseFilename=Amethys-Launcher-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\{#AppExeName}
SetupIconFile={#StageRoot}\amethys.ico
CloseApplications=yes
RestartApplications=no
Uninstallable=yes
[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked
[Files]
Source: "{#StageRoot}\amethys-launcher.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageRoot}\amethys-agent.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageRoot}\amethysctl.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageRoot}\assets\*"; DestDir: "{app}\assets"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#StageRoot}\languages\*"; DestDir: "{app}\languages"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#StageRoot}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageRoot}\README.md"; DestDir: "{app}"; Flags: ignoreversion
[Icons]
Name: "{autoprograms}\Amethys Launcher"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"
Name: "{autodesktop}\Amethys Launcher"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Tasks: desktopicon
[Run]
Filename: "{app}\{#AppExeName}"; Description: "Launch Amethys Launcher"; Flags: postinstall nowait skipifsilent
