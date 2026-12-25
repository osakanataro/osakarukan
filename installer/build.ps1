# Windows用のインストーラーを作る。リポジトリの最上位のフォルダーで実行する
# 環境変数はREADMEの「ビルドとテスト（Windows）」と同じ。長いパスで失敗するときは、CARGO_TARGET_DIRを短くする
# RuntimeKey：Visual C++のランタイムを調べるレジストリーのキー。ない場合の動きを試すときに変える
param([switch]$Inspect, [string]$RuntimeKey)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$root\target" }
$stage = "$target\installer\stage"; $out = "$target\installer"
$version = [regex]::Match((Get-Content "$root\Cargo.toml" -Raw), '(?m)^version = "(.+)"').Groups[1].Value

function Invoke-Checked { param([string]$Exe, [string[]]$Arguments) & $Exe @Arguments; if ($LASTEXITCODE) { throw "$Exe : $LASTEXITCODE" } }

Invoke-Checked cargo @('build', '--release', '-p', 'osakarukan-server', '-p', 'osakarukan-tsf', '-p', 'osakarukan-settings')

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
    "$root\models\mozc.dict", "$root\licenses\output\licenses.txt"
)
$files | ForEach-Object { Copy-Item -LiteralPath $_ $stage }
Copy-Item "$root\models\model.gguf", "$root\models\tokenizer.json" "$stage\model"

$iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe", "$env:ProgramFiles\Inno Setup 7\ISCC.exe" | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 7 not found' }
$options = @('/Qp', "/DStage=$stage", "/DOut=$out", "/DVersion=$version", "/DRuntimeMinor=$minor")
if ($Inspect) { $options += '/DInspect' }
if ($RuntimeKey) { $options += "/DRuntimeKey=$RuntimeKey" }
Invoke-Checked $iscc ($options + "$PSScriptRoot\osakarukan.iss")
