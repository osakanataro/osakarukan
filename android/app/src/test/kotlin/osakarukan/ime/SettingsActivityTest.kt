package osakarukan.ime

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], application = android.app.Application::class)
class SettingsActivityTest {
    private fun preferences(): Preferences =
        Protocol.preferences(Protocol.answer(Engine.request(Protocol.STATE)!!).getOrThrow())

    @Test
    fun recreatingTheScreenKeepsTheSettings() {
        assumeTrue("PC用の変換エンジンが必要", System.getenv("OSAKARUKAN_BUILD") != null)
        val controller = Robolectric.buildActivity(SettingsActivity::class.java).setup()
        settle()
        val wanted = Preferences("atok", learning = true, prediction = true, correction = true, marks = true)
        assertTrue(Protocol.answer(Engine.request(Protocol.set(wanted))!!).isSuccess)
        controller.recreate()
        settle()
        controller.recreate()
        settle()
        assertEquals(wanted, preferences())
    }
}
