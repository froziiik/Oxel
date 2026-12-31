; Per-user installation. Existing data and settings survive uninstallation.
[Setup]
AppId=dev.oxel.Oxel
AppName=Oxel
AppVersion={#Version}
DefaultDirName={localappdata}\Programs\Oxel
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=Oxel-{#Version}-windows-x64
UninstallDisplayIcon={app}\oxel.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
CloseApplicationsFilter=oxel.exe
RestartApplications=yes

[Files]
Source: "..\target\release\oxel.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Oxel"; Filename: "{app}\oxel.exe"; AppUserModelID: "dev.oxel.Oxel"

[Registry]
Root: HKCU; Subkey: "Software\Classes\oxel"; ValueType: string; ValueName: ""; ValueData: "URL:Oxel Protocol"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\oxel"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\oxel\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\oxel.exe"",0"
Root: HKCU; Subkey: "Software\Classes\oxel\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\oxel.exe"" ""%1"""

[Run]
; Not in a silent installation, as in CI.
Filename: "{app}\oxel.exe"; Description: "{cm:LaunchProgram,Oxel}"; Flags: nowait postinstall skipifsilent
