package osakarukan.ime

import android.app.KeyguardManager
import android.content.res.Configuration
import android.graphics.Rect
import android.inputmethodservice.InputMethodService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.os.Trace
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.WindowInsetsController
import android.view.inputmethod.CursorAnchorInfo
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection

/** 物理キーボードと画面キーボードでの日本語入力。 */
class ImeService : InputMethodService() {
    private val main = Handler(Looper.getMainLooper())
    private val composer = Composer(Host::request, { currentInputConnection }, ::show)
    private var area: CandidateArea? = null
    private var panel: SoftPanel? = null

    /** 画面キーボードを初めて出したときに、日本語入力をオンにした。 */
    private var hasTurnedOn = false

    /** 今、画面に出している候補など。 */
    private var screen: Screen? = null

    /** 候補が、まだ前のキーのもの。変換が済んだら書き換える。 */
    private var isWaiting = false

    /** アプリが知らせた文字の位置。知らせないアプリでは`null`のまま。 */
    private var anchor: CursorAnchorInfo? = null
    private var isAllowed = false
    private var isOn = false

    /** 今の入力欄が、学習に記録しないことを望んでいる。 */
    private var isPrivate = false

    /** 画面がロックされている。通知からの返信などで、本人ではない人も打てる。 */
    private var isLocked = false

    /** 今の入力欄が、候補を出さないことを望んでいる。 */
    private var isBare = false

    /** アプリが名前を付けたEnterで、アプリに返す番号。なければ0。 */
    private var actionId = 0

    /** 変換エンジンの読み込みを待っている。 */
    private var isLoading = false

    /** 読み込みを待つ間に打った、画面キーボードのキー。終わってから順に送る。 */
    private val pending = mutableListOf<Pair<String, List<Near>>>()

    /** 文字の欄で、画面キーボードの数字を最後に打った時刻と、そのアプリ。 */
    private var digitAt = Long.MIN_VALUE
    private var digitIn: String? = null
    private var currentPackage: String? = null

    /** 押したときに処理したキー。離したことも、アプリに伝えない。 */
    private val held = mutableSetOf<Int>()

