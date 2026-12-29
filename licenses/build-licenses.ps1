# アプリに含める、部品、モデル、辞書の条件の一覧（licenses.txt）を作る。
# 依存する部品を変えたときに実行し、結果をコミットする。
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$utf8 = New-Object Text.UTF8Encoding($false)
[Console]::OutputEncoding = $utf8
$out = New-Object Text.StringBuilder
$line = '=' * 64

function Read-Text($path) { [IO.File]::ReadAllText($path, $utf8).Replace("`r`n", "`n").Trim() }
function Add-Part($title, $text) { [void]$out.Append("$line`n$title`n$line`n`n$text`n`n") }

Add-Part "osakarukan" ("条件：MIT LicenseまたはApache License 2.0（使う人が選べます）`n対象は、osakarukanのために作ったプログラムです。下に挙げるモデル、辞書、ソフトウェアには、それぞれの条件が適用されます。`nApache License 2.0の条件文は、この一覧の終わりのほうにあります。`n`n" + (Read-Text "$root\LICENSE-MIT"))
[void]$out.Append((Read-Text "$PSScriptRoot\header.txt") + "`n`n")
[void]$out.Append((Read-Text "$root\third_party\mozc-dictionary\LICENSE") + "`n`n")
[void]$out.Append((Read-Text "$root\third_party\mozc-dictionary\README.txt") + "`n`n")

Add-Part '英単語の辞書（FrequencyWordsとSCOWLから作ったもの）' (Read-Text "$PSScriptRoot\english.txt")
Add-Part 'SCOWL　http://wordlist.aspell.net/' (Read-Text "$root\third_party\english-words\SCOWL-Copyright.txt")

$engine = "$root\third_party\karukan-engine"
Add-Part 'karukan-engine（一部を変更）　https://github.com/togatoga/karukan' (
    (Read-Text "$engine\LICENSE-MIT") + "`n`n" + (Read-Text "$engine\THIRD_PARTY_LICENSES"))

# 両方のOS用の版に組み込まれるクレート
$trees = @(
    , @('-p', 'osakarukan-android', '--target', 'aarch64-linux-android')
    , @('-p', 'osakarukan-android', '--target', 'x86_64-linux-android')
    , @('-p', 'osakarukan-tsf', '-p', 'osakarukan-server', '-p', 'osakarukan-settings', '-p', 'osakarukan-keyboard', '--target', 'x86_64-pc-windows-msvc')
)
$names = foreach ($tree in $trees) {
    cargo tree --locked --manifest-path "$root\Cargo.toml" @tree -e 'normal' --prefix none -f '{p}'
    if ($LASTEXITCODE) { throw 'cargo tree' }
}
$used = @{}
$names | Where-Object { $_ -match '^(\S+) v(\S+)' } | ForEach-Object { $used["$($Matches[1]) $($Matches[2])"] = $true }
$packages = (cargo metadata --locked --format-version 1 --manifest-path "$root\Cargo.toml" | Out-String | ConvertFrom-Json).packages |
    Where-Object { $_.source -and $used["$($_.name) $($_.version)"] } | Sort-Object name, version

$groups = [ordered]@{}
$missing = @()
foreach ($package in $packages) {
    $title = "$($package.name) $($package.version)"
    $folder = Split-Path $package.manifest_path
    $files = @(Get-ChildItem $folder -File | Where-Object { $_.Name -match '^(licen|copying|notice|unlicense)' })
    # 条件を選べるものは、MITを選ぶ
    if ($files.Name -match 'MIT') { $files = @($files | Where-Object { $_.Name -notmatch 'APACHE|UNLICENSE|ZLIB|BSL|BSD|BOOST' }) }
    if (!$files) { $missing += "$title（$($package.license)）　$($package.repository)"; continue }
    foreach ($file in $files) {
        $text = Read-Text $file.FullName
        $key = $text -replace '\s+', ' '
        if (!$groups.Contains($key)) { $groups[$key] = @{ titles = @(); text = $text } }
        $groups[$key].titles += $title
    }
}
foreach ($group in $groups.Values) { Add-Part (($group.titles | Select-Object -Unique) -join "`n") $group.text }

# クレートの中に含まれる、CとC++の部品
function Find-Crate($name) { Split-Path ($packages | Where-Object { $_.name -eq $name }).manifest_path }
$llama = "$(Find-Crate 'llama-cpp-sys-2')\llama.cpp"
Add-Part 'llama.cpp、ggml　https://github.com/ggml-org/llama.cpp' (Read-Text "$llama\LICENSE")
Get-ChildItem "$llama\vendor\hash" -Recurse -File -Filter 'LICENSE*' | Sort-Object FullName | ForEach-Object {
    Add-Part "$($_.Directory.Name)（llama.cppに含まれる）" (Read-Text $_.FullName)
}
# ソースの中だけに、作者の表示があるもの
$cpu = "$llama\ggml\src\ggml-cpu"
$notice = [regex]::Match((Read-Text "$cpu\llamafile\sgemm.cpp"), '\A(//[^\n]*\n)+').Value -replace '(?m)^// ?', ''
if ($notice -notmatch 'Mozilla Foundation[\s\S]*THE SOFTWARE IS PROVIDED') { throw 'llamafileの表示が見つかりません' }
Add-Part 'llamafile（ggmlに含まれる、Windows版だけ）　https://github.com/Mozilla-Ocho/llamafile' $notice.Trim()
$yarn = [regex]::Match((Read-Text "$cpu\ops.cpp"), 'Copyright \(c\) \d+ Jeffrey Quesnelle and Bowen Peng').Value
if (!$yarn) { throw 'YaRNの表示が見つかりません' }
Add-Part 'YaRN（ggmlに含まれる）　https://github.com/jquesnelle/yarn' "$yarn`nMIT License（条件文は、上のllama.cppと同じ）"
Add-Part 'nlohmann/json（llama.cppに含まれる）　https://github.com/nlohmann/json' "Copyright (c) 2013-2026 Niels Lohmann`nMIT License（条件文は、上のllama.cppと同じ）"
Add-Part 'Oniguruma　https://github.com/kkos/oniguruma' (Read-Text "$(Find-Crate 'onig_sys')\oniguruma\COPYING")
Add-Part 'SQLite　https://www.sqlite.org/' 'パブリックドメイン'

$texts = "$(rustc --print sysroot)\share\doc\rust\licenses"
$apache = @('Rustの標準ライブラリ　https://www.rust-lang.org/（MIT OR Apache-2.0）'
    'Kotlinの標準ライブラリ　https://kotlinlang.org/（Apache-2.0、Android版だけ）'
    'JetBrains annotations　https://github.com/JetBrains/java-annotations（Apache-2.0、Android版だけ）'
    'LLVM libc++　https://libcxx.llvm.org/（Apache-2.0 WITH LLVM-exception、Android版だけ）') + $missing
Add-Part ("次の部品は、Apache License 2.0の条件で使っています`n`n" + ($apache -join "`n")) (Read-Text "$texts\Apache-2.0.txt")
Add-Part 'LLVM Exceptions to the Apache 2.0 License' (Read-Text "$texts\LLVM-exception.txt")

[IO.File]::WriteAllText("$PSScriptRoot\output\licenses.txt", $out.ToString().TrimEnd() + "`n", $utf8)
"$($packages.Count)個のクレート、条件文$($groups.Count)種類、条件文なし$($missing.Count)個"
