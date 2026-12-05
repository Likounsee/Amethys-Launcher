#ifndef AppVersion
  #error AppVersion must be supplied by the release workflow.
#endif
#define AppName "Amethys Launcher"
#define AppExeName "amethys-launcher.exe"
#define RepoRoot GetEnv("GITHUB_WORKSPACE")
[Setup]
AppId={{A7B2C7D8-3E49-4F60-9A1B-5C6D7E8F9012}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Amethys Launcher
DefaultDirName={localappdata}\Programs\Amethys Launcher
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
OutputDir={#RepoRoot}\dist\installers
OutputBaseFilename=Amethys-Launcher-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\{#AppExeName}
CloseApplications=yes
RestartApplications=no
Uninstallable=yes
[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked
[Files]
Source: "{#RepoRoot}\dist\amethys-launcher.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\dist\amethys-agent.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\dist\amethysctl.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\dist\assets\*"; DestDir: "{app}\assets"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#RepoRoot}\dist\languages\*"; DestDir: "{app}\languages"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#RepoRoot}\dist\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\dist\README.md"; DestDir: "{app}"; Flags: ignoreversion
[Icons]
Name: "{autoprograms}\Amethys Launcher"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"
Name: "{autodesktop}\Amethys Launcher"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Tasks: desktopicon
[Run]
Filename: "{app}\{#AppExeName}"; Description: "Launch Amethys Launcher"; Flags: postinstall nowait skipifsilent
