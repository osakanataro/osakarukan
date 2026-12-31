package osakarukan.ime

import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.net.Uri
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.Switch
import java.io.ByteArrayOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowAlertDialog
import org.robolectric.shadows.ShadowToast
import org.robolectric.util.ReflectionHelpers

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
        val wanted = Preferences("atok", learning = true, prediction = true, correction = true, marks = true, following = true, english = false)
        assertTrue(Protocol.answer(Engine.request(Protocol.set(wanted))!!).isSuccess)
        controller.recreate()
        settle()
        controller.recreate()
        settle()
        assertEquals(wanted, preferences())
    }

    @Test
    fun theVersionIsShown() {
        val activity = Robolectric.buildActivity(SettingsActivity::class.java).setup().get()
        val version = activity.packageManager.getPackageInfo(activity.packageName, 0).versionName!!
        assertTrue(version.matches(Regex("""\d+\.\d+\.\d+(-.+)?""")))
        val found = ArrayList<View>()
        activity.window.decorView.findViewsWithText(found, "バージョン $version", View.FIND_VIEWS_WITH_TEXT)
        assertEquals(1, found.size)
    }

    /** 保存できなかった変更は画面にも残さず、設定画面のない端末でも落ちない。 */
    @Test
    fun failuresAreShownAndUndone() {
        assumeTrue("PC用の変換エンジンが必要", System.getenv("OSAKARUKAN_BUILD") != null)
        val activity = Robolectric.buildActivity(SettingsActivity::class.java).setup().get()
        settle()
        val before = preferences()
        fun switch() = activity.button("予測変換") as Switch
        ReflectionHelpers.setField(Host, "state", Host.State.FAILED)
        switch().performClick()
        repeat(5) {
            Thread.sleep(50)
            shadowOf(Looper.getMainLooper()).idle()
        }
        assertEquals(before.prediction, switch().isChecked)
        assertEquals("変換エンジンを使えません", ShadowToast.getTextOfLatestToast())
        ReflectionHelpers.setField(Host, "state", Host.State.READY)
        assertEquals(before, preferences())

        shadowOf(activity.application).checkActivities(true)
        activity.press("1. ")
        assertTrue(ShadowToast.getTextOfLatestToast().startsWith("この端末では"))
    }

    private fun SettingsActivity.press(name: String) {
        val button = button(name)
        assertTrue(button.isEnabled)
        button.performClick()
    }

    private fun SettingsActivity.button(name: String): Button {
        fun find(view: View): Button? = when (view) {
            is Button -> view.takeIf { it.text.startsWith(name) }
            is ViewGroup -> List(view.childCount, view::getChildAt).firstNotNullOfOrNull(::find)
            else -> null
        }
        return find(window.decorView)!!
    }

    private fun confirm() {
        ShadowAlertDialog.getLatestAlertDialog().getButton(AlertDialog.BUTTON_POSITIVE).performClick()
        settle()
    }

    /** 開いた画面で[file]を選んだことにする。 */
    private fun SettingsActivity.answer(action: String, file: Uri) {
        val request = shadowOf(this).nextStartedActivityForResult
        assertEquals(action, request.intent.action)
        shadowOf(this).receiveResult(request.intent, Activity.RESULT_OK, Intent().setData(file))
        settle()
    }

    private fun report() = Protocol.answer(Engine.request(Protocol.STATE)!!).getOrThrow()

    @Test
    fun modelsCanBeAddedSwitchedAndRemoved() {
        assumeTrue("PC用の変換エンジンが必要", System.getenv("OSAKARUKAN_BUILD") != null)
        val activity = Robolectric.buildActivity(SettingsActivity::class.java).setup().get()
        settle()
        val files = shadowOf(activity.contentResolver)
        fun models() = Protocol.models(report())
        fun waitUntil(what: String, isDone: () -> Boolean) {
            val end = System.currentTimeMillis() + 20_000
            while (!isDone()) {
                assertTrue(what, System.currentTimeMillis() < end)
                Thread.sleep(50)
                shadowOf(Looper.getMainLooper()).idle()
            }
        }
        fun choose(name: String, bytes: ByteArray, answer: String) {
            val source = Uri.parse("content://test/$name")
            files.registerInputStream(source, bytes.inputStream())
            ShadowToast.reset()
            activity.press("変換モデルを追加する")
            activity.answer(Intent.ACTION_OPEN_DOCUMENT, source)
            waitUntil(answer) { ShadowToast.getTextOfLatestToast()?.contains(answer) == true }
            waitUntil("操作できない") { activity.button("変換モデルを追加する").isEnabled }
        }
        val bytes = activity.assets.open(Files.MODEL).use { it.readBytes() }
        choose("mine.gguf", bytes, "切り替えました")
        assertEquals(Models("jinen-v2-xsmall-Q5_K_M", listOf("mine"), "mine", false), models())
        assertEquals(0, Files.incoming(activity).listFiles().orEmpty().size)
        // 使えないファイルでは、今のモデルを使い続ける
        choose("wrong.gguf", "text".toByteArray(), "ではありません")
        choose("wrong.txt", "text".toByteArray(), "1つ選んで")
        assertEquals(Models("jinen-v2-xsmall-Q5_K_M", listOf("mine"), "mine", false), models())

        activity.press("変換モデルを切り替える")
        val list = ShadowAlertDialog.getLatestAlertDialog().listView
        list.performItemClick(null, 0, 0)
        waitUntil("切り替わらない") { activity.button("変換モデルを切り替える").isEnabled && models().current == null }
        assertTrue(!activity.button("使っている変換モデル").isEnabled)
        activity.press("変換モデルを切り替える")
        ShadowAlertDialog.getLatestAlertDialog().listView.performItemClick(null, 1, 1)
        waitUntil("切り替わらない") { activity.button("使っている変換モデル").isEnabled }
        activity.press("使っている変換モデル")
        confirm()
        waitUntil("消えない") { models().names.isEmpty() }
    }

    /** URLを見せて、「開く」を押したときだけブラウザーに渡す。 */
    @Test
    fun theSmallModelIsDownloadedByTheBrowser() {
        val activity = Robolectric.buildActivity(SettingsActivity::class.java).setup().get()
        settle()
        activity.press("smallモデルをダウンロードする")
        assertEquals(null, shadowOf(activity).nextStartedActivity)
        confirm()
        val request = shadowOf(activity).nextStartedActivity
        assertEquals(Intent.ACTION_VIEW, request.action)
        assertTrue(request.dataString!!.endsWith("/jinen-v2-small-Q5_K_M.gguf"))
    }

    @Test
    fun recordsAreWrittenAndTuningIsRead() {
        assumeTrue("PC用の変換エンジンが必要", System.getenv("OSAKARUKAN_BUILD") != null)
        val activity = Robolectric.buildActivity(SettingsActivity::class.java).setup().get()
        settle()
        Engine.request(Protocol.CLEAR_LEARNING)
        val files = shadowOf(activity.contentResolver)

        val written = ByteArrayOutputStream()
        val target = Uri.parse("content://test/records")
        files.registerOutputStream(target, written)
        activity.press("学習と打ち直し")
        confirm()
        activity.answer(Intent.ACTION_CREATE_DOCUMENT, target)
        assertTrue(written.toString("UTF-8").startsWith("# osakarukan-records 1\r\n"))

        fun choose(text: String) {
            val source = Uri.parse("content://test/tuning")
            files.registerInputStream(source, text.byteInputStream())
            activity.press("調整ファイルを読み込む")
            activity.answer(Intent.ACTION_OPEN_DOCUMENT, source)
        }
        choose("# osakarukan-tuning 1\nword\tきかい\t喜界\nslip\tk\to\ti\n")
        assertEquals(1 to 1, Protocol.tuning(report()))
        // 使えないファイルでは、前のものを残す
        choose("きかい\t喜界\n")
        assertEquals(1 to 1, Protocol.tuning(report()))
        activity.press("調整ファイルを外す")
        confirm()
        assertEquals(null, Protocol.tuning(report()))
    }
}
