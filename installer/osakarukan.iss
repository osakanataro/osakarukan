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
SetupIconFile={#SourcePath}..\icons\app.ico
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
Source: "{#Stage}\mozc.dict"; DestDir: "{app}"; Flags: {#Other}{#Stop}
Source: "{#Stage}\english.dict"; DestDir: "{app}"; Flags: {#Other}{#Stop}
Source: "{#Stage}\model\*"; DestDir: "{app}\model"; Flags: {#Other}{#Stop}
Source: "{#Stage}\osakarukan-keyboard.exe"; DestDir: "{app}"; Flags: {#Other}{#Stop}
Source: "{#Stage}\osakarukan-settings.exe"; DestDir: "{app}"; Flags: {#Other}
Source: "{#Stage}\licenses.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\osakarukan.dll"; DestDir: "{app}"; Flags: {#Dll}

#ifndef Inspect
; 前はVisual C++のランタイムを同梱していた
[InstallDelete]
Type: files; Name: "{app}\msvcp140.dll"
Type: files; Name: "{app}\vcomp140.dll"
Type: files; Name: "{app}\vcruntime140.dll"
Type: files; Name: "{app}\vcruntime140_1.dll"

; 手作業で入れた版があったときは、フォルダーがアンインストールの対象にならない
[UninstallDelete]
Type: dirifempty; Name: "{app}\model"
Type: dirifempty; Name: "{app}"

[Icons]
Name: "{commonprograms}\osakarukan の設定"; Filename: "{app}\osakarukan-settings.exe"
Name: "{commonprograms}\osakarukan の画面キーボード"; Filename: "{app}\osakarukan-keyboard.exe"
#endif

#ifndef RuntimeKey
  #define RuntimeKey "SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64"
#endif

[Code]
const
  RuntimePage = 'https://learn.microsoft.com/ja-jp/cpp/windows/latest-supported-vc-redist';

// ビルドに使った版以上の、Visual C++のランタイム（x64）が入っているか
function HasRuntime: Boolean;
var
  Installed, Major, Minor: Cardinal;
begin
  Result := RegQueryDWordValue(HKLM64, '{#RuntimeKey}', 'Installed', Installed) and (Installed = 1)
    and RegQueryDWordValue(HKLM64, '{#RuntimeKey}', 'Major', Major)
    and RegQueryDWordValue(HKLM64, '{#RuntimeKey}', 'Minor', Minor)
    and ((Major > 14) or ((Major = 14) and (Minor >= {#RuntimeMinor})));
end;

#ifndef Inspect
// 前の更新や削除が、再起動を待っているか
function IsRestartPending: Boolean;
var
  Names: String;
begin
  Result := RegQueryMultiStringValue(HKLM64, 'SYSTEM\CurrentControlSet\Control\Session Manager', 'PendingFileRenameOperations', Names)
    and (Pos(Lowercase(ExpandConstant('{commonpf64}\osakarukan\')), Lowercase(Names)) > 0);
end;
#endif

function InitializeSetup: Boolean;
var
  Code: Integer;
begin
#ifndef Inspect
  // Inno Setupも調べるが、赤い×で知らせるので、失敗したように見える。先に調べ、注意の印（mbError）で知らせる
  if IsRestartPending then
  begin
    SuppressibleMsgBox('前回のosakarukanの更新または削除を仕上げるために、PCの再起動が必要です。' + #13#10#13#10
      + '再起動した後に、もう一度このセットアップを実行してください。今回は、まだ何も変更していません。', mbError, MB_OK, IDOK);
    Result := False;
    Exit;
  end;
#endif
  Result := HasRuntime;
  if Result then
    Exit;
  if SuppressibleMsgBox('osakarukanを使うには、Microsoft Visual C++ 再頒布可能パッケージ（X64、14.{#RuntimeMinor}以上）が必要です。このPCには入っていないか、古い版です。' + #13#10#13#10
      + 'Microsoftの配布ページを開きますか？「X64」の欄からダウンロードして、入れてください。',
      mbConfirmation, MB_YESNO, IDNO) <> IDYES then
    Exit;
  if not ShellExecAsOriginalUser('open', RuntimePage, '', '', SW_SHOWNORMAL, ewNoWait, Code) then
    SuppressibleMsgBox('ページを開けませんでした。ブラウザーで次のページを開いてください。' + #13#10#13#10 + RuntimePage, mbError, MB_OK, IDOK);
  while not Result do
  begin
    if SuppressibleMsgBox('Visual C++ 再頒布可能パッケージを入れ終わったら、「再試行」を押してください。', mbInformation, MB_RETRYCANCEL, IDCANCEL) <> IDRETRY then
      Exit;
    Result := HasRuntime;
  end;
end;

#ifndef Inspect
// 変換プロセスは、次にキーを打ったときにDLLが起動し直す。画面キーボードは、変換プロセスが起動し直す
procedure StopServer;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM osakarukan-server.exe /IM osakarukan-keyboard.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// ランタイムを同梱していた版のファイルを消す前に、変換プロセスを止める
procedure CurStepChanged(Step: TSetupStep);
begin
  if Step = ssInstall then
    StopServer;
end;

function ProcessIdToSessionId(Process: Cardinal; var Session: Cardinal): Boolean;
  external 'ProcessIdToSessionId@kernel32.dll stdcall';
function GetCurrentProcessId: Cardinal;
  external 'GetCurrentProcessId@kernel32.dll stdcall';

// サインインしている本人として動いているか。別の管理者が承認したときは、{localappdata}がその管理者のものになる。
// この記録は、画面にサインインした利用者にだけ、サインインの間だけある
function IsSignedInUser: Boolean;
var
  Session: Cardinal;
begin
  Result := ProcessIdToSessionId(GetCurrentProcessId, Session)
    and RegKeyExists(HKCU, 'Volatile Environment\' + IntToStr(Session));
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
    if IsSignedInUser and DirExists(Data) then
      if SuppressibleMsgBox('学習データ、ユーザー辞書、設定、追加した変換モデルも消しますか？消すと元に戻せません。' + #13#10#13#10 + Data,
          mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
        if not DelTree(Data, True, True, True) then
          SuppressibleMsgBox('消せないファイルがありました。サインインし直してから、次のフォルダーを消してください。' + #13#10#13#10 + Data,
            mbError, MB_OK, IDOK);
  end;
end;
#endif
