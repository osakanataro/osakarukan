package osakarukan.ime

import android.os.Looper
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], application = android.app.Application::class)
class SettingsActivityTest {
    private fun preferences(): Preferences =
        Protocol.preferences(Protocol.answer(Engine.request(Protocol.STATE)!!).getOrThrow())

    /** 裏の読み込みと、画面への反映が終わるまで待つ。 */
    private fun settle() {
        val end = System.nanoTime() + TimeUnit.SECONDS.toNanos(30)
        do {
            Thread.sleep(50)
            shadowOf(Looper.getMainLooper()).idle()
        } while (Host.state != Host.State.READY && System.nanoTime() < end)
        repeat(5) {
            Thread.sleep(50)
            shadowOf(Looper.getMainLooper()).idle()
        }
        assertEquals(Host.State.READY, Host.state)
    }

    @Test
    fun recreatingTheScreenKeepsTheSettings() {
        assumeTrue("PC用の変換エンジンが必要", System.getenv("OSAKARUKAN_BUILD") != null)
        val controller = Robolectric.buildActivity(SettingsActivity::class.java).setup()
        settle()
        val wanted = Preferences("atok", learning = true, prediction = true)
        assertTrue(Protocol.answer(Engine.request(Protocol.set(wanted))!!).isSuccess)
        controller.recreate()
        settle()
        controller.recreate()
        settle()
        assertEquals(wanted, preferences())
    }
}
