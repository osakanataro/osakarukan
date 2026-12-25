package osakarukan.ime

/** 変換エンジン（Rust）。すべてのメソッドは、どのスレッドから呼んでもよい。 */
internal object Engine {
    init {
        System.loadLibrary("osakarukan_android")
    }

    /** モデルと辞書を読み込む。時間がかかるので、画面のスレッドでは呼ばない。 */
    @JvmStatic
    external fun open(model: String, dictionary: String, folder: String, threads: Int): Boolean

    /** 依頼と返事はJSON。処理できなければ`null`。 */
    @JvmStatic
    external fun request(request: String): String?

    /** 今の入力欄に打った文字を、学習に記録しないようにする。 */
    @JvmStatic
    external fun setPrivate(private: Boolean)

    /** キーの合間に、次の変換を進めておく。 */
    @JvmStatic
    external fun prepare()

    @JvmStatic
    external fun save()
}
