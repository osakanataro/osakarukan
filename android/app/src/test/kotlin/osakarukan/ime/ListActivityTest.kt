package osakarukan.ime

import android.app.AlertDialog
import android.graphics.Rect
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.ListView
import android.widget.ScrollView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowAlertDialog

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], application = android.app.Application::class)
class ListActivityTest {
    @Before
    fun open() {
        assumeTrue("PC用の変換エンジンが必要", System.getenv("OSAKARUKAN_BUILD") != null)
        Host.load(RuntimeEnvironment.getApplication())
        settle()
        ask(Protocol.CLEAR_LEARNING)
        ask(Protocol.set(Preferences("ms-ime", learning = true, prediction = true)))
        words().forEach { ask(Protocol.removeWord(it)) }
    }

    private fun ask(message: String) = Protocol.answer(Engine.request(message)!!).getOrThrow()
    private fun words() = Protocol.words(ask(Protocol.words(""))).items
    private fun learned() = Protocol.learned(ask(Protocol.learned(""))).items

    private fun ListActivity<*>.rows(): List<Any> {
        val list = findViewById<ListView>(ListActivity.LIST)
        return List(list.adapter.count) { list.adapter.getItem(it) }
    }

    private fun ListActivity<*>.tap(row: Int, button: Int) {
        val list = findViewById<ListView>(ListActivity.LIST)
        list.performItemClick(list.adapter.getView(row, null, list), row, row.toLong())
        ShadowAlertDialog.getLatestAlertDialog().getButton(button).performClick()
        settle()
    }

    private fun ListActivity<*>.status() = findViewById<android.widget.TextView>(ListActivity.MESSAGE).text.toString()

    private fun ListActivity<*>.fill(id: Int, text: String) {
        findViewById<EditText>(id).setText(text)
    }

    /** 「かんじ」を2番目の候補で確定して、学習させる。 */
    private fun learn() {
        Engine.setPrivate(false)
        Engine.request(Protocol.DISCARD)
        if (!Protocol.reply(Engine.request(Protocol.DISCARD)!!).screen.on) {
            Engine.request(Protocol.press("Zenkaku"))
        }
        for (key in listOf("k", "a", "n", "j", "i", "Space", "Space", "Enter")) {
            Engine.request(Protocol.press(key))
        }
    }

    @Test
    fun learnedWordIsDisabledWithoutBeingDeleted() {
        learn()
        val word = learned().single()
        val screen = Robolectric.buildActivity(LearnedActivity::class.java).setup().get()
        settle()
        assertEquals(listOf<Any>(word), screen.rows())

        screen.tap(0, AlertDialog.BUTTON_NEGATIVE)
        assertEquals(word, learned().single())
        screen.tap(0, AlertDialog.BUTTON_POSITIVE)
        assertEquals(word.copy(disabled = true), learned().single())
        assertEquals(learned(), screen.rows())
        // もう一度確定しても、無効のまま
        learn()
        assertEquals(true, learned().single { it.surface == word.surface }.disabled)

        screen.tap(0, AlertDialog.BUTTON_POSITIVE)
        assertEquals(false, learned().single { it.surface == word.surface }.disabled)
    }

    @Test
    fun wordsAreAddedSearchedAndRemoved() {
        val screen = Robolectric.buildActivity(WordsActivity::class.java).setup().get()
        fun add(reading: String, surface: String) {
            screen.fill(WordsActivity.READING, reading)
            screen.fill(WordsActivity.READING + 1, surface)
            screen.findViewById<android.view.View>(WordsActivity.ADD).performClick()
            settle()
        }
        settle()
        add("おさかるかん", "osakarukan")
        add("てすと", "試験用")
        assertEquals(2, screen.rows().size)
        assertEquals("", screen.findViewById<EditText>(WordsActivity.READING).text.toString())
        // 重なる語と空の欄では増えず、書きかけの内容も消さない
        add("てすと", "試験用")
        add("", "")
        assertEquals(2, words().size)

        screen.fill(ListActivity.SEARCH, "試験")
        settle()
        assertEquals(listOf<Any>(Word("てすと", "試験用", "")), screen.rows())
        screen.tap(0, AlertDialog.BUTTON_POSITIVE)
        assertEquals(listOf(Word("おさかるかん", "osakarukan", "")), words())
        // 絞り込んでいても、登録した語が見える
        add("さかな", "魚")
        assertEquals("", screen.findViewById<EditText>(ListActivity.SEARCH).text.toString())
        assertEquals(words(), screen.rows())
        assertEquals("登録しました", screen.status())
    }

