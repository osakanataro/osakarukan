package osakarukan.ime

import android.app.Application
import android.app.KeyguardManager
import android.inputmethodservice.InputMethodService
import android.os.SystemClock
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.TextView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.util.ReflectionHelpers

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], application = Application::class, qualifiers = "w800dp-h1200dp-keysexposed-qwerty")
class ImeServiceTest {
    /** 候補を出していないのに場所を求めると、アプリの画面が全部隠れてしまう。 */
    @Test
    fun hiddenCandidatesTakeNoSpaceFromTheApplication() {
        val service = Robolectric.buildService(ImeService::class.java).create().get()
        val area = service.onCreateCandidatesView()
        service.setCandidatesView(area)
        // 画面が作り直された後に実機で起きた、候補の枠は出ているのに、その外側が隠れている状態
        val frame = area.parent as View
        frame.visibility = View.VISIBLE
        (frame.parent as View).visibility = View.INVISIBLE
        val decor = service.window.window!!.decorView
        decor.measure(
            View.MeasureSpec.makeMeasureSpec(800, View.MeasureSpec.EXACTLY),
            View.MeasureSpec.makeMeasureSpec(1200, View.MeasureSpec.AT_MOST),
        )
        decor.layout(0, 0, 800, decor.measuredHeight)
        assertEquals(1200, decor.height)

        val insets = InputMethodService.Insets()
        service.onComputeInsets(insets)
        assertEquals(1200, insets.contentTopInsets)
        assertEquals(1200, insets.visibleTopInsets)
        assertEquals(InputMethodService.Insets.TOUCHABLE_INSETS_REGION, insets.touchableInsets)
        assertTrue(insets.touchableRegion.isEmpty)
    }

    /** 画面が回転すると、キーボードが作り直され、同じ欄の新しい表示として知らされる。 */
    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun candidatesRemainWhenTheScreenTurns() {
        val field = open()
        val info = EditorInfo().apply { inputType = InputType.TYPE_CLASS_TEXT }
        fun turn(): SoftPanel {
            val panel = field.service.onCreateInputView() as SoftPanel
            field.service.onStartInput(info, true)
            field.service.onStartInputView(info, false)
            settle()
            return panel
        }
        fun SoftPanel.keys() = List(keyboard.childCount) { "${(keyboard.getChildAt(it) as TextView).text}" }
        field.type("kyou")
        val turned = turn()
        assertEquals("今日", "${turned.candidates().first().text}")
        assertTrue("${turned.keys()}", turned.keys().containsAll(listOf("変換", "確定")))
        field.press("Space")
        val before = turned.candidates().map { "${it.text}" }
        val again = turn()
        assertEquals(before, again.candidates().map { "${it.text}" })
        assertTrue("${again.keys()}", "区切" in again.keys())
        field.press("Enter")
        assertEquals("今日", "${field.editor.text}")
        assertTrue("変換" !in turn().keys())
    }

    /** 画面キーボードの帯に見えている候補。 */
    private fun View.candidates(): List<TextView> {
        val bar = if (this is SoftPanel) bar else (this as ViewGroup).getChildAt(0) as ViewGroup
        val row = bar.getChildAt(0) as ViewGroup
        return List(row.childCount) { row.getChildAt(it) as TextView }.filter { it.isClickable }
    }

    /** 画面キーボードと、文字を入れる欄。 */
    private class Field(val service: ImeService, val panel: SoftPanel, val editor: EditText) {
        private val press =
            ReflectionHelpers.getField<(String, List<Near>) -> Unit>(panel.keyboard, "press")

        fun type(keys: String) = keys.forEach { press("$it", emptyList()) }

        fun press(key: String) = press(key, emptyList())
    }

    private fun open(): Field {
        assumeTrue("PC用の変換エンジンが必要", System.getenv("OSAKARUKAN_BUILD") != null)
        val service = Robolectric.buildService(ImeService::class.java).create().get()
        settle()
        Engine.request(Protocol.DISCARD)
        Engine.request(Protocol.CLEAR_LEARNING)
        val field = EditorInfo().apply { inputType = InputType.TYPE_CLASS_TEXT }
        val editor = EditText(service)
        val connection = editor.onCreateInputConnection(EditorInfo())
        ReflectionHelpers.setField(InputMethodService::class.java, service, "mInputConnection", connection)
        val panel = service.onCreateInputView() as SoftPanel
        service.onStartInput(field, false)
        service.onStartInputView(field, false)
        return Field(service, panel, editor)
    }

