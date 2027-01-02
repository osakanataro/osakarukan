package osakarukan.ime

import android.app.Activity
import android.app.AlertDialog
import android.content.Context
import android.os.Bundle
import android.text.Editable
import android.text.TextWatcher
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.widget.ArrayAdapter
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.ScrollView
import android.widget.TextView
import java.text.DateFormat
import java.util.Date
import org.json.JSONObject

/** 探したり登録したりするために打った語を、学習させない。 */
private fun EditText.keepUnlearned() {
    imeOptions = imeOptions or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
}

/**
 * 一覧の上の部分。画面が低いときは、ここだけを動かせる。
 *
 * キーボードが出ていても、すべての欄とボタンに届き、一覧も少しは見えるようにする。
 */
private class Top(context: Context) : ScrollView(context) {
    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        val limit = MeasureSpec.getSize(heightSpec) * 2 / 3
        super.onMeasure(widthSpec, MeasureSpec.makeMeasureSpec(limit, MeasureSpec.AT_MOST))
    }
}

/** 検索できる一覧の画面。[T]は1行の内容。 */
abstract class ListActivity<T : Any> : Activity() {
    protected lateinit var message: TextView
    private lateinit var search: EditText
    private lateinit var rows: ArrayAdapter<T>

    protected abstract val searchHint: String
    protected abstract val help: String

    /** 検索の言葉から、一覧の依頼を作る。 */
    protected abstract fun request(query: String): String
    protected abstract fun parse(report: JSONObject): Page<T>
    protected abstract fun title(item: T): String
    protected abstract fun detail(item: T): String
    protected open fun choose(item: T) = Unit

    /** 一覧の上に加えるもの。 */
    protected open fun addControls(column: LinearLayout) = Unit

    /** 一覧のまとめ。なければ件数だけを出す。 */
    protected open fun summary(report: JSONObject): String? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val space = (16 * resources.displayMetrics.density).toInt()
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            fitsSystemWindows = true
        }
        val top = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(space, space, space, 0)
        }
        column.addView(Top(this).apply { addView(top) })
        top.addView(TextView(this).apply { text = help })
        addControls(top)
        search = EditText(this).apply {
            id = SEARCH
            hint = searchHint
            isSingleLine = true
            keepUnlearned()
        }
        top.addView(search)
        message = TextView(this).apply { id = MESSAGE }
        top.addView(message)

        rows = object : ArrayAdapter<T>(this, android.R.layout.simple_list_item_2, android.R.id.text1) {
            override fun getView(position: Int, old: View?, parent: ViewGroup): View {
                val view = super.getView(position, old, parent)
                val item = getItem(position) ?: return view
                view.findViewById<TextView>(android.R.id.text1).text = title(item)
                view.findViewById<TextView>(android.R.id.text2).text = detail(item)
                return view
            }
        }
        val list = ListView(this).apply {
            id = LIST
            adapter = rows
            setOnItemClickListener { _, _, position, _ -> rows.getItem(position)?.let(::choose) }
        }
        column.addView(list, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f))
        setContentView(column)

        search.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(text: CharSequence, start: Int, count: Int, after: Int) = Unit
            override fun onTextChanged(text: CharSequence, start: Int, before: Int, count: Int) = Unit
            override fun afterTextChanged(text: Editable) = reload()
        })
        Host.load(this) { state ->
            if (state == Host.State.READY) reload() else message.text = "変換エンジンを使えません"
        }
    }

    /** 一覧を読み直す。[done]があれば、件数の代わりに表示する。 */
    protected fun reload(done: String? = null) {
        val query = search.text.toString()
        Host.manage(request(query)) { result ->
            // 待っている間に検索の言葉が変わったら、次の返事を待つ
            if (isDestroyed || query != search.text.toString()) return@manage
            result.onFailure { message.text = it.message }
            result.onSuccess { report ->
                val page = parse(report)
                rows.clear()
                rows.addAll(page.items)
                message.text = done ?: listOfNotNull(summary(report), when {
                    page.total > page.items.size ->
                        "${page.total}件のうち${page.items.size}件を表示しています。検索で絞り込めます"
                    else -> "${page.total}件"
                }).joinToString("\n")
            }
        }
    }

    /** 変更を頼み、終わったら一覧を読み直す。 */
    protected fun change(request: String, done: (Boolean) -> String?) {
        Host.manage(request) { result ->
            if (isDestroyed) return@manage
            result.onFailure { message.text = it.message }
            result.onSuccess { reload(done(it.getBoolean("Changed"))) }
        }
    }

    protected fun clearSearch() = search.text.clear()

    protected fun confirm(question: String, action: String, run: () -> Unit) {
        AlertDialog.Builder(this)
            .setMessage(question)
            .setNegativeButton("やめる", null)
            .setPositiveButton(action) { _, _ -> run() }
            .show()
    }

    internal companion object {
        const val SEARCH = 1
        const val LIST = 2
        const val MESSAGE = 3
    }
}

