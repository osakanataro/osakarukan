package osakarukan.ime

import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.os.Bundle
import android.provider.Settings
import android.view.View
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.CompoundButton
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.RadioButton
import android.widget.RadioGroup
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView
import org.json.JSONObject

/** 使い始めるための案内と、基本の設定。 */
class SettingsActivity : Activity() {
    private lateinit var message: TextView
    private lateinit var styles: RadioGroup
    private lateinit var learning: Switch
    private lateinit var prediction: Switch
    private lateinit var correction: Switch
    private lateinit var marks: Switch
    private lateinit var clear: Button

    /**
     * 画面に設定を写している間は、変更とみなさない。
     *
     * 最初の設定が届くまでも同じ。画面が作り直されると、Androidが前の選択を先に戻すので、
     * そこで保存すると、まだ写していない設定を消してしまう。
     */
    private var isShowing = true

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            val space = (20 * resources.displayMetrics.density).toInt()
            setPadding(space, space, space, space)
        }
        fun <T : View> add(view: T): T = view.also(column::addView)
        fun note(text: String) = add(TextView(this).apply { this.text = text })
        fun button(text: String, action: () -> Unit) = add(Button(this).apply {
            this.text = text
            setOnClickListener { action() }
        })

        message = note("変換エンジンを読み込んでいます")
        note("\n使い始めるには、1と2の順に押してください。")
        button("1. osakarukanを有効にする") {
            startActivity(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS))
        }
        button("2. osakarukanに切り替える") {
            getSystemService(InputMethodManager::class.java).showInputMethodPicker()
        }
        add(EditText(this).apply { hint = "ここで試せます。物理キーボードでは、半角/全角、Ctrl+Space、Alt+` で切り替え" })

        note("物理キーボードは、日本語配列として扱います。記号が刻印と違うときは、配列を選んでください。")
        button("物理キーボードの配列を選ぶ") {
            startActivity(Intent(Settings.ACTION_HARD_KEYBOARD_SETTINGS))
        }

        note("\nキー割り当て")
        styles = add(RadioGroup(this))
        STYLES.forEachIndexed { index, (_, name) ->
            styles.addView(RadioButton(this).apply {
                id = index + 1
                text = name
            })
        }
        prediction = add(Switch(this).apply { text = "予測変換を使う" })
        correction = add(Switch(this).apply { text = "物理キーボードで、隣のキーの打ち間違いを補う" })
        note("1文字だけ隣のキーを打ったとみて、正しい語も候補に加えます。画面キーボードでは、いつも補います。")
        learning = add(Switch(this).apply { text = "学習を使う" })
        note("オフの間は、記録も利用もしません。今までの記録は残り、オンに戻すとまた使えます。")
        marks = add(Switch(this).apply { text = "候補のうち、学習した語に★を付ける" })
        button("学習した語の一覧") { startActivity(Intent(this, LearnedActivity::class.java)) }
        button("ユーザー辞書") { startActivity(Intent(this, WordsActivity::class.java)) }
        button("打ち直しの記録") { startActivity(Intent(this, RevisionsActivity::class.java)) }
        clear = button("学習した記録をすべて削除...", ::confirmClear)
        button("ライセンス") { startActivity(Intent(this, LicensesActivity::class.java)) }

        styles.setOnCheckedChangeListener { _, _ -> change() }
        val changed = CompoundButton.OnCheckedChangeListener { _, _ -> change() }
        prediction.setOnCheckedChangeListener(changed)
        correction.setOnCheckedChangeListener(changed)
        learning.setOnCheckedChangeListener(changed)
        marks.setOnCheckedChangeListener(changed)
        enable(false)

        setContentView(ScrollView(this).apply {
            fitsSystemWindows = true
            addView(column)
        })
        Host.load(this) { state ->
            when (state) {
                Host.State.READY -> Host.manage(Protocol.STATE, ::show)
                Host.State.UNSUPPORTED -> message.text = "この端末のCPUには対応していません"
                else -> message.text = "変換エンジンを読み込めません"
            }
        }
    }

    private fun enable(isEnabled: Boolean) {
        val controls = List(styles.childCount, styles::getChildAt) +
            listOf(prediction, correction, learning, marks, clear)
        controls.forEach { it.isEnabled = isEnabled }
    }

    private fun show(result: Result<JSONObject>) {
        result.onFailure { message.text = it.message }
        result.onSuccess { report ->
            val preferences = Protocol.preferences(report)
            isShowing = true
            styles.check(STYLES.indexOfFirst { it.first == preferences.style } + 1)
            prediction.isChecked = preferences.prediction
            correction.isChecked = preferences.correction
            learning.isChecked = preferences.learning
            marks.isChecked = preferences.marks
            isShowing = false
            enable(true)
            val works = report.getJSONObject("State").getBoolean("learning_works")
            message.text = if (works) "使えます" else "学習データを読めないため、学習は止まっています"
        }
    }

    private fun change() {
        if (isShowing) return
        val style = STYLES.getOrNull(styles.checkedRadioButtonId - 1)?.first ?: return
        val preferences = Preferences(
            style,
            learning.isChecked,
            prediction.isChecked,
            correction.isChecked,
            marks.isChecked,
        )
        Host.manage(Protocol.set(preferences), ::show)
    }

    private fun confirmClear() {
        AlertDialog.Builder(this)
            .setMessage("学習した記録と打ち直しの記録を、無効にした印も含めてすべて削除します。" +
                "元に戻せません。ユーザー辞書は消えません。")
            .setNegativeButton("やめる", null)
            .setPositiveButton("すべて削除") { _, _ ->
                Host.manage(Protocol.CLEAR_LEARNING) { result ->
                    message.text = result.fold({ "学習した記録をすべて削除しました" }, { it.message })
                }
            }
            .show()
    }

    private companion object {
        val STYLES = listOf(
            "ms-ime" to "MS-IME風",
            "atok" to "ATOK風",
            "google" to "Google日本語入力風",
        )
    }
}