    /** 半角/全角を押し続けても、1回だけ切り替わる。 */
    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun holdingTheSwitchKeyTogglesOnce() {
        val service = open().service
        fun isOn() = ReflectionHelpers.getField<Boolean>(service, "isOn")
        fun down(count: Int) = service.onKeyDown(
            KeyEvent.KEYCODE_ZENKAKU_HANKAKU,
            KeyEvent(0, 0, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ZENKAKU_HANKAKU, count),
        )
        val before = isOn()
        for (count in 0..3) assertTrue(down(count))
        assertEquals(!before, isOn())
        assertTrue(down(0))
        assertEquals(before, isOn())
    }

    /** 「変換」や「英数」でも、押し続けて何度も切り替わらない。候補は、押し続けて送れる。 */
    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun holdingOtherSwitchKeysActsOnce() {
        val field = open()
        val service = field.service
        val on = Preferences("atok", learning = true, prediction = true, following = false)
        Engine.request(Protocol.set(on))
        fun isOn() = ReflectionHelpers.getField<Boolean>(service, "isOn")
        fun hold(code: Int, times: Int) {
            for (count in 0 until times) {
                assertTrue(service.onKeyDown(code, KeyEvent(0, 0, KeyEvent.ACTION_DOWN, code, count)))
            }
            service.onKeyUp(code, KeyEvent(KeyEvent.ACTION_UP, code))
        }
        val before = isOn()
        hold(KeyEvent.KEYCODE_HENKAN, 4)
        assertEquals(!before, isOn())
        hold(KeyEvent.KEYCODE_HENKAN, 4)
        assertEquals(before, isOn())
        // 半角英数に1回だけ替わる
        hold(KeyEvent.KEYCODE_EISU, 4)
        field.type("a")
        hold(KeyEvent.KEYCODE_EISU, 1)
        field.press("Enter")
        assertEquals("a", "${field.editor.text}")

        Engine.request(Protocol.set(on.copy(style = "ms-ime")))
        fun converted(times: Int): String {
            field.editor.setText("")
            field.type("kanji")
            hold(KeyEvent.KEYCODE_HENKAN, times)
            val text = "${field.editor.text}"
            field.press("Escape")
            field.press("Escape")
            return text
        }
        assertTrue(converted(1) != converted(3))
    }

    /** 画面を回転したときなど、同じ欄が始め直されても、打っていた文字が残る。 */
    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun typedTextRemainsWhenTheFieldRestarts() {
        val field = open()
        field.type("kyou")
        assertEquals("きょう", "${field.editor.text}")
        val info = EditorInfo().apply { inputType = InputType.TYPE_CLASS_TEXT }
        field.service.onStartInput(info, true)
        field.service.onStartInputView(info, true)
        field.type("a")
        assertEquals("きょうあ", "${field.editor.text}")

        // 始め直された後も、候補が出て、続きを変換できる
        field.press("Backspace")
        field.service.onStartInput(info, true)
        field.service.onStartInputView(info, true)
        settle()
        assertEquals("今日", "${field.panel.candidates().first().text}")
        field.press("Space")
        field.press("Enter")
        assertEquals("今日", "${field.editor.text}")

        // パスワードの欄に変わっていたら、続けない
        field.type("a")
        info.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        field.service.onStartInput(info, true)
        field.service.onStartInputView(info, true)
        field.type("k")
        assertEquals("今日あk", "${field.editor.text}")
    }

    private fun Field.move(info: EditorInfo) {
        service.onFinishInput()
        service.onStartInput(info, false)
        service.onStartInputView(info, false)
    }

    private fun text(flags: Int = 0) = EditorInfo().apply { inputType = InputType.TYPE_CLASS_TEXT or flags }

