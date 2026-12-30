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
Source: "MindowsSigning.cer"; DestDir: "{tmp}"; Flags: deleteafterinstall; AfterInstall: TrustSigner

[Icons]
Name: "{autoprograms}\Mindows"; Filename: "{app}\{#AppExe}"
; Manual recovery if both the host and its guard are stopped.
Name: "{autoprograms}\Mindows 작업 표시줄 복원"; Filename: "{app}\{#AppExe}"; Parameters: "--restore"

[Run]
Filename: "{app}\{#AppExe}"; Description: "Mindows 실행"; Flags: postinstall nowait skipifsilent shellexec runasoriginaluser

[UninstallRun]
Filename: "{app}\{#AppExe}"; Parameters: "--restore"; Flags: runhidden shellexec waituntilterminated; RunOnceId: "Restore"
; Keep RunOnceId so upgrades supersede the old unconditional deletion.
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -NonInteractive -EncodedCommand {#TaskCommand}"; Flags: 64bit runhidden waituntilterminated; RunOnceId: "LogonTask"

[Code]
const
  TrustKey = 'SOFTWARE\Microsoft\SystemCertificates\ROOT\Certificates\{#CertId}';
  OwnerKey = 'SOFTWARE\Mindows\InstalledRoots\{#CertId}';
var
  Added, Installed: Boolean;

procedure RemoveSigner;
var
  Code: Integer;
begin
  if RegKeyExists(HKLM64, TrustKey) then
    if not Exec(ExpandConstant('{sys}\certutil.exe'), '-delstore Root {#CertId}', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
    begin
      SuppressibleMsgBox('Mindows 인증서를 제거하지 못했습니다.', mbError, MB_OK, IDOK);
      Exit;
    end;
  RegDeleteValue(HKLM64, OwnerKey, 'Path');
  RegDeleteKeyIfEmpty(HKLM64, OwnerKey);
end;

procedure TrustSigner;
var
  Code: Integer;
begin
  if RegKeyExists(HKLM64, TrustKey) then Exit;
  if not Exec(ExpandConstant('{sys}\certutil.exe'), ExpandConstant('-addstore Root "{tmp}\MindowsSigning.cer"'), '', SW_HIDE, ewWaitUntilTerminated, Code) or
     (Code <> 0) or not RegKeyExists(HKLM64, TrustKey) then
    RaiseException('Mindows 인증서 등록에 실패했습니다.');
  Added := True;
  if not RegWriteStringValue(HKLM64, OwnerKey, 'Path', ExpandConstant('{app}')) then
    RaiseException('Mindows 인증서 등록 정보를 저장하지 못했습니다.');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then Installed := True;
end;

procedure DeinitializeSetup;
begin
  if Added and not Installed then RemoveSigner;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Owner: String;
begin
  if (CurUninstallStep = usPostUninstall) and RegQueryStringValue(HKLM64, OwnerKey, 'Path', Owner) and
     (CompareText(Owner, ExpandConstant('{app}')) = 0) then
  begin
    if SuppressibleMsgBox('이 설치에서 추가한 Mindows 인증서를 제거할까요? 다른 Mindows 설치본이 사용 중이면 아니요를 선택하세요.', mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
      RemoveSigner;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Exe: String;
  Code: Integer;
begin
  Result := '';
  if CompareText(ExpandConstant('{app}'), ExpandConstant('{autopf}\Mindows')) <> 0 then
  begin
    Result := 'Mindows는 Program Files 기본 경로에 설치해야 합니다.';
    Exit;
  end;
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
