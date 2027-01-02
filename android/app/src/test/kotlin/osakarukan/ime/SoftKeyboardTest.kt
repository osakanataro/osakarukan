package osakarukan.ime

import android.graphics.Insets
import android.os.Looper
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import android.view.WindowInsets
import android.widget.TextView
import java.time.Duration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], application = android.app.Application::class, qualifiers = "w600dp-h960dp")
class SoftKeyboardTest {
    private val typed = mutableListOf<String>()
    private var near = emptyList<Near>()
    private lateinit var keyboard: SoftKeyboard

    @Before
    fun open() {
        val context = RuntimeEnvironment.getApplication()
        keyboard = SoftKeyboard(context, CandidateStyle(context), { name, others -> typed += name; near = others })
        val free = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED)
        keyboard.measure(View.MeasureSpec.makeMeasureSpec(WIDTH, View.MeasureSpec.EXACTLY), free)
        keyboard.layout(0, 0, WIDTH, keyboard.measuredHeight)
    }

    private fun key(label: String): View =
        List(keyboard.childCount, keyboard::getChildAt).first { (it as TextView).text.toString() == label }

    private fun center(label: String) = key(label).let { (it.left + it.right) / 2f to (it.top + it.bottom) / 2f }

    /** 指の動き。[points]は、触れている指すべての位置。[first]は、最初の指の番号。 */
    private fun touch(
        action: Int, vararg points: Pair<Float, Float>, index: Int = 0, first: Int = 0, on: View = keyboard,
    ) {
        val now = SystemClock.uptimeMillis()
        val ids = Array(points.size) { MotionEvent.PointerProperties().apply { id = first + it } }
        val places = Array(points.size) {
            MotionEvent.PointerCoords().apply { x = points[it].first; y = points[it].second }
        }
        val full = action or (index shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
        val event = MotionEvent.obtain(now, now, full, points.size, ids, places, 0, 0, 1f, 1f, 0, 0, 0, 0)
        on.dispatchTouchEvent(event)
        event.recycle()
    }

    private fun tap(label: String) {
        val at = center(label)
        touch(MotionEvent.ACTION_DOWN, at)
        touch(MotionEvent.ACTION_UP, at)
    }

    private fun pass(time: Long) = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(time))

    @Test
    fun everyKeyTypesItsOwnName() {
        for (page in listOf(SoftKeys.LETTERS, SoftKeys.SYMBOLS, SoftKeys.MORE)) {
            val look = SoftKeys.Look(page = page, isOn = true)
            for (key in SoftKeys.rows(look).flatten().filter { !it.name.startsWith("@") || it.name == SoftKeys.MODE }) {
                keyboard.look = look
                typed.clear()
                tap(key.label)
                assertEquals(listOf(key.name), typed)
            }
        }
    }

    @Test
    fun theWholeAreaBelongsToSomeKey() {
        // 「a」の左端と、キーの間の隙間
        touch(MotionEvent.ACTION_DOWN, 0f to center("a").second)
        touch(MotionEvent.ACTION_UP, 0f to center("a").second)
        val between = key("q").right + 1f to center("q").second
        touch(MotionEvent.ACTION_DOWN, between)
        touch(MotionEvent.ACTION_UP, between)
        assertEquals(listOf("a", "q"), typed)
    }

    @Test
    fun overlappingFingersKeepTheOrder() {
        val (k, a) = center("k") to center("a")
        touch(MotionEvent.ACTION_DOWN, k)
        touch(MotionEvent.ACTION_POINTER_DOWN, k, a, index = 1)
        assertEquals(listOf("k"), typed)
        touch(MotionEvent.ACTION_POINTER_UP, k, a, index = 0)
        touch(MotionEvent.ACTION_UP, a, first = 1)
        // 先に触れた指は、次の指が触れたときに打ち終わっている
        assertEquals(listOf("k", "a"), typed)
    }

    @Test
    fun shiftWorksOnceAndLocksOnDoubleTap() {
        tap("⇧")
        tap("A")
        tap("a")
        tap("⇧")
        tap("⇧")
        tap("A")
        tap("B")
        pass(SoftKeyboard.DOUBLE)
        tap("⇪")
        tap("a")
        assertEquals(listOf("A", "a", "A", "B", "a"), typed)
    }

    @Test
    fun clausesCanBeResizedWhileConverting() {
        val converting = SoftKeys.Look(isOn = true, isComposing = true, isConverting = true)
        keyboard.look = converting
        for (label in listOf("◀", "区切", "短", "短", "長", "q", "区切", "▶", "区切")) tap(label)
        // 確定すると、元のキーに戻る
        keyboard.look = keyboard.look.copy(isComposing = false, isConverting = false)
        for (label in listOf("◀", "⇧", "Q")) tap(label)
        val resized = listOf("Shift+Left", "Shift+Left", "Shift+Right")
        assertEquals(listOf("Left") + resized + listOf("q", "Right", "Left", "Q"), typed)
    }

    @Test
    fun backspaceRepeatsWhileHeld() {
        val at = center("⌫")
        touch(MotionEvent.ACTION_DOWN, at)
        pass(SoftKeyboard.REPEAT_AFTER + SoftKeyboard.REPEAT * 2)
        touch(MotionEvent.ACTION_UP, at)
        assertEquals(List(3) { "Backspace" }, typed)
        pass(1000)
        assertEquals(3, typed.size)
        tap("⌫")
        assertEquals(4, typed.size)
    }

    @Test
    fun holdingThePeriodOffersOtherMarks() {
        keyboard.look = SoftKeys.Look(isOn = true)
        val at = center("。")
        /** 長押ししてから、横に[moves]の順に動かして離し、打たれたものを返す。 */
        fun hold(vararg moves: Float): List<String> {
            typed.clear()
            touch(MotionEvent.ACTION_DOWN, at)
            pass(SoftKeyboard.REPEAT_AFTER)
            assertEquals(emptyList<String>(), typed)
            for (move in moves) touch(MotionEvent.ACTION_MOVE, at.first + move to at.second)
            touch(MotionEvent.ACTION_UP, at.first + (moves.lastOrNull() ?: 0f) to at.second)
            return typed.toList()
        }
        val step = maxOf(key("。").width, 48).toFloat()
        assertEquals(listOf(","), hold())
        assertEquals(listOf("!"), hold(-step))
        assertEquals(listOf("?"), hold(step))
        assertEquals(listOf(","), hold(step, 0f))
        // 大きく外して離すと、何も打たない
        assertEquals(emptyList<String>(), hold(-4 * step))
        // 取り消された後と、短く押したときは、いつもどおり
        touch(MotionEvent.ACTION_DOWN, at)
        pass(SoftKeyboard.REPEAT_AFTER)
        touch(MotionEvent.ACTION_CANCEL, at)
        tap("。")
        assertEquals(listOf("."), typed)
        // 次のキーに触れたら、選んでいたものを先に打つ
        typed.clear()
        touch(MotionEvent.ACTION_DOWN, at)
        pass(SoftKeyboard.REPEAT_AFTER)
        touch(MotionEvent.ACTION_POINTER_DOWN, at, center("a"), index = 1)
        touch(MotionEvent.ACTION_POINTER_UP, at, center("a"), index = 0)
        touch(MotionEvent.ACTION_UP, center("a"), first = 1)
        assertEquals(listOf(",", "a"), typed)
        // 日本語入力がオフの間は、ふつうの「.」のまま
        keyboard.look = SoftKeys.Look()
        typed.clear()
        touch(MotionEvent.ACTION_DOWN, center("."))
        pass(1000)
        touch(MotionEvent.ACTION_UP, center("."))
        assertEquals(listOf("."), typed)
    }

    @Test
    fun holdingTheTopRowTypesDigits() {
        fun hold(label: String) {
            touch(MotionEvent.ACTION_DOWN, center(label))
            pass(SoftKeyboard.REPEAT_AFTER)
            touch(MotionEvent.ACTION_UP, center(label))
        }
        for (isOn in listOf(true, false)) {
            keyboard.look = SoftKeys.Look(isOn = isOn)
            typed.clear()
            "qwertyuiop".forEach { hold("$it") }
            assertEquals("1234567890".map { "$it" }, typed)
        }
        // 大文字の間も打て、次の1文字だけの大文字はそこで終わる
        typed.clear()
        tap("⇧")
        hold("Q")
        tap("q")
        assertEquals(listOf("1", "q"), typed)
    }

    @Test
    fun holdingWorksWhileTheFingerTrembles() {
        val at = center("t")
        touch(MotionEvent.ACTION_DOWN, at)
        repeat(100) {
            pass(5)
            touch(MotionEvent.ACTION_MOVE, at.first + it % 2 to at.second)
        }
        touch(MotionEvent.ACTION_UP, at)
        assertEquals(listOf("5"), typed)
    }

    @Test
    fun slidingToTheNextKeyTypesOnlyThatKey() {
        touch(MotionEvent.ACTION_DOWN, center("s"))
        touch(MotionEvent.ACTION_MOVE, center("d"))
        touch(MotionEvent.ACTION_UP, center("d"))
        touch(MotionEvent.ACTION_DOWN, center("s"))
        touch(MotionEvent.ACTION_CANCEL, center("s"))
        assertEquals(listOf("d"), typed)
    }

    @Test
    fun nearbyKeysDependOnThePlaceTouched() {
        fun costs() = near.associate { it.key to it.cost }
        tap("t")
        assertEquals(setOf('r', 'y', 'g'), costs().keys)
        // 「r」との境目に触れたら、「r」のつもりだった可能性が高い
        val edge = key("t").left + 1f to center("t").second
        touch(MotionEvent.ACTION_DOWN, edge)
        touch(MotionEvent.ACTION_UP, edge)
        assertEquals("t", typed.last())
        assertTrue("${costs()}", costs().getValue('r') < 500 && 'y' !in costs())
        // 文字ではないキーは、押し間違いとして扱わない
        tap("⌫")
        assertEquals(emptyList<Near>(), near)
        tap("m")
        assertTrue(near.all { it.key in 'a'..'z' || it.key == '-' })
    }

    /** 端に近い文字は、中央寄りに触れても打てる。 */
    @Test
    fun lettersNearTheEdgeReachTowardTheCenter() {
        /** [left]と右隣の境目から、キーの幅の[part]だけ右に触れたときに打つキー。 */
        fun typedAt(left: String, part: Float): String {
            val view = key(left)
            val at = view.right + part * WIDTH / 10 to center(left).second
            touch(MotionEvent.ACTION_DOWN, at)
            touch(MotionEvent.ACTION_UP, at)
            return typed.last()
        }
        assertEquals(listOf("a", "s"), listOf(typedAt("a", 0.1f), typedAt("a", 0.3f)))
        assertEquals(listOf("i", "o"), listOf(typedAt("i", -0.2f), typedAt("i", -0.05f)))
        // 中央では変えない
        assertEquals(listOf("t", "y"), listOf(typedAt("t", -0.05f), typedAt("t", 0.1f)))
        // 文字を消すキーとシフトの範囲は変えない
        assertEquals(listOf("m", "Backspace"), listOf(typedAt("m", -0.05f), typedAt("m", 0.1f)))
        typed.clear()
        val shift = key("z").left - 0.1f * WIDTH / 10 to center("z").second
        touch(MotionEvent.ACTION_DOWN, shift)
        touch(MotionEvent.ACTION_UP, shift)
        assertEquals(emptyList<String>(), typed)
    }

    @Test
    fun japaneseCannotBeTurnedOnInPasswords() {
        keyboard.look = SoftKeys.Look(isAllowed = false)
        tap("A")
        assertEquals(emptyList<String>(), typed)
    }

    @Test
    fun labelsFollowTheState() {
        fun labels(look: SoftKeys.Look) = SoftKeys.rows(look).flatten().associate { it.name to it.label }
        val idle = labels(SoftKeys.Look(isOn = true, action = "検索"))
        assertEquals(listOf("検索", "空白", "あ", "、"), listOf("Enter", "Space", SoftKeys.MODE, ",").map(idle::get))
        val busy = labels(SoftKeys.Look(isOn = true, isComposing = true, action = "検索"))
        assertEquals(listOf("確定", "変換"), listOf("Enter", "Space").map(busy::get))
        // オフのまま打つ英単語では、Spaceは空白を入れる
        val word = labels(SoftKeys.Look(isComposing = true))
        assertEquals(listOf("確定", "空白", "A"), listOf("Enter", "Space", SoftKeys.MODE).map(word::get))
    }

    /** Googlebookのような横に長い画面では、広がりすぎずに中央に置く。 */
    @Test
    fun wideScreensKeepTheKeysTogether() {
        val context = RuntimeEnvironment.getApplication()
        val panel = SoftPanel(context, {}, { _, _ -> })
        for (screen in listOf(600, 1824)) {
            val free = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED)
            panel.measure(View.MeasureSpec.makeMeasureSpec(screen, View.MeasureSpec.EXACTLY), free)
            panel.layout(0, 0, screen, panel.measuredHeight)
            assertEquals(minOf(screen, SoftKeyboard.MAX_WIDTH), panel.keyboard.width)
            assertEquals((screen - panel.keyboard.width) / 2, panel.keyboard.left)
            assertEquals(panel.keyboard.left, panel.bar.paddingLeft)
        }
    }

    /** キーボードの左右の空きを持ったままでも、キーを打てる。 */
    @Test
    fun keysWorkWhileAHandRestsBesideThem() {
        val context = RuntimeEnvironment.getApplication()
        val panel = SoftPanel(context, {}, { name, _ -> typed += name })
        val free = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED)
        panel.measure(View.MeasureSpec.makeMeasureSpec(1824, View.MeasureSpec.EXACTLY), free)
        panel.layout(0, 0, 1824, panel.measuredHeight)
        keyboard = panel.keyboard
        val (x, y) = center("g")
        val key = keyboard.left + x to keyboard.top + y
        val hand = 50f to key.second
        touch(MotionEvent.ACTION_DOWN, hand, on = panel)
        repeat(2) {
            touch(MotionEvent.ACTION_POINTER_DOWN, hand, key, index = 1, on = panel)
            touch(MotionEvent.ACTION_POINTER_UP, hand, key, index = 1, on = panel)
        }
        touch(MotionEvent.ACTION_UP, hand, on = panel)
        assertEquals(listOf("g", "g"), typed)
    }

    /** 横向きでは、戻るボタンやカメラの穴が左右に来ることがある。 */
    @Test
    fun keysAvoidTheSidesOfTheScreen() {
        val context = RuntimeEnvironment.getApplication()
        val panel = SoftPanel(context, {}, { _, _ -> })
        val insets = WindowInsets.Builder()
            .setInsets(WindowInsets.Type.navigationBars(), Insets.of(0, 0, 90, 0))
            .setInsets(WindowInsets.Type.displayCutout(), Insets.of(40, 0, 0, 0))
            .build()
        panel.dispatchApplyWindowInsets(insets)
        val free = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED)
        panel.measure(View.MeasureSpec.makeMeasureSpec(WIDTH, View.MeasureSpec.EXACTLY), free)
        panel.layout(0, 0, WIDTH, panel.measuredHeight)
        for (view in listOf(panel.bar, panel.keyboard)) {
            assertEquals(listOf(40, WIDTH - 90), listOf(view.left, view.right))
        }
    }

    /** 端末の文字を大きくしても、キーの文字が欠けない。 */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(qualifiers = "w360dp-h740dp-xhdpi")
    fun largeLettersFitOnAPhone() = lettersFit()

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(qualifiers = "w740dp-h360dp-land-xhdpi")
    fun largeLettersFitOnAPhoneOnItsSide() = lettersFit()

    private fun lettersFit() {
        val context = RuntimeEnvironment.getApplication()
        val screen = context.resources.displayMetrics.widthPixels
        var normal = 0f
        for (scale in listOf(1f, 1.3f, 2f)) {
            RuntimeEnvironment.setFontScale(scale)
            val keyboard = SoftKeyboard(context, CandidateStyle(context), { _, _ -> })
            for (page in listOf(SoftKeys.LETTERS, SoftKeys.SYMBOLS, SoftKeys.MORE)) {
                keyboard.look = SoftKeys.Look(page = page, isOn = true)
                val free = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED)
                keyboard.measure(View.MeasureSpec.makeMeasureSpec(screen, View.MeasureSpec.EXACTLY), free)
                keyboard.layout(0, 0, screen, keyboard.measuredHeight)
                for (index in 0 until keyboard.childCount) {
                    val key = keyboard.getChildAt(index) as TextView
                    val metrics = key.paint.fontMetrics
                    assertEquals("${key.text} $scale", 0, key.layout.getEllipsisCount(0))
                    assertTrue("${key.text} $scale", metrics.bottom - metrics.top <= key.height + 0.5f)
                }
            }
            // 長いボタン名は、読める大きさのまま省略する
            keyboard.look = SoftKeys.Look(action = "メッセージを送信する")
            val action = keyboard.getChildAt(keyboard.childCount - 1) as TextView
            assertTrue(action.textSize >= 12 * context.resources.displayMetrics.density)
            keyboard.look = SoftKeys.Look(isOn = true)
            // 入る限り、端末の設定に合わせて大きくする
            val size = (keyboard.getChildAt(0) as TextView).textSize
            if (scale == 1f) normal = size
            assertTrue(size >= normal)
        }
    }

    /** 高さが変わった直後のタッチは、CPUが重いと、画面キーボードを素通りして後ろのアプリに届く。 */
    @Test
    fun candidatesDoNotChangeTheHeight() {
        val context = RuntimeEnvironment.getApplication()
        val bar = CandidateBar(context, CandidateStyle(context)) {}
        fun height(): Int {
            val free = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED)
            bar.measure(View.MeasureSpec.makeMeasureSpec(WIDTH, View.MeasureSpec.EXACTLY), free)
            return bar.measuredHeight
        }
        bar.showNote("")
        val empty = height()
        assertTrue(empty > 0)
        for (texts in listOf(listOf(), listOf("a"), listOf("漢字", "かな"), listOf("😀", "ไทย", "ཨོཾ"))) {
            bar.show(Screen(true, emptyList(), 0, texts.map { Item(it, learned = true) }, 0, 0, 2))
            assertEquals("$texts", empty, height())
            bar.show(Screen(true, emptyList(), 0, texts.map { Item(it, learned = false) }, null, 0, 1))
            assertEquals("$texts", empty, height())
        }
    }

    private companion object {
        const val WIDTH = 600
    }
}
