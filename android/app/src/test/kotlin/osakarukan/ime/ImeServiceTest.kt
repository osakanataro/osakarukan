package osakarukan.ime

import android.app.Application
import android.inputmethodservice.InputMethodService
import android.text.InputType
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.TextView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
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

    /** 画面キーボードの帯に見えている候補。 */
    private fun View.candidates(): List<TextView> {
        val bar = (this as ViewGroup).getChildAt(0) as ViewGroup
        val row = bar.getChildAt(0) as ViewGroup
        return List(row.childCount) { row.getChildAt(it) as TextView }.filter { it.isClickable }
    }

    @Test
    @Config(qualifiers = "w800dp-h1200dp-keyshidden-nokeys")
    fun theSoftKeyboardOffersTheFirstConversionWhileTyping() {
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

        val press = ReflectionHelpers.getField<(String, List<Near>) -> Unit>(panel.keyboard, "press")
        fun type(keys: String) = keys.forEach { press("$it", emptyList()) }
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
