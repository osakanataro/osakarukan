package osakarukan.ime

import android.os.Looper
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.robolectric.Shadows.shadowOf

/** 裏の読み込みと、画面への反映が終わるまで待つ。 */
internal fun settle() {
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