    /** 変換エンジンを読み込む間に打ったキーは、済んでから順に送る。 */
    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun keysTypedWhileLoadingAreKept() {
        val field = open()
        fun load() = ReflectionHelpers.callInstanceMethod<Unit>(field.service, "load")
        load()
        field.type("kyo")
        assertEquals("", "${field.editor.text}")
        settle()
        field.type("u")
        assertEquals("きょう", "${field.editor.text}")
        field.press("Enter")
        // 待つ間に欄を離れたら、打った文字をその欄に残し、次の欄には持ち込まない
        load()
        field.type("ab")
        field.press("Enter")
        field.move(text())
        assertEquals("きょうab", "${field.editor.text}")
        settle()
        assertEquals("きょうab", "${field.editor.text}")
    }

    /** 確定に使ったEnterを押し続けても、アプリに送信や改行をさせない。 */
    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun holdingEnterCommitsOnly() {
        val field = open()
        fun down(code: Int, count: Int) =
            field.service.onKeyDown(code, KeyEvent(0, 0, KeyEvent.ACTION_DOWN, code, count))
        fun up(code: Int) = field.service.onKeyUp(code, KeyEvent(KeyEvent.ACTION_UP, code))
        field.type("a")
        for (count in 0..3) assertTrue(down(KeyEvent.KEYCODE_ENTER, count))
        assertTrue(up(KeyEvent.KEYCODE_ENTER))
        assertEquals("あ", "${field.editor.text}")
        // 押し直せば渡す
        assertFalse(down(KeyEvent.KEYCODE_ENTER, 0))
        assertFalse(down(KeyEvent.KEYCODE_ENTER, 1))
        assertFalse(up(KeyEvent.KEYCODE_ENTER))
        // 消し続けると、確定した文字も消せる。渡したキーは、離したことも伝える
        field.type("i")
        assertTrue(down(KeyEvent.KEYCODE_DEL, 0))
        assertFalse(down(KeyEvent.KEYCODE_DEL, 1))
        assertFalse(up(KeyEvent.KEYCODE_DEL))
    }

    /** アプリが名前を付けたEnterでは、対になる番号を返す。 */
    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun aNamedEnterKeySendsItsOwnAction() {
        val field = open()
        val actions = mutableListOf<Int>()
        field.editor.setOnEditorActionListener { _, action, _ -> actions.add(action) }
        val info = text().apply {
            imeOptions = EditorInfo.IME_ACTION_GO
            actionLabel = "ログイン"
            actionId = 100
        }
        field.move(info)
        assertEquals("ログイン", field.panel.keyboard.look.action)
        field.press("Enter")
        assertEquals(listOf(100), actions)
        // 改行する欄では、改行のまま
        info.imeOptions = EditorInfo.IME_FLAG_NO_ENTER_ACTION
        field.move(info)
        assertEquals("改行", field.panel.keyboard.look.action)
        field.press("Enter")
        assertEquals(listOf(100), actions)
    }

    /** 1文字ごとに欄が移っても、数字の面のまま打てる。 */
    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun digitsCanBeTypedAcrossFields() {
        val field = open()
        fun page() = field.panel.keyboard.look.page
        val keyboard = field.panel.keyboard
        keyboard.look = keyboard.look.copy(page = SoftKeys.SYMBOLS)
        field.type("1")
        field.move(text())
        assertEquals(SoftKeys.SYMBOLS, page())
        // しばらくしてから移ったときと、数字のほかを打ったときは、英字に戻る
        field.type("2")
        SystemClock.sleep(1500)
        field.move(text())
        assertEquals(SoftKeys.LETTERS, page())
        keyboard.look = keyboard.look.copy(page = SoftKeys.SYMBOLS)
        field.type("3?")
        field.move(text())
        assertEquals(SoftKeys.LETTERS, page())
    }

    /** 候補を望まない欄では、「A」の英字を未確定にしない。 */
    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun lettersGoStraightIntoFieldsWithoutSuggestions() {
        val field = open()
        field.press(SoftKeys.MODE)
        fun isComposing() = BaseInputConnection.getComposingSpanStart(field.editor.text) >= 0
        field.type("to")
        assertTrue(isComposing())
        field.press("Enter")
        field.move(text(InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS))
        field.type("ls")
        assertEquals("tols", "${field.editor.text}")
        assertFalse(isComposing())
        // 「あ」では、これまでどおり変換できる
        field.press(SoftKeys.MODE)
        field.type("a")
        assertEquals("tolsあ", "${field.editor.text}")
        assertTrue(isComposing())
    }

