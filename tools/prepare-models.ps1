# 変換モデルとMozcの辞書データを取得し、modelsフォルダーにmodel.gguf、tokenizer.json、mozc.dictを作る。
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

$dictionary = '145912b2cfd667b6f9002271d40094730820fcf9d5fdb8d0d32f73310c7b8817'
if (Test-Hash "$models\mozc.dict" $dictionary) { "そのまま使う：$models\mozc.dict"; return }
$files = 0..9 | ForEach-Object { "$source\dictionary0$_.txt" }
foreach ($file in $files) {
    "取得する：$(Split-Path $file -Leaf)"
    Invoke-WebRequest "$mozc/$(Split-Path $file -Leaf)" -OutFile $file -UseBasicParsing
}
cargo run --release --manifest-path "$root\Cargo.toml" -p osakarukan-dict -- mozc "$models\mozc.dict" @files
if ($LASTEXITCODE) { throw "osakarukan-dict : $LASTEXITCODE" }
if (-not (Test-Hash "$models\mozc.dict" $dictionary)) { Write-Warning '辞書が、確認した版と違う。変換の処理を変えたのなら問題ない' }
