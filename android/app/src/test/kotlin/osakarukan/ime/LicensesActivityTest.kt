package osakarukan.ime

import android.widget.ListView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], application = android.app.Application::class)
class LicensesActivityTest {
    @Test
    fun everythingInTheAppIsListed() {
        val activity = Robolectric.buildActivity(LicensesActivity::class.java).setup().get()
        val rows = activity.findViewById<ListView>(LicensesActivity.LIST).adapter
        val text = List(rows.count) { rows.getItem(it).toString() }.joinToString("\n\n")
        val required = listOf(
            "Hitoshi Togasaki", "CC BY-SA 4.0", "国立国会図書館", "Nara Institute of Science and Technology",
            "karukan-engine", "llama.cpp", "Oniguruma", "SQLite", "libc++", "Kotlin", "JetBrains annotations", "Mozilla Foundation", "Jeffrey Quesnelle", "tokenizers", "Apache License",
        )
        assertEquals(emptyList<String>(), required.filterNot(text::contains))
        assertTrue("文字化け", '\uFFFD' !in text)
    }

    @Test
    fun rulesAroundTitlesAreRemoved() {
        val line = "=".repeat(64)
        assertEquals(listOf("前", "題\n二行目", "後"), LicensesActivity.paragraphs("前\n\n$line\n題\n二行目\n$line\n\n後\n"))
    }
}
