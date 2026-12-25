package osakarukan.ime

import android.app.Application
import android.inputmethodservice.InputMethodService
import android.view.View
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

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
}
