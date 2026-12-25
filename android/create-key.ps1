# 配布用の署名鍵を作る。1度だけ行う。手順はSIGNING.mdにある。
#
# 環境変数JAVA_HOMEにJDKのフォルダーを指定する。パスワードは画面で尋ね、どこにも保存しない。
param(
    # リポジトリの外に置く
    [string]$Key = "$HOME\osakarukan-key\osakarukan-release.p12",
    # 証明書の指紋を書くファイル。公開してよい
    [string]$Record = "$PSScriptRoot\release-certificate.txt",
    # 自動の試験用。省くと画面で尋ねる
    [string]$PasswordFile
)
$ErrorActionPreference = 'Stop'

$keytool = "$env:JAVA_HOME\bin\keytool.exe"
if (-not (Test-Path $keytool)) { throw '環境変数JAVA_HOMEに、JDK 21のフォルダーを指定してください' }
$Key = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Key)
$root = Split-Path $PSScriptRoot
if ($Key.StartsWith("$root\", 'OrdinalIgnoreCase')) { throw '鍵は、リポジトリの外に置いてください' }
if (Test-Path $Key) { throw "鍵がすでにあるので、何もしませんでした：$Key" }
if (Test-Path $Record) { throw "配布用の鍵はすでに決まっています。控えから戻してください：$Record" }

New-Item -ItemType Directory -Force (Split-Path $Key) | Out-Null
$password = if ($PasswordFile) { '-storepass:file', $PasswordFile } else { @() }
$certificate = "$Key.cer"

$ErrorActionPreference = 'Continue'
'新しいパスワードを2回入力してください。英数字と記号で、12文字以上を勧めます。入力した文字は表示されません。'
& $keytool -genkeypair -keystore $Key -storetype PKCS12 -alias osakarukan -keyalg RSA -keysize 4096 `
    -sigalg SHA256withRSA -validity 18250 -dname 'CN=OSAKANA TARO, O=OSAKANA Network' @password
if ($LASTEXITCODE -or -not (Test-Path $Key)) { throw '鍵を作れませんでした' }
''
'確認のため、同じパスワードをもう一度入力してください。'
& $keytool -exportcert -keystore $Key -alias osakarukan -file $certificate @password
if ($LASTEXITCODE) { throw "パスワードを確認できませんでした。覚えていなければ、$Key を消して、やり直してください" }
$ErrorActionPreference = 'Stop'

$hash = (Get-FileHash $certificate -Algorithm SHA256).Hash.ToLower()
Remove-Item $certificate
[IO.File]::WriteAllText($Record, "$hash`n")
''
"鍵　：$Key"
"指紋：$hash"
'次に、鍵のファイルをUSBメモリーなどに控え、パスワードを別の場所に保管してください（SIGNING.md）。'
