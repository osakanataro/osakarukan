# Android版の署名鍵

署名鍵は、アプリの更新が同じ作者のものだと示すために使う。鍵を失うと、APKで配布したアプリを更新できない。他人に渡ると、osakarukanを装った更新版を作られる。

- 鍵のファイルとパスワードは、リポジトリに入れない。非公開のリポジトリにも入れない
- `release-certificate.txt`は証明書の指紋で、公開してよい。正しい鍵で署名したかを確かめるために使う

以下のコマンドは、READMEの「ビルドの準備」と「Android版」の環境変数を指定してから、リポジトリの最上位のフォルダーで実行する。

## 1. 鍵を作る（最初の1回だけ）

```powershell
powershell -ExecutionPolicy Bypass -File android\create-key.ps1
```

パスワードを決めて2回、確認のためにもう1回入力する。鍵は`osakarukan-key\osakarukan-release.p12`として、ユーザーのフォルダーにできる。続けて、できた`android\release-certificate.txt`をコミットする。

証明書には、発行者の名前（OSAKANA TARO、OSAKANA Network）が入る。配布したAPKから誰でも読める。

## 2. 控えを作る

APKを配布する前に行う。

1. 鍵のファイルを、USBメモリー2本に写す。1本は別の建物など、離れた場所に置く
2. パスワードを、パスワード管理ソフトか紙に控える。鍵のファイルと同じ場所には置かない
3. それぞれの控えで署名できることを、「3. 配布用のAPKを作る」の`-Key`で確かめる

## 3. 配布用のAPKを作る

```powershell
powershell -ExecutionPolicy Bypass -File android\build-engine.ps1
powershell -ExecutionPolicy Bypass -File android\build-release.ps1
```

署名した後、指紋が記録と同じかを確かめる。違う鍵なら、APKを残さずに止まる。

控えを確かめるときは、控えのファイルを指定する。

```powershell
powershell -ExecutionPolicy Bypass -File android\build-release.ps1 -Key E:\osakarukan-release.p12
```

更新版を出すときは、`android/app/build.gradle.kts`の`versionCode`を必ず増やす。

## 4. PCが使えなくなったとき

1. 新しいPCに、READMEのとおりに道具を入れ、リポジトリを取得する
2. 控えの鍵を、ユーザーのフォルダーの`osakarukan-key`に写す。`create-key.ps1`は使わない
3. 「3. 配布用のAPKを作る」を行う。「署名の指紋が、記録と一致しました」と出れば、これまでと同じ鍵で、更新として配布できる
4. PCを紛失したり盗まれたりしたときは、鍵が他人に渡ったおそれがある。鍵のパスワードが推測されにくいものだったかを確かめ、必要なら利用者に知らせる

鍵のファイルかパスワードを失い、控えもないときは、同じアプリとしては更新できない。利用者に、今の版を削除してから入れ直してもらう。学習した語、ユーザー辞書、設定は消える。
