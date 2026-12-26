# 配布用のAPKを作り、署名する。手順はSIGNING.mdにある。
#
# 先にbuild-engine.ps1を行う。環境変数JAVA_HOMEとANDROID_HOMEを指定する。
# パスワードは画面で尋ね、どこにも保存しない。
param(
    # 控えの鍵を試すときは、控えのファイルを指定する
    [string]$Key = "$HOME\osakarukan-key\osakarukan-release.p12",
    [string]$Record = "$PSScriptRoot\release-certificate.txt",
    # 自動の試験用。省くと画面で尋ねる
    [string]$PasswordFile,
    # 調整中の版に付ける識別符。`tune.1`なら、版は`0.0.2-tune.1`になる
    [string]$Tag
)
$ErrorActionPreference = 'Stop'

$tools = "$env:ANDROID_HOME\build-tools\37.0.0"
if (-not (Test-Path "$tools\apksigner.bat")) { throw '環境変数ANDROID_HOMEに、Android SDKのフォルダーを指定してください' }
if (-not (Test-Path $Key)) { throw "鍵がありません：$Key" }
if (-not (Test-Path $Record)) { throw "証明書の指紋の記録がありません：$Record" }
$expected = (Get-Content $Record -TotalCount 1).Trim()
foreach ($abi in 'arm64-v8a', 'x86_64') {
    if (-not (Test-Path "$PSScriptRoot\app\src\main\jniLibs\$abi\libosakarukan_android.so")) {
        throw '変換エンジンがありません。先にbuild-engine.ps1を行ってください'
    }
}

$output = "$PSScriptRoot\app\build\outputs\apk\release"
$ErrorActionPreference = 'Continue'
$tags = if ($Tag) { , "-Ptag=$Tag" } else { @() }
& "$PSScriptRoot\gradlew.bat" -p $PSScriptRoot --no-daemon  :app:assembleRelease
if ($LASTEXITCODE) { throw 'ビルドに失敗しました' }
$version = (Get-Content "$output\output-metadata.json" -Raw | ConvertFrom-Json).elements[0].versionName
$apk = "$output\osakarukan-$version.apk"
if (Test-Path $apk) { Remove-Item $apk }

$password = if ($PasswordFile) { '--ks-pass', "file:$PasswordFile" } else { @() }
''
'署名鍵のパスワードを入力してください。入力した文字は表示されません。'
& "$tools\apksigner.bat" sign --ks $Key --ks-key-alias osakarukan @password --out $apk "$output\app-release-unsigned.apk"
if ($LASTEXITCODE) { throw '署名できませんでした。パスワードを確かめてください' }

$report = & "$tools\apksigner.bat" verify --print-certs $apk
if ($LASTEXITCODE) { Remove-Item $apk; throw '署名を確認できませんでした' }
$actual = [regex]::Match("$report", 'certificate SHA-256 digest: ([0-9a-f]{64})').Groups[1].Value
if ($actual -ne $expected) {
    Remove-Item $apk
    throw "配布用の鍵ではありません。記録された指紋：$expected　この鍵の指紋：$actual"
}
Remove-Item "$apk.idsig" -ErrorAction SilentlyContinue
''
'署名の指紋が、記録と一致しました。'
"配布用のAPK：$apk"
