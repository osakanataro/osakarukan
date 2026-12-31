package osakarukan.ime

import android.app.Activity
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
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
import android.widget.Toast
import java.io.File
import java.io.InputStream
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.concurrent.thread
import org.json.JSONObject

/** 使い始めるための案内と、基本の設定。 */
class SettingsActivity : Activity() {
    private lateinit var message: TextView
    private lateinit var styles: RadioGroup
    private lateinit var learning: Switch
    private lateinit var prediction: Switch
    private lateinit var english: Switch
    private lateinit var following: Switch
    private lateinit var correction: Switch
    private lateinit var marks: Switch
    private lateinit var clear: Button
    private lateinit var export: Button
    private lateinit var tune: Button
    private lateinit var untune: Button
    private lateinit var tuned: TextView
    private lateinit var model: TextView
    private lateinit var addModel: Button
    private lateinit var useModel: Button
    private lateinit var removeModel: Button
    private val bundled get() = "${models.bundled}（同梱）"
    private var models = Models("", emptyList(), null, false)

    /**
     * 画面に設定を写している間は、変更とみなさない。
     *
     * 最初の設定が届くまでも同じ。画面が作り直されると、Androidが前の選択を先に戻すので、
     * そこで保存すると、まだ写していない設定を消してしまう。
     */
    private var isShowing = true

