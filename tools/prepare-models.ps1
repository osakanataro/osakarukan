# 変換モデル、Mozcの辞書データ、英単語の一覧を取得し、modelsフォルダーにmodel.gguf、tokenizer.json、mozc.dict、english.dictを作る。
#
# 取得する版を固定し、内容が変わっていないことをハッシュで確かめる。通信するのは、このスクリプトだけ。
# 環境変数はREADMEの「ビルドの準備」と同じ。
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = Split-Path $PSScriptRoot
$models = "$root\models"
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$root\target" }
$source = "$target\mozc-dictionary"
$model = 'https://huggingface.co/togatogah/jinen-v2-xsmall.gguf/resolve/3910fd01bf4ba86eca89617f18db9b0c1c5b2283'
$mozc = 'https://raw.githubusercontent.com/google/mozc/63b631a422b8fffb37cfd409720c6056e053f784/src/data/dictionary_oss'

function Test-Hash($Path, $Hash) { (Test-Path $Path) -and (Get-FileHash $Path -Algorithm SHA256).Hash -eq $Hash }

function Get-Checked($Url, $Path, $Hash) {
    if (Test-Hash $Path $Hash) { "そのまま使う：$Path"; return }
    "取得する：$Url"
    Invoke-WebRequest $Url -OutFile $Path -UseBasicParsing
    if (-not (Test-Hash $Path $Hash)) { throw "内容が、確認した版と違う：$Path" }
}

New-Item -ItemType Directory -Force $models, $source | Out-Null
Get-Checked "$model/jinen-v2-xsmall-Q5_K_M.gguf" "$models\model.gguf" '24ff3af5db712fbbb4aa9254ee28ec4d731207134471ab68b06c1828726284c2'
Get-Checked "$model/tokenizer.json" "$models\tokenizer.json" '477c91a788bf97e7ed993a4441cfb2c4d60033e505ade17d6c367bc09ed6e6ba'

# 英単語の辞書
$english = 'db1656fba7c49d1e1252dd13ed9103930bfb8ffcb3aacd4adfd84e296e151ffa'
if (Test-Hash "$models\english.dict" $english) { "そのまま使う：$models\english.dict" }
else {
    $words = "$target\english-words"
    New-Item -ItemType Directory -Force $words | Out-Null
    Get-Checked 'https://raw.githubusercontent.com/hermitdave/FrequencyWords/525f9b560de45753a5ea01069454e72e9aa541c6/content/2018/en/en_50k.txt' "$words\en_50k.txt" '5351ff405b1126ef555791dd4d9798a48e3e9a501a9fc481a9da957752cfb458'
    Get-Checked 'https://downloads.sourceforge.net/wordlist/scowl-2020.12.07.tar.gz' "$words\scowl.tar.gz" '5587667caa20c4891390c2d42dbb4d5c4c3f41bee77af1457ece3ba23fb859cc'
    # ほかのフォルダーには、Windowsで作れないリンクが入っている
    & "$env:SystemRoot\System32\tar.exe" -xzf "$words\scowl.tar.gz" -C $words scowl-2020.12.07/final scowl-2020.12.07/misc
    if ($LASTEXITCODE) { throw "tar : $LASTEXITCODE" }
    cargo run --release --manifest-path "$root\Cargo.toml" -p osakarukan-dict -- english "$models\english.dict" "$words\en_50k.txt" "$words\scowl-2020.12.07"
    if ($LASTEXITCODE) { throw "osakarukan-dict : $LASTEXITCODE" }
    if (-not (Test-Hash "$models\english.dict" $english)) { Write-Warning '英単語の辞書が、確認した版と違う。作り方を変えたのなら問題ない' }
}

$dictionary = '4865bccae411eb9a37b9697376e78d8e22de6e0b1add7608c7ae29c5299eae1a'
if (Test-Hash "$models\mozc.dict" $dictionary) { "そのまま使う：$models\mozc.dict"; return }
$hashes = @(
    '5b81c3daccdb4cd61606d61f136ed1f553df64ffde3f3ebcb586e389fb298f83'
    '1cc98c17fb138adacfa380074519923b3509fa6b153eb2bb71ca0889e090c80a'
    '5541d559213a80dfd63c81b1e6976f20d5321342103cdb1e3b8aeb727fb4f99f'
    '2f40116c3fc09edea0989f2856f556a34d25f1cc239b56e7243e175c30290a8f'
    '1b08889c527afc3dad403f89452d1fc60187fed8131eb1101ffadb0ecb82bc9a'
    '614b4b8246173e68d80bfaae897dfb4990eac3ee9c8bb2eedc3c1f2a3d681d00'
    'f22dd6184e46e49ec302b42746626af3d4e0ecd269b3b96316e57343af777c34'
    'd05ecfb3d4e4ae721637dba56ff63057255ebb8e350b0e2996796df9323a5755'
    'b5446c22b68efed2f8b070abd8b127d352a74c21398e59ab40dbf5b4f8ae8906'
    '1258bf824c44186917a6501884f336b7c04aad1983e7d7e60573800ef39aa886'
)
$files = 0..9 | ForEach-Object { "$source\dictionary0$_.txt" }
0..9 | ForEach-Object { Get-Checked "$mozc/dictionary0$_.txt" $files[$_] $hashes[$_] }
cargo run --release --manifest-path "$root\Cargo.toml" -p osakarukan-dict -- mozc "$models\mozc.dict" @files
if ($LASTEXITCODE) { throw "osakarukan-dict : $LASTEXITCODE" }
if (-not (Test-Hash "$models\mozc.dict" $dictionary)) { Write-Warning '辞書が、確認した版と違う。変換の処理を変えたのなら問題ない' }
