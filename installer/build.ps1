# Windows用のインストーラーを作る。リポジトリの最上位のフォルダーで実行する
# 環境変数はREADMEの「ビルドとテスト（Windows）」と同じ。長いパスで失敗するときは、CARGO_TARGET_DIRを短くする
param([switch]$Inspect)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$root\target" }
$stage = "$target\installer\stage"; $out = "$target\installer"
$version = [regex]::Match((Get-Content "$root\Cargo.toml" -Raw), '(?m)^version = "(.+)"').Groups[1].Value

function Invoke-Checked { param([string]$Exe, [string[]]$Arguments) & $Exe @Arguments; if ($LASTEXITCODE) { throw "$Exe : $LASTEXITCODE" } }

Invoke-Checked cargo @('build', '--release', '-p', 'osakarukan-server')
# アプリに読み込まれるDLLと設定画面には、Visual C++のランタイムを組み込む
$flags = $env:RUSTFLAGS
$env:RUSTFLAGS = '-C target-feature=+crt-static'
try { Invoke-Checked cargo @('build', '--release', '-p', 'osakarukan-tsf', '-p', 'osakarukan-settings', '--target-dir', "$target\static") }
finally { $env:RUSTFLAGS = $flags }

# 変換プロセスが使うVisual C++のランタイム（OpenMPは組み込めない）
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -products * -latest -property installationPath
$redist = Get-ChildItem "$vs\VC\Redist\MSVC\*\x64" -Directory | Where-Object { Test-Path "$($_.FullName)\Microsoft.VC*.OpenMP" } | Sort-Object FullName | Select-Object -Last 1
if (-not $redist) { throw 'Visual C++ redist not found' }

New-Item -ItemType Directory -Force "$stage\model" | Out-Null
$files = @(
    "$target\release\osakarukan-server.exe", "$target\static\release\osakarukan.dll", "$target\static\release\osakarukan-settings.exe",
    "$root\models\mozc.dict", "$root\licenses\output\licenses.txt"
) + @('msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll' | ForEach-Object { (Get-Item "$($redist.FullName)\Microsoft.VC*.CRT\$_").FullName }) +
    @((Get-Item "$($redist.FullName)\Microsoft.VC*.OpenMP\vcomp140.dll").FullName)
$files | ForEach-Object { Copy-Item -LiteralPath $_ $stage }
Copy-Item "$root\models\model.gguf", "$root\models\tokenizer.json" "$stage\model"

$iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe", "$env:ProgramFiles\Inno Setup 7\ISCC.exe" | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 7 not found' }
$options = @('/Qp', "/DStage=$stage", "/DOut=$out", "/DVersion=$version")
if ($Inspect) { $options += '/DInspect' }
Invoke-Checked $iscc ($options + "$PSScriptRoot\osakarukan.iss")
