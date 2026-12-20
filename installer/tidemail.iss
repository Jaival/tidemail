; Per-user installer (Inno Setup 6). Build the release app first; see README.md.
; The mailbox in %LOCALAPPDATA%\Tidemail is not part of the install, so an
; update or uninstall never touches it.

#define Version ReadIni(SourcePath + "..\Cargo.toml", "workspace.package", "version")

[Setup]
; Never change AppId: Windows uses it to update the installed copy.
AppId={{DF8E3BB8-4113-40CF-8954-280DEFCE7AFA}
AppName=Tidemail
AppVersion={#Version}
DefaultDirName={autopf}\Tidemail
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
; Held by a running release build (single_instance.rs).
AppMutex=TidemailRunning
CloseApplications=no
SetupIconFile=..\crates\app\assets\logo\tidemail.ico
UninstallDisplayIcon={app}\tidemail.exe
WizardStyle=modern dynamic
Compression=lzma2
SolidCompression=yes
OutputDir=..\target\installer
OutputBaseFilename=tidemail-setup-{#Version}

[Messages]
SetupAppRunningError=Tidemail is running.%n%nRight-click its tray icon and choose Quit. Then click OK to continue, or Cancel to exit.
UninstallAppRunningError=Tidemail is running.%n%nRight-click its tray icon and choose Quit. Then click OK to continue, or Cancel to exit.

[Files]
Source: "..\target\release\tidemail.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; Same file name and AppUserModelID as notify.rs, so toasts work and a shortcut
; that points to a development build is replaced.
Name: "{autoprograms}\Tidemail"; Filename: "{app}\tidemail.exe"; AppUserModelID: "Tidemail.Tidemail"

[Run]
Filename: "{app}\tidemail.exe"; Description: "Start Tidemail"; Flags: postinstall nowait skipifsilent
