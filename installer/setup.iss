#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

[Setup]
AppId={{8D7B2B9E-7A42-4F55-9A3B-5A8D1C421001}
AppName=System Monitor
AppVersion={#MyAppVersion}
AppPublisher=System Monitor
DefaultDirName={localappdata}\Programs\System Monitor
DefaultGroupName=System Monitor
PrivilegesRequired=lowest
AllowNoIcons=yes
OutputDir=..\target\installer
OutputBaseFilename=SystemMonitor-Setup-{#MyAppVersion}
SetupIconFile=..\icons\icon.ico
UninstallDisplayIcon={app}\system-monitor.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\system-monitor.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\System Monitor"; Filename: "{app}\system-monitor.exe"
Name: "{group}\Uninstall System Monitor"; Filename: "{uninstallexe}"
Name: "{autodesktop}\System Monitor"; Filename: "{app}\system-monitor.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\system-monitor.exe"; Description: "{cm:LaunchProgram,System Monitor}"; Flags: nowait postinstall skipifsilent
