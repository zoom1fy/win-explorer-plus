; WinExplorer+ per-user installer (Inno Setup 6).
;
; Built by scripts/build-release.ps1, which passes AppVersion, VersionInfoVersion,
; SourceDir and OutputDir with /D overrides. The script can also be compiled by hand:
;
;   ISCC.exe /DAppVersion=0.1.0 /DVersionInfoVersion=0.1.0.0 ^
;     /DSourceDir=..\target\release /DOutputDir=..\dist installer\wxp.iss

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef VersionInfoVersion
  #define VersionInfoVersion "0.1.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\target\release"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

#define AppName "WinExplorer+"
#define AppPublisher "WinExplorer+"
#define AppExeName "wxp-desktop.exe"

[Setup]
; Keep AppId stable across releases so upgrades replace the previous install.
AppId={{BC823FB8-B657-4D22-81C7-C1947FF9EBC0}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
VersionInfoVersion={#VersionInfoVersion}
VersionInfoProductVersion={#VersionInfoVersion}
VersionInfoTextVersion={#AppVersion}
VersionInfoProductName={#AppName}
VersionInfoDescription={#AppName} Setup
DefaultDirName={autopf}\WinExplorer+
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
; Per-user install by default (no UAC); the dialog allows all-users install.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
OutputDir={#OutputDir}
OutputBaseFilename=WinExplorerPlus-{#AppVersion}-x64-setup
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#AppExeName}
UninstallDisplayName={#AppName}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
; Let Restart Manager close a running tray instance before replacing files.
CloseApplications=yes
RestartApplications=no
SetupLogging=yes
#ifdef UseSignTool
; build-release.ps1 defines WxpSign with /S and passes UseSignTool=1.
SignTool=WxpSign
SignedUninstaller=yes
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\wxp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion isreadme

[Icons]
Name: "{autoprograms}\{#AppName}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autoprograms}\{#AppName}\Uninstall {#AppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[Code]
const
  CrLf = #13#10;

var
  RemoveAppData: Boolean;

function InitializeUninstall(): Boolean;
var
  DataDir: String;
begin
  Result := True;
  RemoveAppData := False;
  DataDir := ExpandConstant('{userappdata}\WinExplorerPlus');
  if (not UninstallSilent()) and DirExists(DataDir) then
  begin
    if MsgBox(
      'Also delete saved WinExplorer+ data?' + CrLf + CrLf +
      'This removes sessions, presets, tab aliases, settings and logs from:' +
      CrLf + DataDir + CrLf + CrLf +
      'Choose No to keep your data for a future install.',
      mbConfirmation,
      MB_YESNO or MB_DEFBUTTON2) = IDYES then
      RemoveAppData := True;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    RegDeleteValue(
      HKCU,
      'Software\Microsoft\Windows\CurrentVersion\Run',
      'WinExplorerPlus');
  if (CurUninstallStep = usPostUninstall) and RemoveAppData then
    DelTree(ExpandConstant('{userappdata}\WinExplorerPlus'), True, True, True);
end;
