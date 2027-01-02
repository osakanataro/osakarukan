package osakarukan.ime

import android.text.Editable
import android.text.Selection
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.widget.EditText
import java.io.File
import java.nio.file.Files as Paths
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

/** Androidの本物の入力欄と、PC用にビルドした本物の変換エンジンをつないで試す。 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], application = android.app.Application::class)
class ComposerTest {
    private lateinit var editor: EditText
    private lateinit var connection: InputConnection
    private lateinit var composer: Composer
    private var screen: Screen? = null

    private val text: String
        get() = editor.text.toString()

    /** 未確定の範囲。なければ空。 */
    private val composing: String
        get() {
            val start = BaseInputConnection.getComposingSpanStart(editor.text)
            val end = BaseInputConnection.getComposingSpanEnd(editor.text)
            return if (start < 0) "" else text.substring(start, end)
        }

    @Before
    fun open() {
        assumeTrue("PC用の変換エンジンが必要", System.getenv("OSAKARUKAN_BUILD") != null)
        val models = File("../../models").canonicalFile
        // エンジンはテストの間ずっと1つなので、フォルダーも最初のものが使われる
        val folder = Paths.createTempDirectory("osakarukan-android").toFile()
        folder.deleteOnExit()
        val dictionary = File(models, Files.DICTIONARY).path
        assertTrue(Engine.open(File(models, Files.MODEL).path, dictionary, folder.path, 2))
        manage(Protocol.CLEAR_LEARNING)
        manage(Protocol.set(Preferences("ms-ime", learning = true, prediction = true)))

        editor = EditText(RuntimeEnvironment.getApplication())
        connection = editor.onCreateInputConnection(EditorInfo())
        composer = Composer(Engine::request, { connection }) { screen = it }
        composer.reset()
        if (screen?.on != true) assertTrue(composer.press("Zenkaku"))
    }

    private fun manage(message: String) = Protocol.answer(Engine.request(message)!!).getOrThrow()

    private fun type(keys: String) = keys.forEach { assertTrue(composer.press("$it")) }

    /** キーを打つたびに合間の仕事をして、入力の途中の候補を求める。 */
    private fun suggestions(keys: String): List<String> {
        for (key in keys) {
            type("$key")
            while (!Engine.prepare(true)) Unit
        }
        return composer.suggest()!!.candidates.map { it.text }
    }

    @Test
    fun theFirstConversionLeadsThePredictions() {
        for (keys in listOf("kanji", "kyou", "nihon", "kyouhaiitenkidesu")) {
            val first = suggestions(keys).first()
            assertTrue(composer.press("Space"))
            assertEquals(composing, first)
            assertTrue(composer.press("Enter"))
        }
        // 触れて選ぶと、その変換で確定する
        val first = suggestions("kyouhaiitenkidesu").first()
        editor.setText("")
        assertTrue(composer.press("Tab"))
        assertTrue(composer.press("1"))
        assertEquals("今日はいい天気です", first)
        assertEquals(first, text)
    }

    @Test
    fun typesConvertsAndCommits() {
        type("kyouhaiitenkidesu")
        assertEquals("きょうはいいてんきです", composing)
        assertTrue(composer.press("Space"))
        assertEquals("今日はいい天気です", composing)
        assertTrue(composer.press("Enter"))
        assertEquals("今日はいい天気です", text)
        assertEquals("", composing)
        // 何も入力していなければ、アプリのキーのまま
        assertFalse(composer.press("Enter"))
        assertFalse(composer.press("Left"))
    }

    /** 半角の英字では、単語の間だけ未確定にして、続きを候補に出す。 */
    @Test
    fun englishWordsArePredicted() {
        assertTrue(composer.press("Eisu"))
        assertFalse(composer.press("Space"))
        assertEquals("tomorrow", suggestions("tomo").first())
        assertEquals("tomo", composing)
        assertTrue(composer.press("Tab"))
        assertTrue(composer.press("1"))
        assertEquals("tomorrow", text)
        assertFalse(composer.press("Space"))
        type("xyz")
        assertTrue(composer.press("Space"))
        assertEquals("tomorrowxyz ", text)
        assertEquals("", composing)
        assertTrue(composer.press("Eisu"))
        // 大文字で打ち始めたときは、かなの入力のまま出る
        assertEquals("Tomorrow", suggestions("Tomo").first())
    }

    /** 「A」のままでも、画面キーボードで打つ英単語には候補を出す。 */
    @Test
    fun wordsTouchedWhileOffArePredicted() {
        assertTrue(composer.press("Zenkaku"))
        assertFalse(composer.press("t"))
        assertFalse(composer.press("1", emptyList()))
        "tomo".forEach { assertTrue(composer.press("$it", emptyList())) }
        assertEquals("tomo", composing)
        assertEquals("tomorrow", composer.suggest()!!.candidates.first().text)
        assertEquals(false, screen?.on)
        assertTrue(composer.press("Tab"))
        assertTrue(composer.press("Space", emptyList()))
        assertEquals("tomorrow ", text)
        assertEquals("", composing)
        assertEquals(false, screen?.on)
        assertFalse(composer.press("Space", emptyList()))
        assertTrue(composer.press("Zenkaku"))
        assertEquals(true, screen?.on)
    }

    /** 「A」での英単語の候補をオフにすると、英字はすぐにアプリに入る。ほかの予測は出る。 */
    @Test
    fun wordsTouchedWhileOffCanBeLeftToTheApp() {
        manage(Protocol.set(Preferences("ms-ime", learning = true, prediction = true, english = false)))
        assertTrue(composer.press("Zenkaku"))
        "tomo".forEach { assertFalse(composer.press("$it", emptyList())) }
        assertEquals("", composing)
        assertTrue(composer.press("Zenkaku"))
        assertEquals("Tomorrow", suggestions("Tomo").first())
    }

    @Test
    fun cursorMovesInsideTheReading() {
        connection.commitText("前", 1)
        type("aiu")
        assertTrue(composer.press("Left"))
        assertEquals(3, Selection.getSelectionEnd(editor.text))
        type("ka")
        assertEquals("前あいかう", text)
        assertEquals("あいかう", composing)
        assertEquals(4, Selection.getSelectionEnd(editor.text))
    }

    /** 画面キーボードで、予測の候補に触れたとき。どのキー割り当てでも同じ。 */
    @Test
    fun predictionsCanBeChosenByTouch() {
        for (style in listOf("ms-ime", "atok", "google")) {
            manage(Protocol.set(Preferences(style, learning = false, prediction = true)))
            editor.setText("")
            composer.reset()
            type("arigatou")
            val wanted = screen!!.candidates[1].text
            assertTrue(composer.press("Tab"))
            assertTrue(composer.press("2"))
            assertEquals(style, wanted, text)
            assertEquals("", composing)
        }
    }

    /** 「ryoukai」の1文字を、隣のキーと押し間違えたとき。 */
    @Test
    fun aNeighbouringKeyIsCorrected() {
        val near = mapOf('t' to Near('r', 1000), 'o' to Near('i', 1000))
        for (keys in listOf("tyoukai", "ryoukao")) {
            for (key in keys) assertTrue(composer.press("$key", listOfNotNull(near[key])))
            assertTrue(keys, screen!!.candidates.any { it.text == "了解" })
            repeat(2) { composer.press("Escape") }
        }
        type("ryoukj")
        composer.press("Backspace")
        type("a")
        assertEquals("りょうか", composing)
    }

    @Test
    fun escapeRemovesEverythingTyped() {
        type("kanji")
        repeat(2) { composer.press("Escape") }
        assertEquals("", text)
        assertFalse(composer.press("Escape"))
    }

    @Test
    fun candidatesAreShownAndLearned() {
        type("kanji")
        composer.press("Space")
        val first = composing
        composer.press("Space")
        val second = composing
        assertNotEquals(first, second)
        assertEquals(second, screen!!.candidates[screen!!.selected!!].text)
        composer.press("Enter")
        type("kanji")
        composer.press("Space")
        assertEquals(second, composing)

        // 学習した語の印は、設定でオンにしたときだけ付く
        composer.press("Space")
        assertTrue(screen!!.candidates.none { it.learned })
        repeat(3) { composer.press("Escape") }
        manage(Protocol.set(Preferences("ms-ime", learning = true, prediction = true, marks = true)))
        type("kanji")
        repeat(2) { composer.press("Space") }
        assertEquals(listOf(second), screen!!.candidates.filter { it.learned }.map { it.text })
    }

    @Test
    fun lastCommitAndSelectionAreReconverted() {
        type("kikai")
        composer.press("Space")
        composer.press("Enter")
        val word = text
        assertTrue(composer.press("Henkan"))
        assertEquals(word, text)
        assertEquals(word, composing)
        composer.press("Escape")
        assertEquals(word, text)
        assertEquals("", composing)

        editor.text = Editable.Factory.getInstance().newEditable("今日はいい天気です")
        connection.setSelection(5, 7)
        assertTrue(composer.press("Henkan"))
        assertEquals("天気", composing)
        composer.press("Space")
        composer.press("Enter")
        assertTrue(text.startsWith("今日はいい") && text.endsWith("です"))
        assertNotEquals("今日はいい天気です", text)

        // 対象がなければ、何も変えずにキーをアプリに渡す
        editor.setText("abc")
        connection.setSelection(3, 3)
        assertFalse(composer.press("Henkan"))
        assertEquals("abc", text)
    }

    @Test
    fun movingTheCursorAwayKeepsTheText() {
        connection.commitText("前", 1)
        type("ai")
        // 未確定の範囲の中と、遅れて届いた古い通知では、何もしない
        composer.selectionChanged(2, 2, 1, 3)
        composer.selectionChanged(0, 0, -1, -1)
        assertEquals("あい", composing)
        connection.setSelection(0, 0)
        composer.selectionChanged(0, 0, 1, 3)
        assertEquals("前あい", text)
        assertEquals("", composing)
        type("u")
        assertEquals("う前あい", text)
    }

    /** 打っている読みの途中に触れると、そこで直せる。 */
    @Test
    fun theReadingCanBeEditedWhereItIsTouched() {
        fun touch(at: Int) {
            connection.setSelection(1 + at, 1 + at)
            composer.selectionChanged(1 + at, 1 + at, 1, 1 + composing.length)
        }
        connection.commitText("前", 1)
        type("aiueo")
        touch(2)
        type("ka")
        assertEquals("前あいかうえお", text)
        assertEquals(4, editor.selectionStart)
        assertEquals("あいかうえお", composing)
        touch(1)
        assertTrue(composer.press("Backspace"))
        assertEquals("いかうえお", composing)
        // 末尾に戻して続ける
        touch(5)
        type("a")
        assertEquals("いかうえおあ", composing)
        // 前のキーについての遅れた通知では、カーソルを動かさない
        composer.selectionChanged(4, 4, 1, 4)
        type("i")
        assertEquals("いかうえおあい", composing)
        composer.selectionChanged(2, 2, 1, 8)
        type("u")
        assertEquals("前いかうえおあいう", text)
        // 物理キーボードの、同じ働きの別のキー
        touch(1)
        assertTrue(composer.press("Ctrl+h"))
        assertEquals("かうえおあいう", composing)
        // 触れた直後に画面が回転しても、そこで続けられる
        touch(1)
        editor.setText(text)
        editor.setSelection(2)
        connection = editor.onCreateInputConnection(EditorInfo())
        assertTrue(composer.resume())
        type("ki")
        assertEquals("かきうえおあいう", composing)
        assertEquals("前かきうえおあいう", text)
        // 触れた後に変換しても、全体が変換される
        touch(1)
        assertTrue(composer.press("Space"))
        assertTrue(composer.press("Enter"))
        assertEquals("", composing)
        assertEquals(text.length, editor.selectionStart)
    }

    @Test
    fun textFinishedByTheApplicationIsNotDuplicated() {
        type("kyouhaiitenkidesu")
        composer.press("Space")
        // Chromeは、IMEのウィンドウが隠れると自分で確定する
        connection.finishComposingText()
        composer.finish()
        assertEquals("今日はいい天気です", text)
        type("a")
        assertEquals("今日はいい天気ですあ", text)
        assertEquals("あ", composing)
    }

    /** 打つたびに[change]で文字を書き換えるアプリで、[keys]を打つ。 */
    private fun typeInto(keys: String, change: () -> Unit) {
        for (key in keys) {
            type("$key")
            change()
        }
    }

    /** 打つたびに`setText`で入れ直すアプリでは、同じ欄の入力が毎回始め直される。 */
    @Test
    fun romajiContinuesWhenTheApplicationSetsTheTextAgain() {
        for (upper in listOf(false, true)) {
            editor.setText("")
            typeInto("nihongo") {
                val new = if (upper) text.uppercase() else text
                editor.setText(new)
                editor.setSelection(new.length)
                connection = editor.onCreateInputConnection(EditorInfo())
                assertTrue(composer.resume())
            }
            assertEquals("にほんご", text)
            assertEquals("にほんご", composing)
            composer.press("Space")
            composer.press("Enter")
            assertEquals("日本語", text)
        }
    }

    /** アプリが未確定の印だけを外しても、同じ文字が重ならない。 */
    @Test
    fun textIsNotRepeatedWhenTheApplicationDropsTheMark() {
        editor.setText("前後")
        editor.setSelection(1)
        composer.reset()
        typeInto("kaki") {
            BaseInputConnection.removeComposingSpans(editor.text)
            composer.selectionChanged(editor.selectionStart, editor.selectionEnd, -1, -1)
        }
        assertEquals("前かき後", text)
        // 読みの途中にカーソルがあるとき
        composer.press("Left")
        BaseInputConnection.removeComposingSpans(editor.text)
        composer.selectionChanged(editor.selectionStart, editor.selectionEnd, -1, -1)
        type("a")
        assertEquals("前かあき後", text)
        assertEquals("かあき", composing)
    }

    /** アプリが文字を消した後に、消えた文字を入れ直さない。 */
    @Test
    fun textRemovedByTheApplicationDoesNotComeBack() {
        type("ka")
        composer.selectionChanged(1, 1, 0, 1)
        editor.text.clear()
        composer.selectionChanged(0, 0, -1, -1)
        type("a")
        assertEquals("あ", text)

        // 始め直された欄に別の文字があれば、続きにしない
        editor.setText("別")
        editor.setSelection(1)
        connection = editor.onCreateInputConnection(EditorInfo())
        assertFalse(composer.resume())
        composer.finish()
        type("i")
        assertEquals("別い", text)
    }

    @Test
    fun privateFieldsAreNotLearned() {
        Engine.setPrivate(true)
        type("kanji")
        repeat(2) { composer.press("Space") }
        composer.press("Enter")
        Engine.setPrivate(false)
        val learned = manage("{\"Manage\":{\"Learned\":{\"query\":\"\"}}}")
        assertEquals(0, learned.getJSONObject("Learned").getInt("total"))
    }

    @Test
    fun brokenEngineLeavesTheTextAndPassesKeys() {
        type("ai")
        val broken = Composer({ null }, { connection }) { screen = it }
        assertFalse(broken.press("a"))
        assertFalse(screen!!.on)
        assertEquals("あい", text)
    }
}
