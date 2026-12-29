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
; Licence texts of what is in the exe. README.md says how to make libraries.txt.
Source: "..\LICENSE"; DestDir: "{app}\licenses"; DestName: "tidemail.txt"; Flags: ignoreversion
Source: "..\target\licenses\libraries.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "licenses\*.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\crates\app\assets\fonts\OFL.txt"; DestDir: "{app}\licenses\fonts"; Flags: ignoreversion recursesubdirs
Source: "..\crates\app\assets\fonts\TRADEMARKS.md"; DestDir: "{app}\licenses\fonts"; Flags: ignoreversion recursesubdirs

[Icons]
; Same file name and AppUserModelID as notify.rs, so toasts work and a shortcut
; that points to a development build is replaced.
Name: "{autoprograms}\Tidemail"; Filename: "{app}\tidemail.exe"; AppUserModelID: "Tidemail.Tidemail"

[Run]
Filename: "{app}\tidemail.exe"; Description: "Start Tidemail"; Flags: postinstall nowait skipifsilent

[Code]
const
  WebView2Key = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';
  WebView2Page = 'https://developer.microsoft.com/microsoft-edge/webview2/#download-the-webview2-runtime';

function HasVersion(Root: Integer; Key: String): Boolean;
var
  Version: String;
begin
  Result := RegQueryStringValue(Root, Key, 'pv', Version)
    and (Version <> '') and (Version <> '0.0.0.0');
end;

// The reader shows HTML mail with WebView2. Windows 11 has it, but it can be
// removed.
procedure CurStepChanged(CurStep: TSetupStep);
var
  Error: Integer;
begin
  if (CurStep <> ssPostInstall) or WizardSilent then
    Exit;
  if HasVersion(HKLM32, 'SOFTWARE\' + WebView2Key) or HasVersion(HKCU, 'Software\' + WebView2Key) then
    Exit;
  if MsgBox('Tidemail needs the Microsoft Edge WebView2 Runtime to show messages, and this PC does not have it.'
    + #13#10#13#10 + 'Open the download page now? Choose the Evergreen Bootstrapper there.', mbConfirmation, MB_YESNO) = IDYES then
    ShellExec('open', WebView2Page, '', '', SW_SHOWNORMAL, ewNoWait, Error);
end;
