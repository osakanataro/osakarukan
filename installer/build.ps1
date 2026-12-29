# Windows用のインストーラーを作る。リポジトリの最上位のフォルダーで実行する
# 環境変数はREADMEの「ビルドとテスト（Windows）」と同じ。長いパスで失敗するときは、CARGO_TARGET_DIRを短くする
# RuntimeKey：Visual C++のランタイムを調べるレジストリーのキー。ない場合の動きを試すときに変える
# Tag：調整中の版に付ける識別符。`tune.1`なら、版は`0.0.5-tune.1`になる
param([switch]$Inspect, [string]$RuntimeKey, [string]$Tag)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$root\target" }
$stage = "$target\installer\stage"; $out = "$target\installer"
$version = [regex]::Match((Get-Content "$root\Cargo.toml" -Raw), '(?m)^version = "(.+)"').Groups[1].Value
if ($Tag) { $version += "-$Tag" }

function Invoke-Checked { param([string]$Exe, [string[]]$Arguments) & $Exe @Arguments; if ($LASTEXITCODE) { throw "$Exe : $LASTEXITCODE" } }

# ビルドしたPCのフォルダー名には利用者の名前が入る。プログラムに残さない
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$HOME\.cargo" }
$folders = @{ $cargo = 'cargo'; $root = 'osakarukan'; $target = 'target' }
$before = $env:CARGO_ENCODED_RUSTFLAGS, $env:CL, $env:OSAKARUKAN_TAG
# 設定画面に出す版にも、識別符を付ける
$env:OSAKARUKAN_TAG = $Tag
$env:CARGO_ENCODED_RUSTFLAGS = ($folders.Keys | ForEach-Object { "--remap-path-prefix=$_=$($folders[$_])" }) -join [char]0x1f
$env:CL = ($folders.Keys | ForEach-Object { "/d1trimfile:`"$_\\`"" }) -join ' '

Invoke-Checked cargo @('build', '--release', '-p', 'osakarukan-server', '-p', 'osakarukan-tsf', '-p', 'osakarukan-settings', '-p', 'osakarukan-keyboard')
$env:CARGO_ENCODED_RUSTFLAGS, $env:CL, $env:OSAKARUKAN_TAG = $before

foreach ($name in 'osakarukan-server.exe', 'osakarukan.dll', 'osakarukan-settings.exe', 'osakarukan-keyboard.exe') {
    # 1バイトを1文字として読み、UTF-8とUTF-16のどちらの形でも探す
    $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes("$target\release\$name")).Replace('/', '\')
    foreach ($folder in $HOME, ($HOME.ToCharArray() -join "`0")) {
        if ($text.IndexOf($folder, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "ビルドしたPCのフォルダー名が残っています：$name" }
    }
}

# Visual C++のランタイムは同梱しない。ビルドに使った版以上が入っているかを、インストーラーが調べる
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -products * -latest -property installationPath
$tools = Get-ChildItem "$vs\VC\Tools\MSVC" -Directory | Sort-Object { [version]$_.Name } | Select-Object -Last 1
if (-not $tools) { throw 'Visual C++ tools not found' }
$minor = ([version]$tools.Name).Minor

if (Test-Path $stage) { Remove-Item -LiteralPath $stage -Recurse }
New-Item -ItemType Directory -Force "$stage\model" | Out-Null
$files = @(
    "$target\release\osakarukan-server.exe", "$target\release\osakarukan.dll", "$target\release\osakarukan-settings.exe",
    "$target\release\osakarukan-keyboard.exe",
    "$root\models\mozc.dict", "$root\models\english.dict", "$root\licenses\output\licenses.txt"
)
$files | ForEach-Object { Copy-Item -LiteralPath $_ $stage }
Copy-Item "$root\models\model.gguf", "$root\models\tokenizer.json" "$stage\model"

$iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe", "$env:ProgramFiles\Inno Setup 7\ISCC.exe" | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 7 not found' }
$options = @('/Qp', "/DStage=$stage", "/DOut=$out", "/DVersion=$version", "/DRuntimeMinor=$minor")
if ($Inspect) { $options += '/DInspect' }
if ($RuntimeKey) { $options += "/DRuntimeKey=$RuntimeKey" }
Invoke-Checked $iscc ($options + "$PSScriptRoot\osakarukan.iss")
