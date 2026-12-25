package osakarukan.ime

import android.graphics.Rect
import android.inputmethodservice.InputMethodService
import android.os.Handler
import android.os.Looper
import android.os.Trace
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.CursorAnchorInfo
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView

/** 物理キーボードでの日本語入力。画面のキーボードは持たない。 */
class ImeService : InputMethodService() {
    private val main = Handler(Looper.getMainLooper())
    private val composer = Composer(Host::request, { currentInputConnection }, ::show)
    private var area: CandidateArea? = null

    /** アプリが知らせた文字の位置。知らせないアプリでは`null`のまま。 */
    private var anchor: CursorAnchorInfo? = null
    private var isAllowed = false
    private var isOn = false

    /** 今の入力欄が、学習に記録しないことを望んでいる。 */
    private var isPrivate = false

    /** 押したときに処理したキー。離したことも、アプリに伝えない。 */
    private val held = mutableSetOf<Int>()
    private var isBarShown = false
    private val hideBar = Runnable {
        if (isBarShown) {
            isBarShown = false
            setCandidatesViewShown(false)
            requestHideSelf(0)
        }
    }

    override fun onCreate() {
        super.onCreate()
        Host.load(this)
    }

    override fun onStartInput(attribute: EditorInfo, restarting: Boolean) {
        super.onStartInput(attribute, restarting)
        held.clear()
        isAllowed = isJapaneseField(attribute.inputType)
        if (Host.state == Host.State.FAILED) Host.load(this)
        isPrivate = attribute.imeOptions and EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING != 0
        if (Host.state == Host.State.READY) composer.reset()
        anchor = null
        area?.anchor = null
        if (isAllowed) {
            currentInputConnection?.requestCursorUpdates(
                InputConnection.CURSOR_UPDATE_IMMEDIATE or InputConnection.CURSOR_UPDATE_MONITOR,
            )
        }
    }

    override fun onFinishInput() {
        super.onFinishInput()
        isAllowed = false
        composer.reset()
        Host.saveNow()
    }

    override fun onUpdateSelection(
        oldStart: Int, oldEnd: Int, start: Int, end: Int, composingStart: Int, composingEnd: Int,
    ) {
        super.onUpdateSelection(oldStart, oldEnd, start, end, composingStart, composingEnd)
        composer.selectionChanged(start, end, composingStart, composingEnd)
    }

    override fun onUpdateCursorAnchorInfo(info: CursorAnchorInfo) {
        anchor = info
        area?.anchor = info
    }

    /** 利用者が「戻る」で帯を閉じたとき。アプリが文字を確定することがあるので、こちらも合わせる。 */
    override fun onWindowHidden() {
        super.onWindowHidden()
        isBarShown = false
        composer.finish()
    }

    override fun onKeyDown(code: Int, event: KeyEvent): Boolean {
        val key = Keys.name(code, event.metaState, event::getUnicodeChar)
        // オフの間の普通の文字は、変換エンジンに尋ねるまでもなくアプリに渡す
        val isPlain = !isOn && key?.length == 1
        if (key != null && !isPlain && isAllowed && Host.state == Host.State.READY) {
            // エンジンを読み込み直した後でも、記録しない指定が必ず先に伝わるようにする
            Engine.setPrivate(isPrivate)
            Trace.beginSection("osakarukan key")
            val isUsed = composer.press(key)
            Trace.endSection()
            Host.afterKey()
            if (isUsed) {
                held += code
                return true
            }
        }
        return super.onKeyDown(code, event)
    }

    override fun onKeyUp(code: Int, event: KeyEvent): Boolean =
        held.remove(code) || super.onKeyUp(code, event)

    override fun onEvaluateFullscreenMode() = false

    override fun onCreateCandidatesView(): View =
        CandidateArea(this) { index -> composer.press("${index + 1}") }.also {
            it.anchor = anchor
            it.isFull = !onEvaluateInputViewShown()
            area = it
        }

