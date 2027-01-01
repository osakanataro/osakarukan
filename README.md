# osakarukan

ローカルCPUで動く小型LLMを使った、日本語IME。Windows 11とGooglebook OS（Android）向けに開発中。

変換データを外部に送らない。現在は開発中の版。Windowsでは64bitアプリだけに対応し、32bitアプリでは使えない。

変換エンジンの一部に[karukan](https://github.com/togatoga/karukan)（MITまたはApache-2.0）を使っている。osakarukanは独立したソフトウェアで、karukanの公式版ではない。

## 使い方

- [Windows版の説明書](manual/windows.md)
- [Android / Googlebook版の説明書](manual/android.md)

## 構成

- `crates/osakarukan-core`：OSに依存しない変換エンジン
- `crates/osakarukan-cli`：変換と速度を試すコマンド
- `crates/osakarukan-dict`：公開されている辞書データを変換する道具
- `crates/osakarukan-tsf`：Windowsのアプリに読み込まれるDLL
- `crates/osakarukan-server`：変換を行うプロセス
- `crates/osakarukan-ipc`：DLL、設定画面と、変換プロセスの間の通信
- `crates/osakarukan-settings`：Windowsの設定画面
- `crates/osakarukan-keyboard`：Windowsの画面キーボード
- `crates/osakarukan-android`：Androidのアプリから変換エンジンを使うための部分
- `crates/osakarukan-host`：変換エンジンの読み込みと管理。両方のOSで使う
- `android`：Android用のアプリ
- `third_party/mozc-dictionary`：Mozcの辞書の出所と条件文
- `third_party/english-words`：英単語の一覧の出所と条件文
- `third_party/karukan-engine`：karukanから取り込んだ部品（変更点は`PROVENANCE.md`）
- `installer`：Windows用のインストーラー
- `icons`：アイコンの原画（SVG）と、Windows用のICO。原画を変えたら`icons\build.ps1`で作り直し、Android用の`icon_letter.xml`も直す
- `manual`：利用者向けの説明書
- `reference`：ほかの実装で報告された問題との照合の記録
- `tools`：変換モデルと辞書を用意するスクリプト
- `licenses`：アプリに含める部品、モデル、辞書の条件の一覧。依存する部品を変えたら`licenses\build-licenses.ps1`で作り直す

## ビルドの準備

Windows 11の64bit版で作る。Android用のアプリも、同じPCで作る。

次のものを入れる。かっこの中は、動作を確かめた版。

- [Visual Studio 2022](https://visualstudio.microsoft.com/ja/)の「C++ によるデスクトップ開発」（MSVC 14.44。CMakeとNinjaも含まれる）
- [Rust](https://www.rust-lang.org/ja/tools/install)（1.101.0）
- [LLVM](https://github.com/llvm/llvm-project/releases)（23.1.7）

PowerShellでリポジトリの最上位のフォルダーを開き、環境変数を指定する。以下のコマンドは、すべてこの状態で実行する。

```powershell
$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -products * -latest -property installationPath
$env:PATH = "$vs\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin;$vs\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja;$env:PATH"
$env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin'
$env:CMAKE_GENERATOR = 'Ninja'
$env:CARGO_TARGET_DIR = 'C:\osakarukan-build'
```

`CARGO_TARGET_DIR`は、ビルドの途中のファイルを置く場所。パスが長いと失敗するので、短いフォルダーにする。

### 変換モデルと辞書

大きいので、リポジトリには含めていない。次のスクリプトが、配布元から取得して`models`フォルダーに置く。約30MBのモデル、Mozcの辞書の元データ、英単語の一覧を取得する。

```powershell
powershell -ExecutionPolicy Bypass -File tools\prepare-models.ps1
```

| ファイル | 内容 | 配布元 |
|---|---|---|
| `model.gguf` | `jinen-v2-xsmall-Q5_K_M.gguf`の名前を変えたもの | [togatogah/jinen-v2-xsmall.gguf](https://huggingface.co/togatogah/jinen-v2-xsmall.gguf) |
| `tokenizer.json` | モデルと組で使うファイル | 同じ |
| `mozc.dict` | Mozcの辞書を、osakarukanの形式に変換したもの | [google/mozc](https://github.com/google/mozc)（版は[PROVENANCE.md](third_party/mozc-dictionary/PROVENANCE.md)） |
| `english.dict` | 英字を打つ間の予測に使う、5万語の英単語の辞書 | [FrequencyWords](https://github.com/hermitdave/FrequencyWords)と[SCOWL](http://wordlist.aspell.net/)（版は[PROVENANCE.md](third_party/english-words/PROVENANCE.md)） |

ビルドした後のosakarukanは、通信をしない。

## Windows版

### ビルド

```powershell
cargo build --release
```

初回はllama.cppのビルドに時間がかかる。PCに登録せずに変換を試すには、次のコマンドを使う。

```powershell
cargo run --release -p osakarukan-cli -- --model models\model.gguf --dict models\mozc.dict
```

`--bench`で速度を測り、`--keys ms-ime`（`atok`、`google`）でキー操作を試せる。`--learn <ファイル>`で学習を、`--user <ファイル>`でユーザー辞書を使う。

端末ごとに書き出した記録は、次のコマンドでまとめて、調整ファイルの案にできる。今の変換で最初に出る語や、回数の少ない語は、理由を付けて外す。語には個人の情報が含まれうるので、案を確かめてから使い、リポジトリには入れない。

```powershell
cargo run --release -p osakarukan-cli -- --model models\model.gguf --dict models\mozc.dict --out tuning.txt --merge 記録1.txt 記録2.txt
```

### インストーラー

[Inno Setup 7](https://jrsoftware.org/isinfo.php)（7.1.1）を入れて、次を実行する。`CARGO_TARGET_DIR`の`installer`フォルダーに、`osakarukan-setup-<版>.exe`ができる。

```powershell
powershell -ExecutionPolicy Bypass -File installer\build.ps1
```

- インストールには管理者権限が要る。署名していないので、Windowsが警告を出すことがある
- Visual C++のランタイムは同梱しない。入っていないPCでは、インストーラーがMicrosoftの配布ページを開く
- ビルドしたPCのフォルダー名は、プログラムに残さない。残っていれば、作らずに止まる
- `-Inspect`を付けると、登録をせず中身だけを取り出す、検査用の版になる

### テスト

```powershell
$env:KARUKAN_TEST_MODEL = "$PWD\models\model.gguf"
cargo test --release --workspace
```

IMEとしての動作を確かめる結合テストは、ふだんは省かれる。ビルドした後、次のように指定して実行する。テスト用のウィンドウが開く。

```powershell
$env:OSAKARUKAN_BUILD = "$env:CARGO_TARGET_DIR\release"
$env:OSAKARUKAN_MODEL = "$PWD\models\model.gguf"
$env:OSAKARUKAN_DICT = "$PWD\models\mozc.dict"
cargo test --release -p osakarukan-tsf -p osakarukan-server -p osakarukan-settings -p osakarukan-keyboard -- --ignored
```

## Android版（Googlebookを含む）

「ビルドの準備」に加えて、次のものを入れる。

- JDK 21
- Android SDK：API 37、Build-Tools 37.0.0、NDK 28.2.13676358
- Rustのターゲット：`rustup target add aarch64-linux-android x86_64-linux-android`

置いた場所を環境変数で指定してから、変換エンジン、アプリの順に作る。初回は、変換エンジンのビルドに時間がかかる（2コアのノートPCで約16分）。

```powershell
$env:JAVA_HOME = 'C:\Android\jdk-21'
$env:ANDROID_HOME = 'C:\Android\Sdk'
powershell -ExecutionPolicy Bypass -File android\build-engine.ps1
android\gradlew.bat -p android :app:assembleDebug
```

ビルドしたPCのフォルダー名は、変換エンジンに残さない。残っていれば、途中で止まる。

APKは`android\app\build\outputs\apk\debug\app-debug.apk`にできる。開発者向けオプションでデバッグを有効にした端末には、次のコマンドで入れられる。識別名が違うので、配布した版と並べて「osakarukan 調整版」として入る。設定と学習は別になる。

```powershell
& "$env:ANDROID_HOME\platform-tools\adb.exe" install -r android\app\build\outputs\apk\debug\app-debug.apk
```

入れた後、osakarukanを開き、画面の案内に沿って有効にする。arm64の端末では、内積命令（dotprod）に対応したCPUが要る。

配布用のAPKの作り方と、署名鍵の作成、控え、復元の手順は、[SIGNING.md](android/SIGNING.md)にある。

テストは、PC用にビルドした変換エンジンで行う。`OSAKARUKAN_BUILD`を指定しなければ、エンジンを使うテストは省かれる。

```powershell
cargo build --release -p osakarukan-android
$env:OSAKARUKAN_BUILD = "$env:CARGO_TARGET_DIR\release"
android\gradlew.bat -p android :app:testDebugUnitTest
```

## 参考にしたもの

WindowsのIMEの仕組み（TSF）につなぐ部分は、Microsoftの[`windows`クレート](https://github.com/microsoft/windows-rs)を使い、osakarukanのためにRustで新しく書いた。TSFの一般的な作法に沿っているが、初めの開発では、サンプルやほかのIMEのソースを取得して手本にしていない。

今後は、似た不具合やセキュリティ上の問題がないかを確かめるために、公開されているほかの実装のPR、issue、セキュリティ情報も参照する。結果は[他の実装のPR・issueとの照合](reference/他実装との照合.md)にまとめている。

次のものは、設計や動作の参考にした。

| 対象 | 参考にした内容 |
|---|---|
| [karukan](https://github.com/togatoga/karukan)の`karukan-im` | 入力状態の管理の設計。コードは組み込んでいない |
| [rakukan](https://github.com/fukuyori/rakukan) | 変換の速さの目標。使ったときの処理時間を目安にした |
| [Mozc](https://github.com/google/mozc) | MS-IME風などのキー割り当て |
| [Chromium](https://github.com/chromium/chromium)、[Firefox](https://github.com/mozilla-firefox/firefox) | IMEを受ける側の動き。シークレットウィンドウの見分け方など |

変換エンジンに取り込んだkarukanの部品と、Mozcの辞書については、「構成」と「ライセンス」に書いた。

## ライセンス

osakarukanのために作ったプログラムは、[MIT License](LICENSE-MIT)または[Apache License 2.0](LICENSE-APACHE)で使える。どちらかを選べる。

発行者はOSAKANA Network、責任者はOSAKANA TARO。

次のものには、それぞれの条件が適用される。

- 変換モデル（jinen-v2-xsmall）：CC BY-SA 4.0。リポジトリには含まない
- 辞書：Mozcの条件。`third_party/mozc-dictionary`にある
- 英単語の辞書：CC BY-SA 4.0（FrequencyWordsを改変したもの）と、SCOWLの条件。`third_party/english-words`にある
- `third_party/karukan-engine`：MITまたはApache-2.0。著作権表示はフォルダーの中にある
- そのほかの部品：`licenses/output/licenses.txt`にまとめてある
