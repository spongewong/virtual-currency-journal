#ifndef BuildExe
#error BuildExe is required
#endif
#ifndef ReleaseDirectory
#error ReleaseDirectory is required
#endif
#define AssetDirectory "..\assets"
[Setup]
AppId=BTCDesktopQuote
AppName=虚拟日记
AppVersion=2.21.4
DefaultDirName={localappdata}\Programs\Virtual Diary
OutputDir={#ReleaseDirectory}
OutputBaseFilename=虚拟日记-Windows-x64-安装包
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
DisableProgramGroupPage=yes
Compression=lzma2
SetupIconFile={#AssetDirectory}\app-icon.ico
UninstallDisplayIcon={app}\app-icon.ico
[Tasks]
Name: startup; Description: "登录后自动启动虚拟日记"
[InstallDelete]
Type: files; Name: "{userprograms}\BTC Desktop.lnk"
Type: files; Name: "{userstartup}\BTC Desktop.lnk"
[Files]
Source: "{#BuildExe}"; DestName: "Virtual-Diary.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#AssetDirectory}\app-icon.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#AssetDirectory}\OFL.txt"; DestDir: "{app}"; Flags: ignoreversion
[Icons]
Name: "{userprograms}\虚拟日记"; Filename: "{app}\Virtual-Diary.exe"; IconFilename: "{app}\app-icon.ico"
Name: "{userstartup}\虚拟日记"; Filename: "{app}\Virtual-Diary.exe"; IconFilename: "{app}\app-icon.ico"; Tasks: startup
[Run]
Filename: "{app}\Virtual-Diary.exe"; Description: "打开虚拟日记"; Flags: nowait postinstall skipifsilent
