; Installer script for Inno Setup. It packs lite-browser.exe into a normal
; Windows setup program (Start menu entry, optional desktop shortcut, uninstaller).

[Setup]
AppName=Lite Browser
AppVersion=0.1.0
AppPublisher=jenkinasmantvydas-sudo
AppCopyright=Copyright (c) 2026 jenkinasmantvydas-sudo
LicenseFile=LICENSE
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

[Registry]
; Lets Windows list Lite Browser under Settings > Default apps (per user, no admin needed).
Root: HKCU; Subkey: "Software\Classes\LiteBrowserURL"; ValueType: string; ValueData: "Lite Browser URL"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\LiteBrowserURL"; ValueName: "URL Protocol"; ValueType: string; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\LiteBrowserURL\DefaultIcon"; ValueType: string; ValueData: "{app}\lite-browser.exe,0"
Root: HKCU; Subkey: "Software\Classes\LiteBrowserURL\shell\open\command"; ValueType: string; ValueData: """"{app}\lite-browser.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\LiteBrowser"; ValueType: string; ValueData: "Lite Browser"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\LiteBrowser\Capabilities"; ValueName: "ApplicationName"; ValueType: string; ValueData: "Lite Browser"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\LiteBrowser\Capabilities"; ValueName: "ApplicationDescription"; ValueType: string; ValueData: "A small, fast, lightweight browser"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\LiteBrowser\Capabilities\URLAssociations"; ValueName: "http"; ValueType: string; ValueData: "LiteBrowserURL"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\LiteBrowser\Capabilities\URLAssociations"; ValueName: "https"; ValueType: string; ValueData: "LiteBrowserURL"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\LiteBrowser\shell\open\command"; ValueType: string; ValueData: """{app}\lite-browser.exe"""
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueName: "LiteBrowser"; ValueType: string; ValueData: "Software\Clients\StartMenuInternet\LiteBrowser\Capabilities"; Flags: uninsdeletevalue

[Files]
Source: "target\release\lite-browser.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Lite Browser"; Filename: "{app}\lite-browser.exe"
Name: "{autodesktop}\Lite Browser"; Filename: "{app}\lite-browser.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\lite-browser.exe"; Description: "Start Lite Browser"; Flags: nowait postinstall skipifsilent
