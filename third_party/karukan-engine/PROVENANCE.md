# 出所

- 取得元：https://github.com/togatoga/karukan の `karukan-engine`
- コミット：`9e98d966d2481d2aefe9910416ce78778462fca6`
- ライセンス：MIT または Apache-2.0。`data/` はMozc由来のデータを含む（`THIRD_PARTY_LICENSES`を参照）

## 変更点

- モデルのダウンロード処理（`hf_download.rs`、`hf-hub`への依存、`ModelSource::HuggingFace`、`KanjiError::Download`）を削除
- 学習処理（`learning.rs`）を削除。無効化に対応したものを別に作る
- `build.rs`を削除し、版の表記を固定
- テストで使うモデルを、環境変数`KARUKAN_TEST_MODEL`で指定するローカルのファイルに変更
- ベンチマークと`examples`は取り込んでいない
- 1回の変換で生成するトークンの上限を、50から80に変更（60文字の読みが、かなのままでも途中で切れないようにするため）
- 読み込んだモデルの共有を弱い参照に変更（別のモデルに替えたときに、前のモデルのメモリーを空け、ファイルを閉じるため）
- `tokenizers`の既定の機能を外し、`onig`だけを使う（Windowsでllama.cppとランタイムが衝突するため）
