; Inno Setup Script for Hashbrowny (hsb.exe) on Windows
#define MyAppName "Hashbrowny"
#define MyAppVersion "0.1.0"
#define MyAppPublisher "Hashbrowny Systems Engineering"
#define MyAppURL "https://hashbrowny.sh"
#define MyAppExeName "hsb.exe"

[Setup]
AppId={{E4D6B821-7C12-4F55-9A3B-5B1E9C2A4D01}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
DefaultDirName={autopf}\Hashbrowny
DefaultGroupName=Hashbrowny
AllowNoIcons=yes
ChangesEnvironment=yes
ChangesAssociations=yes
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\target\windows-installer
OutputBaseFilename=Hashbrowny-Setup-{#MyAppVersion}
Compression=lzma
SolidCompression=yes
WizardStyle=modern
#if FileExists("..\..\target\windows-installer\hashbrowny.ico")
SetupIconFile=..\..\target\windows-installer\hashbrowny.ico
#endif

[Files]
Source: "..\..\target\x86_64-pc-windows-msvc\release\hsb.exe"; DestDir: "{app}\bin"; Flags: ignoreversion
Source: "..\..\installers\linux\hashbrowny.svg"; DestDir: "{app}\share"; Flags: ignoreversion

[Icons]
Name: "{group}\Hashbrowny"; Filename: "wt.exe"; Parameters: """{app}\bin\{#MyAppExeName}"""; WorkingDir: "{userdocs}"; Comment: "Open Hashbrowny (hsb) in Windows Terminal"
Name: "{group}\Hashbrowny (Console Fallback)"; Filename: "{app}\bin\{#MyAppExeName}"; WorkingDir: "{userdocs}"
Name: "{group}\Uninstall Hashbrowny"; Filename: "{uninstallexe}"

[Registry]
; Add Hashbrowny bin directory to System PATH
Root: HKLM; Subkey: "SYSTEM\CurrentControlSet\Control\Session Manager\Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}\bin"; Check: NeedsAddPath('{app}\bin')

; Associate .hsb extension with Hashbrowny
Root: HKCR; Subkey: ".hsb"; ValueType: string; ValueName: ""; ValueData: "Hashbrowny.Script"; Flags: uninsdeletevalue
Root: HKCR; Subkey: "Hashbrowny.Script"; ValueType: string; ValueName: ""; ValueData: "Hashbrowny Structured English Script"; Flags: uninsdeletekey
Root: HKCR; Subkey: "Hashbrowny.Script\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\bin\{#MyAppExeName}"" ""%1"" %*"

[Code]
function NeedsAddPath(Param: string): boolean;
var
  OrigPath: string;
begin
  if not RegQueryStringValue(HKEY_LOCAL_MACHINE,
    'SYSTEM\CurrentControlSet\Control\Session Manager\Environment',
    'Path', OrigPath)
  then begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Param + ';', ';' + OrigPath + ';') = 0;
end;
