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

    /** 画面がロックされている間、学習した語とユーザー辞書の語を、候補に出さないようにする。 */
    @JvmStatic
    external fun setLocked(locked: Boolean)

    /**
     * キーの合間に、次の変換を少し進める。[suggests]なら、[Protocol.SUGGEST]で出す変換を進める。
     *
     * 続きがあれば`false`。次のキーが来ていなければ、もう一度呼ぶ。
     */
    @JvmStatic
    external fun prepare(suggests: Boolean): Boolean

    /** 変換した後に手が空いたら、候補を求めておく。変換中でなければ何もしない。 */
    @JvmStatic
    external fun prepareCandidates()

    @JvmStatic
    external fun save()
}
