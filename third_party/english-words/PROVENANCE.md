# 出所

英字を打つ間の予測に使う`english.dict`は、次の2つから作る。元のデータも、できた辞書も、リポジトリには含めない。

| | FrequencyWords | SCOWL |
|---|---|---|
| 使うもの | それぞれの語が使われた回数 | つづり、大文字の使い分け、下品な語と差別的な語の一覧 |
| 取得元 | https://github.com/hermitdave/FrequencyWords の`content/2018/en/en_50k.txt` | https://downloads.sourceforge.net/wordlist/scowl-2020.12.07.tar.gz |
| 版 | `525f9b560de45753a5ea01069454e72e9aa541c6` | 2020.12.07 |
| SHA-256 | `5351ff405b1126ef555791dd4d9798a48e3e9a501a9fc481a9da957752cfb458` | `5587667caa20c4891390c2d42dbb4d5c4c3f41bee77af1457ece3ba23fb859cc` |
| 条件 | CC BY-SA 4.0（作者：Hermit Dave。OpenSubtitles 2018から数えたもの） | `SCOWL-Copyright.txt` |

できた辞書はFrequencyWordsを改変したものなので、CC BY-SA 4.0で配布する。プログラムには組み込まず、別のファイルにする。

    osakarukan-dict english english.dict en_50k.txt scowl-2020.12.07

- SCOWLにあるつづりだけを使い、足りない分は、SCOWLの一般的な語を短いものから補って5万語にする
- 下品な語と差別的な語は、候補に出さない。SCOWLの一覧に少し加えてある