    /** 物理キーボードがないときに出す案内。 */
    override fun onCreateInputView(): View = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        val space = (16 * resources.displayMetrics.density).toInt()
        setPadding(space, space, space, space)
        val note = TextView(context)
        note.text = "osakarukanは、今は物理キーボード専用です。"
        addView(note)
        val button = Button(context)
        button.text = "ほかのキーボードに切り替える"
        button.setOnClickListener {
            getSystemService(InputMethodManager::class.java).showInputMethodPicker()
        }
        addView(button)
    }

    /**
     * 下端の帯は、アプリの入力欄に重ならないように場所を空けてもらう。
     * 文字の近くの一覧では、アプリの画面を動かさず、一覧の外に触れた操作はアプリに渡す。
     */
    override fun onComputeInsets(insets: Insets) {
        super.onComputeInsets(insets)
        insets.contentTopInsets = insets.visibleTopInsets
        val area = area?.takeIf { it.isFull } ?: return
        val origin = IntArray(2).also(area::getLocationInWindow)
        // 出していないときに場所を求めると、アプリの画面が全部隠れる。[CandidateArea]は画面いっぱいなので、
        // 既定の計算に任せてもそうなる
        val bottom = window.window?.decorView?.height ?: return
        insets.contentTopInsets = if (area.isShown) origin[1] + area.contentTop else bottom
        insets.visibleTopInsets = insets.contentTopInsets
        insets.touchableInsets = Insets.TOUCHABLE_INSETS_REGION
        val touchable = if (area.isShown) area.touchable else Rect()
        insets.touchableRegion.set(touchable.apply { offset(origin[0], origin[1]) })
    }

    private fun show(screen: Screen) {
        main.removeCallbacks(hideBar)
        val hasSwitched = screen.on != isOn
        isOn = screen.on
        if (screen.candidates.isNotEmpty()) {
            showBar { it.show(screen) }
        } else if (hasSwitched && isAllowed && screen.parts.isEmpty()) {
            // 切り替わったことを、少しの間だけ知らせる
            showBar { it.showMode(if (isOn) "あ　日本語入力オン" else "A　日本語入力オフ") }
            main.postDelayed(hideBar, BAR_KEPT)
        } else {
            // 続けて打つときに画面が動かないように、空の帯をしばらく残す。
            // 未確定の文字がある間は隠さない。Chromeは、隠れたときに文字を確定してしまう
            area?.clear()
            if (screen.parts.isEmpty()) main.postDelayed(hideBar, BAR_KEPT)
        }
    }

    /**
     * 物理キーボードを使っている間、Androidの既定ではウィンドウを出さない。
     * 候補を出すために自分で頼んだときだけ、出すようにする。
     */
    override fun onShowInputRequested(flags: Int, configChange: Boolean): Boolean =
        isBarShown || super.onShowInputRequested(flags, configChange)

    private fun showBar(fill: (CandidateArea) -> Unit) {
        isBarShown = true
        setCandidatesViewShown(true)
        area?.let {
            // 物理キーボードがなく、案内を出しているときは、その上に帯だけを出す
            it.isFull = !onEvaluateInputViewShown()
            fill(it)
        }
        if (area?.isShown != true) restoreFrame()
        if (!isShowInputRequested) requestShowSelf(0)
    }

    override fun onWindowShown() {
        super.onWindowShown()
        if (isBarShown && area?.isShown != true) restoreFrame()
    }

    /**
     * 候補の外側の枠を、表示し直してもらう。
     *
     * キーボードのつなぎ直しなどで画面が作り直されると、Androidの持つ枠が隠れたまま残り、
     * 候補を出しても見えないことがある。値を変えたときだけ見直されるので、2回呼ぶ。
     */
    private fun restoreFrame() {
        setExtractViewShown(false)
        setExtractViewShown(true)
    }

    internal companion object {
        private const val BAR_KEPT = 1000L

        /** 日本語を入力してよい欄か。パスワード、数字、文字入力ではない画面では何もしない。 */
        fun isJapaneseField(type: Int): Boolean {
            if (type and InputType.TYPE_MASK_CLASS != InputType.TYPE_CLASS_TEXT) return false
            return when (type and InputType.TYPE_MASK_VARIATION) {
                InputType.TYPE_TEXT_VARIATION_PASSWORD,
                InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD,
                InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD -> false
                else -> true
            }
        }
    }
}