    /** ロック中は、登録した語も学習した語も候補に出さず、記録もしない。 */
    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun ownWordsAreHiddenWhileLocked() {
        val field = open()
        val word = Word("かきくけこか", "試験語", "")
        Engine.request(Protocol.addWord(word))
        fun shown(): List<String> {
            field.type("kakikukeko")
            settle()
            return field.panel.candidates().map { "${it.text}" }.also { field.press("Escape") }
        }
        fun lock(on: Boolean) {
            shadowOf(field.service.getSystemService(KeyguardManager::class.java)).setIsDeviceLocked(on)
            field.move(text())
        }
        fun learned() = Protocol.learned(Protocol.answer(Engine.request(Protocol.learned(""))!!).getOrThrow()).total
        try {
            assertTrue("試験語" in shown())
            lock(true)
            assertTrue("${shown()}", "試験語" !in shown())
            field.type("kanji")
            field.press("Space")
            field.press("Space")
            field.press("Enter")
            assertEquals(0, learned())
            lock(false)
            assertTrue("試験語" in shown())
        } finally {
            Engine.request(Protocol.removeWord(word))
            Engine.setLocked(false)
        }
    }

    /** 分類を書き忘れた欄でも、日本語を打てる。 */
    @Test
    fun fieldsWithoutAClassAreText() {
        val isJapanese = ImeService.Companion::isJapaneseField
        assertTrue(isJapanese(InputType.TYPE_TEXT_FLAG_CAP_SENTENCES or InputType.TYPE_TEXT_VARIATION_LONG_MESSAGE))
        assertTrue(isJapanese(InputType.TYPE_TEXT_FLAG_MULTI_LINE))
        assertFalse(isJapanese(InputType.TYPE_NULL))
        assertFalse(isJapanese(InputType.TYPE_TEXT_VARIATION_PASSWORD))
        assertFalse(isJapanese(InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_SIGNED))
    }

    /** よく続けて使う語が、確定した直後に出る。触れると入り、カーソルを移すと消える。 */
    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun theNextWordIsOfferedAfterACommit() {
        val field = open()
        val (service, panel, editor) = Triple(field.service, field.panel, field.editor)
        val on = Preferences("ms-ime", learning = true, prediction = true, following = true)
        Engine.request(Protocol.set(on))
        fun shown() = panel.candidates().map { "${it.text}" }
        repeat(2) {
            for (word in listOf("arigatou", "gozaimasu")) {
                field.type(word)
                field.press("Enter")
            }
            settle()
            service.onStartInput(EditorInfo().apply { inputType = InputType.TYPE_CLASS_TEXT }, false)
        }
        editor.setText("")
        field.type("arigatou")
        field.press("Enter")
        settle()
        assertEquals(listOf("ございます"), shown())
        // 自分で確定した知らせでは消えない
        service.onUpdateSelection(0, 0, 5, 5, -1, -1)
        assertEquals(listOf("ございます"), shown())
        panel.candidates().single().performClick()
        settle()
        assertEquals("ありがとうございます", "${editor.text}")
        assertEquals(emptyList<String>(), shown())

        editor.setText("")
        field.type("arigatou")
        field.press("Enter")
        assertEquals(listOf("ございます"), shown())
        editor.setSelection(2)
        service.onUpdateSelection(5, 5, 2, 2, -1, -1)
        assertEquals(emptyList<String>(), shown())
    }

    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun theSoftKeyboardOffersTheFirstConversionWhileTyping() {
        val field = open()
        val (panel, editor) = field.panel to field.editor
        fun type(keys: String) = field.type(keys)
        type("kanj")
        // 変換が済むまで、帯は前のまま
        assertEquals(emptyList<String>(), panel.candidates().map { it.text })
        type("i")
        settle()
        val shown = panel.candidates().map { "${it.text}" }
        assertEquals("感じ", shown.first())
        assertEquals(shown.distinct(), shown)

        // 前の候補が見えている間に触れても、見えていた語が入るか、何も入らない
        type("w")
        panel.candidates().first().performClick()
        assertEquals("かんじw", "${editor.text}")
        type("o")
        settle()
        val first = panel.candidates().first()
        first.performClick()
        assertEquals("${first.text}", "${editor.text}")
        settle()
        assertEquals(emptyList<String>(), panel.candidates().map { it.text })
    }
}
