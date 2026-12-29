; Build: pwsh -File installer\package.ps1

#define AppExe "Mindows.exe"
#define AppVersion GetStringFileInfo("..\target\publish\" + AppExe, "ProductVersion")

[Setup]
; Never change AppId: upgrades find the existing install by it.
AppId={{B2942517-9E3F-4699-89A8-47348B8E3006}
AppName=Mindows
AppVersion={#AppVersion}
VersionInfoVersion={#AppVersion}
VersionInfoTextVersion={#AppVersion}
AppPublisher=Kibeom Kwon
; uiAccess only works from a secure location, so this installs to Program Files and needs admin.
PrivilegesRequired=admin
DefaultDirName={autopf}\Mindows
DisableProgramGroupPage=yes
; Outside Program Files uiAccess would not start.
DisableDirPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
AppMutex=Mindows.SingleInstance
CloseApplications=no
UninstallDisplayIcon={app}\{#AppExe}
SetupIconFile=..\Mindows.ico
OutputDir=..\target\installer
OutputBaseFilename=MindowsSetup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"

[Files]
Source: "CodexBar-LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\publish\Mindows.exe"; DestDir: "{app}"; Flags: ignoreversion
; Public part only. uiAccess refuses to start unless the signing certificate is in the machine's trusted roots.
Source: "MindowsSigning.cer"; DestDir: "{tmp}"; Flags: deleteafterinstall

[Icons]
Name: "{autoprograms}\Mindows"; Filename: "{app}\{#AppExe}"
; The taskbar stays hidden if Mindows is killed; Start still opens with the Win key.
Name: "{autoprograms}\Mindows 작업 표시줄 복원"; Filename: "{app}\{#AppExe}"; Parameters: "--restore"

[Run]
; Must precede the launch below: the signed exe fails to start until the certificate is trusted.
Filename: "{sys}\certutil.exe"; Parameters: "-addstore -f Root ""{tmp}\MindowsSigning.cer"""; Flags: runhidden waituntilterminated
Filename: "{app}\{#AppExe}"; Description: "Mindows 실행"; Flags: postinstall nowait skipifsilent shellexec runasoriginaluser

[UninstallRun]
Filename: "{app}\{#AppExe}"; Parameters: "--restore"; Flags: runhidden shellexec waituntilterminated; RunOnceId: "Restore"
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN Mindows /F"; Flags: runhidden; RunOnceId: "LogonTask"

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Exe: String;
  Code: Integer;
begin
  Result := '';
  if RegKeyExists(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{B2942517-9E3F-4699-89A8-47348B8E3006}_is1') then
  begin
    Result := '사용자별로 설치된 기존 Mindows를 먼저 제거하세요.';
    Exit;
  end;
  Exe := ExpandConstant('{app}\{#AppExe}');
  if FileExists(Exe) then
    if not ShellExecAsOriginalUser('', Exe, '--restore', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
      Result := '기존 Mindows 작업 표시줄 복원에 실패했습니다.';
end;
