; Inno Setup script for the per-user Windows installer
; (moon-player-X.Y.Z-windows-x64-setup.exe / moon-player-X.Y.Z-windows-arm64-setup.exe). Built by packaging/windows/build-installer.ps1,
; which stages moon-player.exe, libmpv-2.dll, the app-local VC++ runtime DLLs and this folder's
; moon-player.ico into StageDir, then runs ISCC with the defines below.
;
; Installs to %LOCALAPPDATA%\Programs\Moon Player without admin rights, adds a Start menu
; shortcut (and optionally a desktop one) and registers the uninstaller in Settings > Apps.
; Settings, the library and caches (%USERPROFILE%\.config\moon-player etc.) are left on uninstall.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef NameVersion
  #define NameVersion "dev"
#endif
#ifndef Arch
  #define Arch "x64"
#endif
#ifndef StageDir
  #define StageDir "stage"
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif

[Setup]
; Fixed for every version: the same AppId makes a new installer upgrade the old install.
AppId={{6E1B7C52-3F0A-4D8E-9C41-7A5D2E90B3F6}
AppName=Moon Player
AppVersion={#AppVersion}
AppVerName=Moon Player {#NameVersion}
AppPublisher=Luna
AppPublisherURL=https://github.com/Luna-OS/moon-player
AppSupportURL=https://github.com/Luna-OS/moon-player/issues
AppUpdatesURL=https://github.com/Luna-OS/moon-player/releases
AppCopyright=MIT License
VersionInfoVersion={#AppVersion}
VersionInfoProductName=Moon Player
VersionInfoDescription=Moon Player Setup
; Per-user by default ({autopf} = %LOCALAPPDATA%\Programs); /ALLUSERS on the command line
; installs for everyone (Program Files, needs admin).
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=commandline
DefaultDirName={autopf}\Moon Player
DefaultGroupName=Moon Player
DisableProgramGroupPage=yes
DisableDirPage=auto
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
; x64compatible: also Windows 11 on Arm (x64 emulation), though the arm64 installer is native there.
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename=moon-player-{#NameVersion}-windows-{#Arch}-setup
SetupIconFile=moon-player.ico
UninstallDisplayIcon={app}\moon-player.ico
UninstallDisplayName=Moon Player
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Close a running Moon Player (Restart Manager) before files are replaced or removed.
CloseApplications=yes
RestartApplications=no
; Explorer reads the file types again.
ChangesAssociations=yes

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Moon Player"; Filename: "{app}\moon-player.exe"; IconFilename: "{app}\moon-player.ico"; Comment: "Media player"
Name: "{autodesktop}\Moon Player"; Filename: "{app}\moon-player.exe"; IconFilename: "{app}\moon-player.ico"; Comment: "Media player"; Tasks: desktopicon

[Registry]
; "moon-player" in Win+R and Start > Run finds the installed exe.
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\moon-player.exe"; ValueType: string; ValueName: ""; ValueData: "{app}\moon-player.exe"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\moon-player.exe"; ValueType: string; ValueName: "Path"; ValueData: "{app}"

[Run]
; Default apps and "Open with": the list of file types is in src/assoc.rs.
Filename: "{app}\moon-player.exe"; Parameters: "--register-player"; Flags: runhidden; Check: not IsAdminInstallMode
Filename: "{app}\moon-player.exe"; Parameters: "--register-player-all-users"; Flags: runhidden; Check: IsAdminInstallMode
Filename: "{app}\moon-player.exe"; Parameters: "--default-player"; Description: "Make Moon Player the default player (opens the Windows settings)"; Flags: nowait postinstall skipifsilent unchecked
Filename: "{app}\moon-player.exe"; Parameters: "--default-pictures"; Description: "Open pictures with Moon Player too (opens the Windows settings)"; Flags: nowait postinstall skipifsilent unchecked
Filename: "{app}\moon-player.exe"; Description: "{cm:LaunchProgram,Moon Player}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\moon-player.exe"; Parameters: "--unregister-player"; Flags: runhidden; RunOnceId: "types"; Check: not IsAdminInstallMode
Filename: "{app}\moon-player.exe"; Parameters: "--unregister-player-all-users"; Flags: runhidden; RunOnceId: "types-all"; Check: IsAdminInstallMode
