; Installer script for Inno Setup. It packs lite-browser.exe into a normal
; Windows setup program (Start menu entry, optional desktop shortcut, uninstaller).

[Setup]
AppName=Lite Browser
AppVersion=0.1.0
AppPublisher=Lite Browser
DefaultDirName={autopf}\Lite Browser
DefaultGroupName=Lite Browser
UninstallDisplayIcon={app}\lite-browser.exe
SetupIconFile=assets\icon.ico
OutputDir=Output
OutputBaseFilename=lite-browser-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; Install just for you: no administrator password needed.
PrivilegesRequired=lowest
ArchitecturesInstallIn64BitMode=x64compatible

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"

[Files]
Source: "target\release\lite-browser.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Lite Browser"; Filename: "{app}\lite-browser.exe"
Name: "{autodesktop}\Lite Browser"; Filename: "{app}\lite-browser.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\lite-browser.exe"; Description: "Start Lite Browser"; Flags: nowait postinstall skipifsilent