    /** 最後に確かめた設定。 */
    private var saved: Preferences? = null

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
        note("バージョン ${packageManager.getPackageInfo(packageName, 0).versionName}")
        note("\n使い始めるには、1と2の順に押してください。")
        button("1. osakarukanを有効にする") {
            launch(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS))
        }
        button("2. osakarukanに切り替える") {
            getSystemService(InputMethodManager::class.java).showInputMethodPicker()
        }
        add(EditText(this).apply { hint = "ここで試せます。物理キーボードでは、半角/全角、Ctrl+Space、Alt+` で切り替え" })

        note("物理キーボードは、日本語配列として扱います。記号が刻印と違うときは、配列を選んでください。")
        button("物理キーボードの配列を選ぶ") {
            launch(Intent(Settings.ACTION_HARD_KEYBOARD_SETTINGS))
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
        english = add(Switch(this).apply { text = "画面キーボードの「A」でも、英単語の候補を出す" })
        note("打つたびに絞り込む検索が動かないときは、オフにしてください。英字がすぐに入ります。「予測変換を使う」がオフの間は、候補を出しません。")
        correction = add(Switch(this).apply { text = "物理キーボードで、隣のキーの打ち間違いを補う" })
        note("1文字だけ隣のキーを打ったとみて、正しい語も候補に加えます。画面キーボードでは、いつも補います。")
        learning = add(Switch(this).apply { text = "学習を使う" })
        note("オフの間は、記録も利用もしません。今までの記録は残り、オンに戻すとまた使えます。")
        following = add(Switch(this).apply { text = "画面キーボードで、確定した後に次の語の候補を出す" })
        note("続けて確定した語の組を、端末の中に覚えます。同じ組を2回使うと、候補に出ます。学習がオフの間は、記録も利用もしません。")
        marks = add(Switch(this).apply { text = "候補のうち、学習した語に★を付ける" })
        button("学習した語の一覧") { startActivity(Intent(this, LearnedActivity::class.java)) }
        button("ユーザー辞書") { startActivity(Intent(this, WordsActivity::class.java)) }
        button("打ち直しの記録") { startActivity(Intent(this, RevisionsActivity::class.java)) }
        clear = button("学習した記録をすべて削除...", ::confirmClear)
        export = button("学習と打ち直しの記録を書き出す...", ::confirmExport)
        note("\n調整ファイルは、先に出す語と、しやすい打ち間違いを書いたファイルです。")
        tuned = note("")
        tune = button("調整ファイルを読み込む...") {
            choose(Intent(Intent.ACTION_OPEN_DOCUMENT).setType("text/*"), TUNE)
        }
        untune = button("調整ファイルを外す...") {
            ask("調整ファイルを外して、使う前の状態に戻しますか？ 学習した記録は変わりません。", "外す") {
                useTuning("", "調整ファイルを外しました")
            }
        }
        note("\n変換モデルは、漢字に変換するためのデータです。jinenのモデル（.gguf）を追加して、切り替えられます。大きいモデルは、変換が遅くなります。\n信頼できる配布元のファイルだけを追加してください。細工されたファイルを読み込むと、害を受けるおそれがあります。")
        model = note("")
        useModel = button("変換モデルを切り替える...", ::chooseModel)
        addModel = button("変換モデルを追加する...") {
            val open = Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*")
            // 組のtokenizer.jsonも、一緒に選べるようにする
            choose(open.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true), MODEL)
        }
        button("smallモデルをダウンロードする...") {
            ask(
                "変換モデル「jinen-v2-small」（約81MB）を、ブラウザーでダウンロードしますか？ 同梱のモデルより大きく、変換は遅くなります。\n\n" +
                    "$SMALL\n\nダウンロードしたファイルを「変換モデルを追加する...」で選ぶと、使えます。",
                "開く",
            ) {
                // ダウンロードはブラウザーに任せる。osakarukanは通信しない
                runCatching { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(SMALL))) }
                    .onFailure { say("ブラウザーを開けませんでした") }
            }
        }
        removeModel = button("使っている変換モデルを削除する...") {
            models.current?.let { name ->
                ask("変換モデル「$name」を削除して、${bundled}に戻しますか？", "削除") {
                    changeModel(Protocol.removeModel(name), "変換モデルを削除しました")
                }
            }
        }
        button("ライセンス") { startActivity(Intent(this, LicensesActivity::class.java)) }

        styles.setOnCheckedChangeListener { _, _ -> change() }
        val changed = CompoundButton.OnCheckedChangeListener { _, _ -> change() }
        prediction.setOnCheckedChangeListener(changed)
        english.setOnCheckedChangeListener(changed)
        correction.setOnCheckedChangeListener(changed)
        learning.setOnCheckedChangeListener(changed)
        marks.setOnCheckedChangeListener(changed)
        following.setOnCheckedChangeListener(changed)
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

    /** 操作の結果を知らせる。[message]は上の端にあり、下まで送っていると見えない。 */
    private fun say(text: String?) {
        message.text = text
        Toast.makeText(this, text, Toast.LENGTH_LONG).show()
    }

    /** Androidの設定画面を開く。その画面がない端末もある。 */
    private fun launch(intent: Intent) {
        try {
            startActivity(intent)
        } catch (_: ActivityNotFoundException) {
            say("この端末では、設定画面を開けません。Androidの設定から開いてください")
        }
    }

    private fun enable(isEnabled: Boolean) {
        val controls = List(styles.childCount, styles::getChildAt) +
            listOf(prediction, english, correction, learning, marks, following, clear, export, tune, addModel)
        controls.forEach { it.isEnabled = isEnabled }
        if (!isEnabled) listOf(untune, useModel, removeModel).forEach { it.isEnabled = false }
    }

    private fun fill(preferences: Preferences) {
        isShowing = true
        styles.check(STYLES.indexOfFirst { it.first == preferences.style } + 1)
        prediction.isChecked = preferences.prediction
        english.isChecked = preferences.english
        correction.isChecked = preferences.correction
        learning.isChecked = preferences.learning
        marks.isChecked = preferences.marks
        following.isChecked = preferences.following
        isShowing = false
    }

    private fun show(result: Result<JSONObject>) {
        result.onFailure {
            say(it.message)
            // 変えられなかったときは、画面を前の状態に戻す
            saved?.let(::fill)
        }
        result.onSuccess { report ->
            fill(Protocol.preferences(report).also { saved = it })
            enable(true)
            val tuning = Protocol.tuning(report)
            untune.isEnabled = tuning != null
            tuned.text = tuning?.let { (words, slips) -> "使用中：語${words}件、打ち間違い${slips}件" }
                ?: "調整ファイルは使っていません"
            models = Protocol.models(report)
            model.text = "使用中：${models.current ?: bundled}"
            useModel.isEnabled = models.names.isNotEmpty()
            removeModel.isEnabled = models.current != null
            val works = report.getJSONObject("State").getBoolean("learning_works")
            message.text = when {
                !works -> "学習データを読めないため、学習は止まっています"
                models.hasFailed -> "選んだ変換モデルを読めないため、${bundled}を使っています"
                else -> "使えます"
            }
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
            following.isChecked,
            english.isChecked,
        )
        Host.manage(Protocol.set(preferences), ::show)
    }

    private fun ask(question: String, action: String, run: () -> Unit) {
        AlertDialog.Builder(this)
            .setMessage(question)
            .setNegativeButton("やめる", null)
            .setPositiveButton(action) { _, _ -> run() }
            .show()
    }

    private fun confirmClear() = ask(
        "学習した記録、続けて使った語の記録、打ち直しの記録を、無効にした印も含めてすべて削除します。" +
            "元に戻せません。ユーザー辞書は消えません。",
        "すべて削除",
    ) {
        Host.manage(Protocol.CLEAR_LEARNING) { result ->
            say(result.fold({ "学習した記録をすべて削除しました" }, { it.message }))
        }
    }

    private fun confirmExport() = ask(
        "学習した語と打ち直しの記録を、1つのファイルに書き出します。" +
            "ファイルは暗号化されず、誰でも読めます。人名など、入力した語が含まれます。" +
            "ユーザー辞書は含みません。",
        "保存先を選ぶ",
    ) {
        val day = SimpleDateFormat("yyyyMMdd", Locale.ROOT).format(Date())
        val device = Build.MODEL.replace(Regex("[^A-Za-z0-9]+"), "-").trim('-')
        val name = "osakarukan-records-$device-$day.txt"
        val create = Intent(Intent.ACTION_CREATE_DOCUMENT).setType("text/plain")
        choose(create.putExtra(Intent.EXTRA_TITLE, name), EXPORT)
    }

    /** ファイルを選ぶ画面を開く。 */
    private fun choose(intent: Intent, code: Int) {
        try {
            startActivityForResult(intent.addCategory(Intent.CATEGORY_OPENABLE), code)
        } catch (_: ActivityNotFoundException) {
            say("ファイルを選ぶ画面を開けません")
        }
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(code: Int, result: Int, data: Intent?) {
        super.onActivityResult(code, result, data)
        if (data == null || result != RESULT_OK) return
        if (code == MODEL) {
            val several = data.clipData?.let { clip -> List(clip.itemCount) { clip.getItemAt(it).uri } }
            return addModel(several ?: listOfNotNull(data.data))
        }
        val file = data.data ?: return
        if (code == EXPORT) write(file) else read(file)
    }

    /** 記録を続きから読み、すべてそろったら[file]に書く。 */
    private fun write(file: Uri, lines: List<String> = emptyList()) {
        Host.manage(Protocol.export(lines.size)) { result ->
            result.onFailure { say(it.message) }
            result.onSuccess { report ->
                val page = Protocol.export(report)
                val all = lines + page.items
                if (page.items.isNotEmpty() && all.size < page.total) return@onSuccess write(file, all)
                val text = all.joinToString("\r\n", postfix = "\r\n")
                val isWritten = runCatching {
                    contentResolver.openOutputStream(file, "wt")!!.use { it.write(text.toByteArray()) }
                }.isSuccess
                say(if (isWritten) "記録を書き出しました" else "ファイルに書き込めません")
            }
        }
    }

    private fun read(file: Uri) {
        val text = runCatching {
            contentResolver.openInputStream(file)!!.use { it.readNBytesUpTo(MAX_TUNING + 1) }
        }.getOrNull()
        if (text == null || text.isEmpty() || text.size > MAX_TUNING) {
            say("調整ファイルを読めません")
        } else {
            useTuning(text.decodeToString(), "調整ファイルを読み込みました")
        }
    }

    private fun InputStream.readNBytesUpTo(limit: Int): ByteArray {
        val bytes = ByteArray(limit)
        var size = 0
        while (size < limit) {
            val count = read(bytes, size, limit - size)
            if (count < 0) break
            size += count
        }
        return bytes.copyOf(size)
    }

    private fun chooseModel() {
        val names = listOf(null) + models.names
        AlertDialog.Builder(this)
            .setTitle("変換モデル")
            .setSingleChoiceItems(
                names.map { it ?: bundled }.toTypedArray(),
                names.indexOf(models.current),
            ) { dialog, index ->
                dialog.dismiss()
                changeModel(Protocol.useModel(names[index]), "変換モデルを切り替えました")
            }
            .setNegativeButton("やめる", null)
            .show()
    }

    /** 変換モデルについての依頼を送る。大きいモデルは、読み込みに時間がかかる。 */
    private fun changeModel(request: String, done: String) {
        enable(false)
        message.text = "変換モデルを読み込んでいます"
        Host.changeModel(request) { result ->
            show(result)
            enableAgain(result.isFailure)
            if (result.isSuccess) say(done)
        }
    }

    /** 失敗したときに、前の状態で操作できるように戻す。 */
    private fun enableAgain(isFailure: Boolean) {
        if (!isFailure || saved == null) return
        Host.manage(Protocol.STATE) { result ->
            val reason = message.text
            show(result)
            message.text = reason
        }
    }

    /** 選んだファイルの名前と大きさ。分からなければ、大きさは0。 */
    private fun describe(file: Uri): Pair<String, Long> {
        val columns = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        val found = runCatching {
            contentResolver.query(file, columns, null, null, null)?.use {
                if (it.moveToFirst()) it.getString(0) to it.getLong(1) else null
            }
        }.getOrNull()
        return found ?: (file.lastPathSegment.orEmpty().substringAfterLast('/') to 0L)
    }

    /** 変換エンジンはファイルを直接読むので、アプリ専用の領域に写してから渡す。 */
    private fun addModel(files: List<Uri>) {
        val named = files.map { it to describe(it) }
        fun find(end: String) = named.filter { (_, about) -> about.first.endsWith(end, ignoreCase = true) }
        val (source, about) = find(".gguf").singleOrNull()
            ?: return say("変換モデル（.gguf）のファイルを1つ選んでください")
        val tokenizer = find(".json").firstOrNull()?.first
        val context = applicationContext
        if (!Files.hasRoom(context, about.second)) return say("空き容量が足りません")
        enable(false)
        message.text = "変換モデルを写しています"
        thread {
            val folder = Files.incoming(context)
            fun copy(from: Uri, name: String): String {
                val to = File(folder, name)
                contentResolver.openInputStream(from)!!.use { input ->
                    to.outputStream().use { input.copyTo(it) }
                }
                return to.path
            }
            val request = runCatching {
                folder.deleteRecursively()
                folder.mkdirs()
                val name = about.first.dropLast(".gguf".length)
                Protocol.addModel(name, copy(source, "model"), tokenizer?.let { copy(it, "tokenizer") })
            }
            runOnUiThread {
                request.onFailure {
                    folder.deleteRecursively()
                    say("変換モデルのファイルを写せません")
                    enableAgain(true)
                }
                request.onSuccess { changeModel(it, "変換モデルを追加し、切り替えました") }
            }
        }
    }

    private fun useTuning(text: String, done: String) {
        Host.manage(Protocol.tune(text)) { result ->
            show(result)
            if (result.isSuccess) say(done)
        }
    }

    internal companion object {
        const val EXPORT = 1
        const val TUNE = 2
        const val MODEL = 3

        /** 追加できる、大きいモデルのファイル。 */
        const val SMALL =
            "https://huggingface.co/togatogah/jinen-v2-small.gguf/resolve/main/jinen-v2-small-Q5_K_M.gguf"

        /** 読み込む調整ファイルの大きさの上限。変換エンジンでも確かめる。 */
        private const val MAX_TUNING = 400_000

        private val STYLES = listOf(
            "ms-ime" to "MS-IME風",
            "atok" to "ATOK風",
            "google" to "Google日本語入力風",
        )
    }
}
