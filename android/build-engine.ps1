# 変換エンジンをAndroid用にビルドし、アプリに入れる場所へ写す。
#
# 環境変数ANDROID_HOMEにSDKのフォルダー、LIBCLANG_PATHにLLVMのbinフォルダーを指定する。
# 初回はllama.cppのビルドに、ABIごとに10分ほどかかる。
param([ValidateSet('arm64-v8a', 'x86_64')][string[]]$Abi = @('arm64-v8a', 'x86_64'))
$ErrorActionPreference = 'Stop'

$api = 29
$ndk = "$env:ANDROID_HOME\ndk\28.2.13676358"
$bin = "$ndk\toolchains\llvm\prebuilt\windows-x86_64\bin"
$lib = "$ndk\toolchains\llvm\prebuilt\windows-x86_64\sysroot\usr\lib"
$root = Split-Path $PSScriptRoot
$build = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$root\target" }

$env:ANDROID_NDK = $ndk
$env:ANDROID_PLATFORM = "android-$api"
$env:CMAKE_GENERATOR = 'Ninja'
# 小さい整数の内積を速く計算する命令を使う。対応していない端末では、アプリが先に確かめて知らせる
$env:GGML_CPU_ARM_ARCH = 'armv8.2-a+dotprod'

foreach ($name in $Abi) {
    $target = @{ 'arm64-v8a' = 'aarch64-linux-android'; 'x86_64' = 'x86_64-linux-android' }[$name]
    $variable = $target.Replace('-', '_')
    Set-Item "env:CC_$variable" "$bin\$target$api-clang.cmd"
    Set-Item "env:CXX_$variable" "$bin\$target$api-clang++.cmd"
    Set-Item "env:AR_$variable" "$bin\llvm-ar.exe"
    Set-Item "env:CARGO_TARGET_$($variable.ToUpper())_LINKER" "$bin\$target$api-clang.cmd"
    # 5.1では、標準エラー出力に書かれるだけで止まるのを防ぐ
    $ErrorActionPreference = 'Continue'
    cargo build --release --manifest-path "$root\Cargo.toml" --target $target -p osakarukan-android
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    $ErrorActionPreference = 'Stop'

    $to = "$PSScriptRoot\app\src\main\jniLibs\$name"
    New-Item -ItemType Directory -Force $to | Out-Null
    & "$bin\llvm-strip.exe" -o "$to\libosakarukan_android.so" "$build\$target\release\libosakarukan_android.so"
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    Copy-Item "$lib\$target\libc++_shared.so" $to
}
