; The installer for Windows, made by scripts\package.ps1 with Inno Setup 6. It installs for
; one user and needs no administrator rights.

#ifndef Version
  #error Use scripts\package.ps1, which passes the version and the folder with the files.
#endif

[Setup]
; Never change this: Windows recognizes an installed Cairn by it.
AppId={{29E028DE-2455-4DD9-B79D-95E72B29C4AF}
AppName=Cairn
AppVersion={#Version}
AppVerName=Cairn {#Version}
VersionInfoVersion={#Version}
DefaultDirName={autopf}\Cairn
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=..\..\assets\logo\icon.ico
UninstallDisplayIcon={app}\cairn.exe
UninstallDisplayName=Cairn
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
OutputDir={#Output}
OutputBaseFilename=cairn-{#Version}-windows-x64-setup

[Messages]
; %1 is the name of the program.
ConfirmUninstall=Remove %1 from this computer?%n%nYour saved hosts and settings stay, and so do passwords in the Credential Manager. To remove those as well, delete the hosts in %1 first.

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Source}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\Cairn"; Filename: "{app}\cairn.exe"
Name: "{autodesktop}\Cairn"; Filename: "{app}\cairn.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\cairn.exe"; Description: "{cm:LaunchProgram,Cairn}"; Flags: nowait postinstall skipifsilent
