; ISCC /DSourceExe=<absolute exe path> /O<output> installer\rust-snip.iss
#ifndef SourceExe
  #error Pass /DSourceExe=<path to RustSnip.exe>
#endif

[Setup]
AppId={{121948B5-1909-47F2-8798-5610C29E42CB}
AppName=RustSnip
AppVersion=1.0.1
AppPublisher=RustSnip contributors
DefaultDirName={localappdata}\Programs\RustSnip
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
MinVersion=10.0.17763
OutputBaseFilename=RustSnip-setup
SetupIconFile=..\shell\assets\rust-snip.ico
UninstallDisplayIcon={app}\RustSnip.exe
WizardStyle=modern dynamic
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
CloseApplicationsFilter=RustSnip.exe
RestartApplications=no

[Languages]
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "RustSnip.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "RustSnip"; ValueData: """{app}\RustSnip.exe"" --background"; Flags: uninsdeletevalue

[Icons]
Name: "{userprograms}\RustSnip"; Filename: "{app}\RustSnip.exe"

[Run]
Filename: "{app}\RustSnip.exe"; Parameters: "--background"; Flags: nowait runasoriginaluser skipifsilent

[UninstallRun]
Filename: "{app}\RustSnip.exe"; Parameters: "--quit"; RunOnceId: "StopRustSnip"; Flags: skipifdoesntexist

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Manager: String;
  Status: Integer;
begin
  Result := '';
  Manager := ExpandConstant('{app}\RustSnip.exe');
  if FileExists(Manager) then
    Exec(Manager, '--quit', ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, Status);
end;
