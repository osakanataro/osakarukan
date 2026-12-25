; osakarukanのWindows用インストーラー。build.ps1から使う
; Stage：配置するファイルのあるフォルダー、Out：出力先、Version：版
; Inspect：中身を取り出すだけの検査用。登録、アンインストールの用意、プロセスの停止をしない

[Setup]
AppId={{D6BC6E91-CAAA-4C04-A18D-8668ECA5770E}
AppName=osakarukan
AppVersion={#Version}
AppVerName=osakarukan {#Version}
AppPublisher=OSAKANA Network
AppCopyright=Copyright (c) 2026 OSAKANA Network (OSAKANA TARO)
DefaultDirName={autopf}\osakarukan
DisableDirPage=yes
DisableProgramGroupPage=yes
; DLLはx64のアプリ用。ARM版のWindowsには対応していない
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.22000
; DLLはほとんどのアプリが読み込んでいる。閉じさせず、再起動のときに入れ替える
CloseApplications=no
RestartApplications=no
SolidCompression=yes
Compression=lzma2/max
WizardStyle=modern
OutputDir={#Out}
UninstallDisplayName=osakarukan
UninstallDisplayIcon={app}\osakarukan-settings.exe
#ifdef Inspect
PrivilegesRequired=lowest
Uninstallable=no
OutputBaseFilename=osakarukan-inspect
#else
PrivilegesRequired=admin
OutputBaseFilename=osakarukan-setup-{#Version}
#endif

[Languages]
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"

[Messages]
ja.FinishedLabel=osakarukanのインストールが終わりました。%n%nWin+Spaceキーでosakarukanを選ぶと使えます。設定は、スタートメニューの「osakarukan の設定」で変えられます。

[Files]
#ifdef Inspect
  #define Dll "ignoreversion"
  #define Other "ignoreversion"
  #define Stop ""
#else
  #define Dll "ignoreversion regserver restartreplace uninsrestartdelete"
  #define Other "ignoreversion restartreplace uninsrestartdelete"
  #define Stop "; BeforeInstall: StopServer"
#endif
Source: "{#Stage}\osakarukan-server.exe"; DestDir: "{app}"; Flags: {#Other}{#Stop}
Source: "{#Stage}\msvcp140.dll"; DestDir: "{app}"; Flags: {#Other}
Source: "{#Stage}\vcomp140.dll"; DestDir: "{app}"; Flags: {#Other}
Source: "{#Stage}\vcruntime140.dll"; DestDir: "{app}"; Flags: {#Other}
Source: "{#Stage}\vcruntime140_1.dll"; DestDir: "{app}"; Flags: {#Other}
Source: "{#Stage}\mozc.dict"; DestDir: "{app}"; Flags: {#Other}{#Stop}
Source: "{#Stage}\model\*"; DestDir: "{app}\model"; Flags: {#Other}{#Stop}
Source: "{#Stage}\osakarukan-settings.exe"; DestDir: "{app}"; Flags: {#Other}
Source: "{#Stage}\licenses.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\osakarukan.dll"; DestDir: "{app}"; Flags: {#Dll}

#ifndef Inspect
; 手作業で入れた版があったときは、フォルダーがアンインストールの対象にならない
[UninstallDelete]
Type: dirifempty; Name: "{app}\model"
Type: dirifempty; Name: "{app}"

[Icons]
Name: "{commonprograms}\osakarukan の設定"; Filename: "{app}\osakarukan-settings.exe"

[Code]
// 変換プロセスは、次にキーを打ったときにDLLが起動し直す
procedure StopServer;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM osakarukan-server.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Data: String;
begin
  if Step = usUninstall then
    StopServer;
  if Step = usPostUninstall then
  begin
    StopServer;
    Data := ExpandConstant('{localappdata}\osakarukan');
    if DirExists(Data) then
      if SuppressibleMsgBox('学習データ、ユーザー辞書、設定も消しますか？消すと元に戻せません。' + #13#10#13#10 + Data,
          mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
        if not DelTree(Data, True, True, True) then
          SuppressibleMsgBox('消せないファイルがありました。サインインし直してから、次のフォルダーを消してください。' + #13#10#13#10 + Data,
            mbError, MB_OK, IDOK);
  end;
end;
#endif