    @Test
    fun revisionsShowTheTendencyAndLikelyFixes() {
        val screen = Robolectric.buildActivity(RevisionsActivity::class.java).setup().get()
        settle()
        assertEquals("まだ記録がありません\n0件", screen.status())
        learn()
        fun press(vararg keys: String) = keys.forEach { Engine.request(Protocol.press(it)) }
        repeat(2) { press("k", "a", "i", "g", "u", "Backspace", "g", "i", "Enter") }
        press("k", "a", "i", "g", "i", "i", "Backspace", "Enter")

        screen.fill(ListActivity.SEARCH, "u")
        settle()
        val item = screen.rows().single() as Revision
        assertEquals(listOf<Any>("gu", "gi", 2, true), listOf(item.typed, item.meant, item.count, item.isLikely))
        screen.fill(ListActivity.SEARCH, "")
        settle()
        assertEquals(2, screen.rows().size)
        assertEquals("全部で3回：隣のキー 2回（66%）、余分なキー 1回（33%）\n2件", screen.status())
        ask(Protocol.CLEAR_LEARNING)
        assertEquals(0, Protocol.revisions(ask(Protocol.revisions(""))).total)
    }

    /** 探すためや登録するために打った語は、学習させない。 */
    @Test
    fun wordsTypedToSearchAreNotLearned() {
        val screen = Robolectric.buildActivity(WordsActivity::class.java).setup().get()
        for (id in List(3) { WordsActivity.READING + it } + ListActivity.SEARCH) {
            val info = EditorInfo()
            screen.findViewById<EditText>(id).onCreateInputConnection(info)
            assertTrue(info.imeOptions and EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING != 0)
        }
    }

    /** キーボードが出て画面が低くなっても、「登録」まで動かせて、一覧も見える。 */
    @Test
    @Config(qualifiers = "w640dp-h360dp")
    fun everyControlIsReachableOnALowScreen() {
        val screen = Robolectric.buildActivity(WordsActivity::class.java).setup().get()
        settle()
        val column = screen.findViewById<ViewGroup>(android.R.id.content).getChildAt(0)
        fun exactly(size: Int) = View.MeasureSpec.makeMeasureSpec(size, View.MeasureSpec.EXACTLY)
        column.measure(exactly(640), exactly(180))
        column.layout(0, 0, 640, 180)
        val list = screen.findViewById<View>(ListActivity.LIST)
        assertTrue("${list.height}", list.height >= 40)
        val add = screen.findViewById<View>(WordsActivity.ADD)
        val frame = generateSequence(add.parent) { it.parent }.filterIsInstance<ScrollView>().first()
        assertTrue(frame.canScrollVertically(1))
        add.requestRectangleOnScreen(Rect(0, 0, add.width, add.height), true)
        val visible = Rect(0, 0, add.width, add.height).also { frame.offsetDescendantRectToMyCoords(add, it) }
        assertTrue("$visible", visible.top >= frame.scrollY && visible.bottom <= frame.scrollY + frame.height)
    }

    /** ウィンドウの大きさを変えても、書きかけの語が消えない。 */
    @Test
    fun resizingKeepsWhatWasTyped() {
        val controller = Robolectric.buildActivity(WordsActivity::class.java).setup()
        settle()
        val activity = controller.get()
        val typed = activity.findViewById<EditText>(WordsActivity.READING)
        typed.setText("かきかけ")
        val narrow = android.content.res.Configuration(activity.resources.configuration).apply {
            screenWidthDp = 400
            smallestScreenWidthDp = 400
        }
        controller.configurationChange(narrow)
        assertEquals(activity, controller.get())
        assertEquals("かきかけ", typed.text.toString())
    }
}
