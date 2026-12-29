[Setup]
AppId=io.github.minnow.Torrents
AppName=Minnow
AppVersion={#Version}
VersionInfoVersion={#Version}.0
VersionInfoProductName=Minnow
VersionInfoProductVersion={#Version}.0
VersionInfoProductTextVersion={#Version}
AppPublisher=Minnow
AppPublisherURL=https://github.com/fazin-ahamed/minnow
DefaultDirName={localappdata}\Programs\Minnow
DefaultGroupName=Minnow
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir=..\target\installers
OutputBaseFilename=Minnow-{#Version}-Windows-x64-Setup
SetupIconFile=..\target\bundle\minnow.ico
UninstallDisplayIcon={app}\minnow.ico
WizardStyle=modern
Compression=lzma2/normal
SolidCompression=yes
ChangesAssociations=yes

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "..\target\bundle\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Minnow"; Filename: "{app}\bin\minnow.exe"; IconFilename: "{app}\minnow.ico"
Name: "{autodesktop}\Minnow"; Filename: "{app}\bin\minnow.exe"; IconFilename: "{app}\minnow.ico"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Classes\.torrent\OpenWithProgids"; ValueType: string; ValueName: "Minnow.Torrent"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\Minnow.Torrent"; ValueType: string; ValueData: "BitTorrent file"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Minnow.Torrent\DefaultIcon"; ValueType: string; ValueData: "{app}\minnow.ico"
Root: HKCU; Subkey: "Software\Classes\Minnow.Torrent\shell\open\command"; ValueType: string; ValueData: """{app}\bin\minnow.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\Minnow.Magnet"; ValueType: string; ValueData: "URL:Minnow Magnet"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Minnow.Magnet"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\Minnow.Magnet\shell\open\command"; ValueType: string; ValueData: """{app}\bin\minnow.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Minnow\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "BitTorrent client"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Minnow\Capabilities\URLAssociations"; ValueType: string; ValueName: "magnet"; ValueData: "Minnow.Magnet"
Root: HKCU; Subkey: "Software\Minnow\Capabilities\FileAssociations"; ValueType: string; ValueName: ".torrent"; ValueData: "Minnow.Torrent"
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "Minnow"; ValueData: "Software\Minnow\Capabilities"; Flags: uninsdeletevalue

[Run]
Filename: "{app}\bin\minnow.exe"; Description: "Launch Minnow"; Flags: nowait postinstall skipifsilent