    /** 最後に押したキーは、押し続けても1回だけ働く。 */
    private var isOnce = false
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
        load()
    }

    private fun load() {
        isLoading = true
        Host.load(this) {
            isLoading = false
            if (isInputViewShown || pending.isNotEmpty()) turnOnOnce()
            sendPending()
        }
    }

    /** 読み込みを待つ間に打ったキーを送る。読み込めなかったら、英字のまま入る。 */
    private fun sendPending() {
        if (pending.isEmpty()) return
        val keys = pending.toList()
        pending.clear()
        panel?.bar?.showNote("")
        for ((name, near) in keys) type(name, near)
    }

    override fun onStartInput(attribute: EditorInfo, restarting: Boolean) {
        super.onStartInput(attribute, restarting)
        held.clear()
        isAllowed = isJapaneseField(attribute.inputType)
        isBare = attribute.inputType and InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS != 0
        if (Host.state == Host.State.FAILED) load()
        isPrivate = attribute.imeOptions and EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING != 0
        val wasLocked = isLocked
        isLocked = getSystemService(KeyguardManager::class.java)?.isDeviceLocked == true
        // 画面の回転や、打つたびに文字を入れ直すアプリでは、同じ欄が始め直される。続けられなければ、
        // アプリに残る文字を終えてから、次の文字を打てるようにする
        val isReady = Host.state == Host.State.READY
        if (!(restarting && isAllowed && isReady && isLocked == wasLocked && composer.resume())) {
            if (restarting) composer.finish()
            if (isReady) composer.reset()
        }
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
        // 読み込みの前に欄を離れたら、打った文字だけを残す
        for ((name, _) in pending) if (name.length == 1 || name == "Space") pass(name)
        pending.clear()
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
        if (Keys.isNextKeyboard(code, event.metaState)) {
            if (event.repeatCount == 0 && !switchToNextInputMethod(false)) return super.onKeyDown(code, event)
            held += code
            return true
        }
        val key = Keys.name(code, event.metaState, event::getUnicodeChar)
        if (event.repeatCount == 0) {
            // 「変換」は、入力がなければ切り替えや再変換に、あれば候補を送るのに使う
            isOnce = key != null &&
                (Keys.isSwitch(key) || key.endsWith("Henkan") && !composer.isComposing)
        } else if (code in held) {
            // 確定に使ったEnterなどを離すのが遅れても、アプリに送信や改行をさせない
            if (isOnce || key != null && !composer.isComposing && Keys.isFinal(key)) return true
        }
        // オフの間の普通の文字は、変換エンジンに尋ねるまでもなくアプリに渡す
        val isPlain = !isOn && !composer.isComposing && key?.length == 1
        if (key != null && !isPlain && isAllowed && Host.state == Host.State.READY) {
            if (send(key)) {
                held += code
                return true
            }
        }
        // ここからはアプリに渡すので、離したことも伝える
        held -= code
        return super.onKeyDown(code, event)
    }

    private fun tellField() {
        Engine.setPrivate(isPrivate || isLocked)
        Engine.setLocked(isLocked)
    }

    /** キーを変換エンジンに送る。アプリに渡すキーなら`false`。[near]は、画面キーボードのキーのときだけ渡す。 */
    private fun send(key: String, near: List<Near>? = null): Boolean {
        // エンジンを読み込み直した後でも、記録しない指定が必ず先に伝わるようにする
        tellField()
        Trace.beginSection("osakarukan key")
        val isUsed = composer.press(key, near)
        Trace.endSection()
        Host.afterKey(if (isWaiting) ::suggest else null)
        return isUsed
    }

    /** 変換を加えた候補を出す。 */
    private fun suggest() {
        composer.suggest()?.let(::present)
    }

    /** 触れた候補を選ぶ。予測は、選んでいる状態にしてから番号で確定する。 */
    private fun choose(index: Int) {
        if (Host.state != Host.State.READY) return
        if (!isWaiting && screen?.candidates?.isEmpty() == true) {
            tellField()
            composer.follow(index)
            Host.afterKey(null)
            return
        }
        var place = index
        if (isWaiting) {
            // 見えていた候補を、今の候補の中から探す
            val text = screen?.candidates?.getOrNull(index)?.text
            suggest()
            place = screen?.candidates?.indexOfFirst { it.text == text } ?: -1
            if (place < 0) return
        }
        if (screen?.selected == null) send("Tab")
        send("${place + 1}")
    }

    /** 画面キーボードのキー。 */
    private fun type(name: String, near: List<Near>) {
        if (isLoading && isAllowed) {
            // 初めての読み込みでは、終わるとオンになるので、切り替えのキーは要らない
            if (name != SoftKeys.MODE || hasTurnedOn) pending += name to near
            panel?.bar?.showNote("準備しています")
            return
        }
        if (isAllowed) {
            val isDigit = name.length == 1 && name[0] in '0'..'9'
            digitAt = if (isDigit) SystemClock.uptimeMillis() else Long.MIN_VALUE
            digitIn = currentPackage
        }
        // 候補を望まない欄の英字は、確定を待たずに入れる
        if (isBare && !isOn && !composer.isComposing && name.length == 1) return pass(name)
        val isReady = isAllowed && Host.state == Host.State.READY
        if (name == SoftKeys.MODE) {
            if (isReady) send("Zenkaku")
        } else if (!isReady || !send(name, near)) {
            pass(name)
        }
    }

    /** 画面キーボードのキーを、アプリに直接渡す。 */
    private fun pass(name: String) {
        when (name) {
            "Backspace" -> sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL)
            "Left" -> sendDownUpKeyEvents(KeyEvent.KEYCODE_DPAD_LEFT)
            "Right" -> sendDownUpKeyEvents(KeyEvent.KEYCODE_DPAD_RIGHT)
            "Enter" -> when {
                actionId != 0 -> currentInputConnection?.performEditorAction(actionId)
                !sendDefaultEditorAction(true) -> sendKeyChar('\n')
            }
            "Space" -> currentInputConnection?.commitText(" ", 1)
            // 変換の途中だけのキー
            SoftKeys.SHORTEN, SoftKeys.LENGTHEN -> Unit
            else -> currentInputConnection?.commitText(name, 1)
        }
    }

    private fun turnOnOnce() {
        if (hasTurnedOn || !isAllowed || Host.state != Host.State.READY) return
        hasTurnedOn = true
        send("ImeOn")
    }

    override fun onStartInputView(attribute: EditorInfo, restarting: Boolean) {
        super.onStartInputView(attribute, restarting)
        currentPackage = attribute.packageName
        area?.isFull = false
        turnOnOnce()
        val keyboard = panel?.keyboard ?: return
        val isNumber = when (attribute.inputType and InputType.TYPE_MASK_CLASS) {
            InputType.TYPE_CLASS_NUMBER, InputType.TYPE_CLASS_PHONE, InputType.TYPE_CLASS_DATETIME -> true
            else -> false
        }
        // 1文字ごとに次の欄へ移る入力では、数字の面を続けて使えるようにする
        val isNext = isAllowed && digitIn == attribute.packageName &&
            digitAt != Long.MIN_VALUE && SystemClock.uptimeMillis() - digitAt < NEXT_FIELD
        val page = when {
            restarting || isNext -> keyboard.look.page
            isNumber -> SoftKeys.SYMBOLS
            else -> SoftKeys.LETTERS
        }
        val canAct = attribute.imeOptions and EditorInfo.IME_FLAG_NO_ENTER_ACTION == 0
        val label = attribute.actionLabel?.takeIf { canAct }
        actionId = if (label != null) attribute.actionId else 0
        val hasAction = canAct &&
            attribute.imeOptions and EditorInfo.IME_MASK_ACTION > EditorInfo.IME_ACTION_NONE
        val action = label ?: if (hasAction) getTextForImeAction(attribute.imeOptions) else null
        keyboard.look = keyboard.look.copy(
            page = page,
            shift = if (restarting) keyboard.look.shift else SoftKeys.Shift.OFF,
            isOn = isOn && isAllowed,
            isAllowed = isAllowed,
            action = action?.toString() ?: "改行",
        )
        showAgain()
    }

    /** 画面が回転すると、キーボードも帯も作り直される。 */
    override fun onConfigurationChanged(new: Configuration) {
        super.onConfigurationChanged(new)
        if (!onEvaluateInputViewShown()) showAgain()
    }

    /** 打っている途中で作り直されたキーボードや帯に、候補とキーの表示を戻す。 */
    private fun showAgain() {
        val screen = composer.screen
        if (!composer.isComposing || screen == null) return
        show(screen)
        Host.afterKey(if (isWaiting) ::suggest else null)
    }

    override fun onKeyUp(code: Int, event: KeyEvent): Boolean =
        held.remove(code) || super.onKeyUp(code, event)

    override fun onEvaluateFullscreenMode() = false

    override fun onCreateCandidatesView(): View =
        CandidateArea(this, ::choose).also {
            it.anchor = anchor
            it.isFull = !onEvaluateInputViewShown()
            area = it
        }

    /** 物理キーボードがないときに出す。 */
    override fun onCreateInputView(): View =
        SoftPanel(this, ::choose, ::type).also {
            panel = it
            showSystemButtons()
        }

    /**
     * キーボードの下に出る、閉じるボタンと切り替えボタンを、背景に合う色にしてもらう。
     *
     * Android 15からは、ボタンの後ろにキーボードの背景が見える。それより前は、黒い帯に白で出る。
     */
    private fun showSystemButtons() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) return
        val isDark = resources.configuration.isNightModeActive
        val dark = WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
        window.window?.insetsController?.setSystemBarsAppearance(if (isDark) 0 else dark, dark)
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
        // 予測だけを先に出すと、変換を加えたときに並びがずれて、押し間違える
        isWaiting = screen.isTyping && isAllowed
        if (isWaiting) {
            isOn = screen.on
            main.removeCallbacks(hideBar)
            panel?.showKeys(screen)
        } else {
            present(screen)
        }
    }

    private fun present(screen: Screen) {
        isWaiting = false
        this.screen = screen
        main.removeCallbacks(hideBar)
        val hasSwitched = screen.on != isOn
        isOn = screen.on
        if (onEvaluateInputViewShown()) {
            panel?.show(if (isAllowed) screen else screen.copy(on = false))
            return
        }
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
            it.isFull = true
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

        /** 数字を打ってから、アプリが次の欄に移すまでの時間の上限（ミリ秒）。 */
        private const val NEXT_FIELD = 1000L

        /** 日本語を入力してよい欄か。パスワード、数字、文字入力ではない画面では何もしない。 */
        fun isJapaneseField(type: Int): Boolean {
            val kind = type and InputType.TYPE_MASK_CLASS
            // 分類を書き忘れたアプリでも、ほかの指定があれば文字の欄とみなす。何もなければ、端末の画面など
            if (kind != InputType.TYPE_CLASS_TEXT && (kind != 0 || type == 0)) return false
            return when (type and InputType.TYPE_MASK_VARIATION) {
                InputType.TYPE_TEXT_VARIATION_PASSWORD,
                InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD,
                InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD -> false
                else -> true
            }
        }
    }
}