/** 学習した語の一覧。1件ごとに、消さずに無効にできる。 */
class LearnedActivity : ListActivity<Learned>() {
    override val searchHint = "読みか表記で検索"
    override val help = "語を押すと、無効にするか、有効に戻せます。" +
        "無効にした語は、記録を残したまま、学習による候補に出なくなります。\n"

    override fun request(query: String) = Protocol.learned(query)
    override fun parse(report: JSONObject) = Protocol.learned(report)
    override fun title(item: Learned) =
        "${item.surface}（${item.reading}）" + if (item.disabled) "　無効" else ""

    override fun detail(item: Learned): String {
        val day = DateFormat.getDateInstance().format(Date(item.lastUsed * 1000))
        return "${item.count}回　最後に使った日 $day"
    }

    override fun choose(item: Learned) {
        val word = "「${item.surface}（${item.reading}）」"
        val question =
            if (item.disabled) "${word}を有効に戻しますか？" else "${word}を無効にしますか？ 記録は残ります。"
        confirm(question, if (item.disabled) "有効に戻す" else "無効にする") {
            change(Protocol.setDisabled(item, !item.disabled)) {
                if (item.disabled) "有効に戻しました" else "無効にしました"
            }
        }
    }
}

/** ユーザー辞書の一覧と登録。 */
class WordsActivity : ListActivity<Word>() {
    private lateinit var fields: List<EditText>

    override val searchHint = "読み、表記、メモで検索"
    override val help = "登録した語を押すと、削除できます。\n"

    override fun addControls(column: LinearLayout) {
        fields = listOf("読み", "表記", "メモ（なくてもよい）").mapIndexed { index, name ->
            EditText(this).apply {
                id = READING + index
                hint = name
                isSingleLine = true
                keepUnlearned()
            }
        }
        fields.forEach(column::addView)
        column.addView(android.widget.Button(this).apply {
            id = ADD
            text = "登録"
            setOnClickListener { add() }
        })
    }

    private fun add() {
        val (reading, surface, note) = fields.map { it.text.toString() }
        change(Protocol.addWord(Word(reading, surface, note))) { isNew ->
            if (isNew) {
                fields.forEach { it.text.clear() }
                fields.first().requestFocus()
                // 絞り込んだままだと、登録した語が一覧に出ないことがある
                clearSearch()
                "登録しました"
            } else {
                "同じ読みと表記の語が、すでに登録されています"
            }
        }
    }

    override fun request(query: String) = Protocol.words(query)
    override fun parse(report: JSONObject) = Protocol.words(report)
    override fun title(item: Word) = "${item.surface}（${item.reading}）"
    override fun detail(item: Word) = item.note

    override fun choose(item: Word) {
        confirm("「${title(item)}」をユーザー辞書から削除しますか？", "削除") {
            change(Protocol.removeWord(item)) { "削除しました" }
        }
    }

    internal companion object {
        const val READING = 10
        const val ADD = 13
    }
}

/** 打ち直しの記録。偏りを見るだけで、入力には使わない。 */
class RevisionsActivity : ListActivity<Revision>() {
    override val searchHint = "キーで絞り込み"
    override val help = "消してから打ち直して確定したキーの記録です。直前の1つのキーも含めて表示します。" +
        "くり返し同じように直したものに「修正の候補」と付けます。\n" +
        "今は記録するだけで、入力には使いません。学習した記録をすべて削除すると、一緒に消えます。\n"

    override fun request(query: String) = Protocol.revisions(query)
    override fun parse(report: JSONObject) = Protocol.revisions(report)
    override fun title(item: Revision) =
        "${item.typed} → ${item.meant}" + if (item.isLikely) "　修正の候補" else ""

    override fun detail(item: Revision): String {
        val day = DateFormat.getDateInstance().format(Date(item.lastUsed * 1000))
        return "${item.kind}　${item.count}回　最後の日 $day"
    }

    override fun summary(report: JSONObject): String {
        val kinds = Protocol.kinds(report)
        val all = kinds.sumOf { it.second }
        if (all == 0) return "まだ記録がありません"
        return "全部で${all}回：" + kinds.joinToString("、") { (name, count) -> "$name ${count}回（${count * 100 / all}%）" }
    }
}
