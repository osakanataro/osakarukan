# 出所

- 取得元：https://github.com/google/mozc の `src/data/dictionary_oss`
- コミット：`63b631a422b8fffb37cfd409720c6056e053f784`
- 条件：`LICENSE`（BSD 3-Clause）と、`README.txt`にあるIPAdicと沖縄辞書の条件。変換後の辞書を配布するときも、両方のファイルを同梱する

辞書データはリポジトリに含めない。`dictionary00.txt`～`dictionary09.txt`を取得し、次のコマンドで変換する。

    osakarukan-dict mozc mozc.dict dictionary00.txt ... dictionary09.txt

変換では、読みがかな以外の語、ひらがなとカタカナだけの表記、誤記訂正用の行を除き、同じ読みと表記はコストの低いものにまとめる。
