# osakarukan

ローカルCPUで動く小型LLMを使った、日本語IME。Windows 11とGooglebook OS（Android）向けに開発中。

変換データを外部に送らない。現在は開発中の版。Windowsでは64bitアプリだけに対応し、32bitアプリでは使えない。要件と経過は[要件定義書](docs/要件定義書.md)にある。

変換エンジンの一部に[karukan](https://github.com/togatoga/karukan)（MITまたはApache-2.0）を使っている。osakarukanは独立したソフトウェアで、karukanの公式版ではない。

## 構成

- `crates/osakarukan-core`：OSに依存しない変換エンジン
- `crates/osakarukan-cli`：変換と速度を試すコマンド
- `crates/osakarukan-dict`：公開されている辞書データを変換する道具
- `crates/osakarukan-tsf`：Windowsのアプリに読み込まれるDLL
- `crates/osakarukan-server`：変換を行うプロセス
- `crates/osakarukan-ipc`：DLL、設定画面と、変換プロセスの間の通信
- `crates/osakarukan-settings`：Windowsの設定画面
- `third_party/mozc-dictionary`：Mozcの辞書の出所と条件文
- `third_party/karukan-engine`：karukanから取り込んだ部品（変更点は`PROVENANCE.md`）
- `installer`：Windows用のインストーラー
- `licenses`：アプリに含める部品、モデル、辞書の条件の一覧。依存する部品を変えたら`licenses\build-licenses.ps1`で作り直す

## ビルドとテスト（Windows）

Visual Studio Build Tools（C++）、Rust、CMake、Ninja、LLVMが必要。環境変数`LIBCLANG_PATH`にLLVMの`bin`フォルダーを、`CMAKE_GENERATOR`に`Ninja`を指定する。長いパスで失敗する場合は、`CARGO_TARGET_DIR`に短いパスを指定する。

- ビルド：`cargo build --release`
- テスト：環境変数`KARUKAN_TEST_MODEL`にGGUFファイルを指定し、`cargo test --release --workspace`
- 結合テスト：`crates/osakarukan-tsf/tests/typing/main.rs`と`crates/osakarukan-settings/tests/window.rs`の先頭にある環境変数を指定し、`--ignored`を付けて実行する
- 試用：`osakarukan-cli --model <GGUFファイル> --dict <辞書> --learn <学習ファイル> --user <ユーザー辞書>`（`--bench`で速度を測定、`--keys ms-ime|atok|google`でキー操作を試す）

GGUFファイルと同じフォルダーに`tokenizer.json`が必要。

インストーラーは、Inno Setup 7を入れ、`models`フォルダーに`model.gguf`、`tokenizer.json`、`mozc.dict`を置いて作る。`-Inspect`を付けると、登録をせず中身だけを取り出す検査用の版になる。 Visual C++のランタイムは同梱しない。入っていないPCでは、インストーラーがMicrosoftの配布ページを開く。

```powershell
powershell -ExecutionPolicy Bypass -File installer\build.ps1
```

## ビルドとテスト（Android）

Windowsで作る。JDK 21、Android SDK（API 37、Build-Tools 37.0.0）、NDK 28.2.13676358、Rustの`aarch64-linux-android`と`x86_64-linux-android`が必要。環境変数`JAVA_HOME`、`ANDROID_HOME`、`LIBCLANG_PATH`を設定しておく。

`models`フォルダーに`model.gguf`、`tokenizer.json`、`mozc.dict`を置く。

```powershell
powershell -ExecutionPolicy Bypass -File android\build-engine.ps1
android\gradlew.bat -p android :app:assembleDebug
```

テストは、PC用にビルドした変換エンジンで行う。`OSAKARUKAN_BUILD`には、`osakarukan_android.dll`のあるフォルダーを指定する。指定しなければ、エンジンを使うテストは省かれる。

```powershell
cargo build --release -p osakarukan-android
android\gradlew.bat -p android :app:testDebugUnitTest
```

## ライセンス

osakarukanのために作ったプログラムは、[MIT License](LICENSE-MIT)または[Apache License 2.0](LICENSE-APACHE)で使える。どちらかを選べる。

発行者はOSAKANA Network、責任者はOSAKANA TARO。

次のものには、それぞれの条件が適用される。

- 変換モデル（jinen-v2-xsmall）：CC BY-SA 4.0。リポジトリには含まない
- 辞書：Mozcの条件。`third_party/mozc-dictionary`にある
- `third_party/karukan-engine`：MITまたはApache-2.0。著作権表示はフォルダーの中にある
- そのほかの部品：`licenses/output/licenses.txt`にまとめてある
