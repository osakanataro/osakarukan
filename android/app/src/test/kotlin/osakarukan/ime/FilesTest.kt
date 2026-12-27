package osakarukan.ime

import android.app.Application
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], application = Application::class)
class FilesTest {
    /** 欠けたファイルに気づいて写し直し、そろっていれば写さない。 */
    @Test
    fun brokenCopiesAreReplaced() {
        assumeTrue("モデルと辞書が必要", System.getenv("OSAKARUKAN_BUILD") != null)
        val context = RuntimeEnvironment.getApplication()
        val folder = Files.install(context)
        val dictionary = File(folder, Files.DICTIONARY)
        val size = dictionary.length()
        assertTrue(size > 0)
        assertTrue(dictionary.setLastModified(1_000_000_000_000))
        assertEquals(folder, Files.install(context))
        assertEquals(1_000_000_000_000, dictionary.lastModified())

        dictionary.writeText("途中まで")
        assertEquals(folder, Files.install(context))
        assertEquals(size, dictionary.length())
        assertEquals(null, folder.parentFile!!.listFiles()!!.find { it.name == "data-copying" })
    }
}
