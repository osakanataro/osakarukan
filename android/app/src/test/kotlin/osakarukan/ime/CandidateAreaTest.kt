package osakarukan.ime

import android.app.Application
import android.graphics.Insets
import android.graphics.Matrix
import android.graphics.Point
import android.graphics.Rect
import android.graphics.RectF
import android.view.View
import android.view.WindowInsets
import android.view.inputmethod.CursorAnchorInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], application = Application::class)
class CandidateAreaTest {
    private val area = CandidateArea(RuntimeEnvironment.getApplication()) {}

    /** 「きょうは」「いいてんき」。1文字は幅20、高さ30。アプリの左上は(100, 200)。 */
    private fun info(y: Float, composing: Boolean = true) = CursorAnchorInfo.Builder().apply {
        setMatrix(Matrix().apply { setTranslate(100f, 200f) })
        val visible = CursorAnchorInfo.FLAG_HAS_VISIBLE_REGION
        setInsertionMarkerLocation(180f, y, y + 25, y + 30, visible)
        if (composing) {
            setComposingText(5, "今日はいい天気")
            repeat(7) { addCharacterBounds(5 + it, it * 20f, y, it * 20f + 20, y + 30, visible) }
        }
    }.build()

    private fun screen(focused: Int?, count: Int = 5) = Screen(
        on = true,
        parts = listOf(Part("今日は", focused == 0), Part("いい天気", focused == 1)),
        cursor = 0,
        candidates = List(count) { Item("候補$it", false) },
        selected = if (focused == null) null else 0,
        page = 0,
        pages = 1,
    )

    private fun layout(height: Int = 1800) {
        area.measure(
            View.MeasureSpec.makeMeasureSpec(1200, View.MeasureSpec.EXACTLY),
            View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.AT_MOST),
        )
        area.layout(0, 0, 1200, area.measuredHeight)
    }

    private fun show(screen: Screen, anchor: CursorAnchorInfo?): Rect {
        area.anchor = anchor
        area.show(screen)
        layout()
        return area.touchable
    }

    @Test
    fun listIsPlacedAtTheFocusedClause() {
        val first = show(screen(0), info(0f))
        assertEquals(100, first.left)
        assertTrue("$first", first.top in 230..235)
        assertEquals("アプリの画面は動かさない", 1800, area.contentTop)
        // 次の文節は、3文字ぶん右
        assertEquals(160, show(screen(1), info(0f)).left)
        // 予測は、未確定の文字の先頭にそろえる
        assertEquals(100, show(screen(null), info(0f)).left)
        // 文字の範囲を知らせないアプリでは、カーソルの位置に出す
        assertEquals(280, show(screen(0), info(0f, composing = false)).left)
    }

    @Test
    fun listMovesAboveNearTheBottomAndStaysInside() {
        val low = show(screen(0), info(1550f))
        assertTrue("$low", low.bottom in 1745..1750 && low.height() > 50)
        val line = RectF(1190f, 100f, 1200f, 130f)
        assertEquals(Point(900, 132), CandidateArea.place(line, 300, 200, 1200, 1800, 2))
        // 上にも下にも入らない、または文字が画面の外
        assertNull(CandidateArea.place(line, 300, 1790, 1200, 1800, 2))
        assertNull(CandidateArea.place(RectF(0f, -40f, 9f, -10f), 300, 200, 1200, 1800, 2))
    }

    @Test
    fun listIsSplitIntoColumnsWhenTheScreenIsLow() {
        val single = show(screen(0, 9), info(0f))
        // 横長の画面の中ほど。上下とも、1列では入らない
        val height = 230 + single.height() + 20
        area.anchor = info(height / 2f - 215)
        layout(height)
        val split = area.touchable
        assertEquals(height, area.contentTop)
        assertTrue("$single $split", split.width() > single.width() * 1.8 && split.height() < single.height() * 0.6)
        assertTrue("$split", split.top >= 0 && split.bottom <= height)
        // 列を分けても入らなければ、下の帯
        area.anchor = info(-150f)
        layout(120)
        assertEquals(1200, area.touchable.width())
    }

    @Test
    fun barIsUsedWhenThePositionIsUnknown() {
        val bar = show(screen(0), null)
        assertEquals(0, bar.left)
        assertEquals(1200, bar.right)
        assertEquals(1800, bar.bottom)
        assertEquals(bar.top, area.contentTop)
        // 空にしても帯の場所を保ち、アプリの画面を動かさない
        area.clear()
        layout()
        assertEquals(bar, area.touchable)
    }

    /** 横向きで、戻るボタンやカメラの穴が左右にあるとき。 */
    @Test
    fun candidatesAvoidTheSidesOfTheScreen() {
        val sides = Insets.of(150, 0, 90, 0)
        val insets = WindowInsets.Builder().setInsets(WindowInsets.Type.displayCutout(), sides).build()
        val before = show(screen(0), info(0f))
        area.dispatchApplyWindowInsets(insets)
        layout()
        assertEquals(150, area.touchable.left)
        assertEquals(before.width(), area.touchable.width())
        area.anchor = CursorAnchorInfo.Builder().setMatrix(Matrix()).setInsertionMarkerLocation(
            1190f, 200f, 225f, 230f, CursorAnchorInfo.FLAG_HAS_VISIBLE_REGION,
        ).build()
        layout()
        assertEquals(1200 - 90, area.touchable.right)
        show(screen(0), null)
        assertEquals(listOf(150, 90), area.getChildAt(0).let { listOf(it.paddingLeft, it.paddingRight) })
    }

    /** タスクバーや、画面の下のボタンに重ならない。 */
    @Test
    fun candidatesAvoidTheButtonsAtTheBottom() {
        val bottom = Insets.of(0, 0, 0, 100)
        val insets = WindowInsets.Builder().setInsets(WindowInsets.Type.navigationBars(), bottom).build()
        area.dispatchApplyWindowInsets(insets)
        val bar = show(screen(0), null)
        assertEquals(1700, bar.bottom)
        assertEquals(bar.top, area.contentTop)
        // 下に置くとボタンに重なるときは、文字の上に置く
        val list = show(screen(0), info(0f)).height()
        val y = 1800f - 200 - 32 - list
        assertTrue("${area.touchable}", show(screen(0), info(y)).bottom <= 200 + y)
        assertTrue(show(screen(0), info(y - 101)).let { it.top > y && it.bottom <= 1700 })
    }

    @Test
    fun clearedListLeavesNothingToTouch() {
        show(screen(0), info(0f))
        area.clear()
        layout()
        assertTrue(area.touchable.isEmpty)
        assertEquals(1800, area.contentTop)
    }
}
