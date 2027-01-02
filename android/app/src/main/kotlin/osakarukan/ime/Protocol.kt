package osakarukan.ime

import org.json.JSONArray
import org.json.JSONObject

/** 変換エンジンとやり取りする形。Rustの`osakarukan-ipc`と合わせる。 */
internal data class Part(val text: String, val focused: Boolean)

internal data class Item(val text: String, val learned: Boolean)

internal data class Screen(
    val on: Boolean,
    val parts: List<Part>,
    /** 未確定の文字の中での、カーソルの位置（文字数）。 */
    val cursor: Int,
    val candidates: List<Item>,
    val selected: Int?,
    val page: Int,
    val pages: Int,
    /** 何も入力していないときの、次に来そうな語。 */
    val following: List<String> = emptyList(),
) {
    /** 変換も予測の選択もしていない、入力の途中。 */
    val isTyping get() = parts.isNotEmpty() && selected == null && parts.none { it.focused }
}

internal sealed interface Again {
    /** アプリの文字を調べて送る。 */
    data object Ask : Again

    /** アプリの文字を、未確定の文字に置き換える。 */
    data class Replace(val text: String, val before: Boolean) : Again
}

internal data class Reply(
    val consumed: Boolean,
    val commit: String,
    val screen: Screen,
    val again: Again?,
)

internal data class Preferences(
    val style: String,
    val learning: Boolean,
    val prediction: Boolean,
    /** 物理キーボードでも、隣のキーの打ち間違いを補う。 */
    val correction: Boolean = false,
    /** 候補のうち、学習した語に印を付ける。 */
    val marks: Boolean = false,
    /** 確定した後に、次に来そうな語を出す。 */
    val following: Boolean = false,
    /** 画面キーボードの「A」で打つ間も、英単語の候補を出す。 */
    val english: Boolean = true,
)

/** 追加した変換モデルの名前と、使っているもの。同梱のモデルなら`null`。 */
internal data class Models(
    /** 同梱のモデルの名前。 */
    val bundled: String,
    val names: List<String>,
    val current: String?,
    /** 選んだモデルを読めず、同梱のモデルで代わりをしている。 */
    val hasFailed: Boolean,
)

/** 一覧の先頭。[total]は、届かなかった分も含む件数。 */
data class Page<T>(val total: Int, val items: List<T>)

data class Learned(
    val reading: String,
    val surface: String,
    val count: Int,
    /** 1970年からの秒数。 */
    val lastUsed: Long,
    val disabled: Boolean,
)

data class Word(val reading: String, val surface: String, val note: String)

/** 打ち直しの記録。キーは、直前の1つを含む。 */
data class Revision(
    val typed: String,
    val meant: String,
    val kind: String,
    val count: Int,
    val lastUsed: Long,
    /** 直す候補になるか。 */
    val isLikely: Boolean,
)

internal object Protocol {
    const val DISCARD = "\"Discard\""

    /** 入力の途中の候補に、合間に済ませた変換を加える。 */
    const val SUGGEST = "\"Suggest\""

    /** 次に来そうな語の[index]番目を確定する。 */
    fun follow(index: Int): String = JSONObject().put("Follow", index).toString()

    /** 未確定の文字の中の、[position]文字目の後ろにカーソルを移す。 */
    fun place(position: Int): String = JSONObject().put("Place", position).toString()

    fun press(key: String): String = JSONObject().put("Press", key).toString()

    /** 画面キーボードのキー。 */
    fun touch(key: String, near: List<Near>): String {
        val others = JSONArray(near.map { JSONArray().put("${it.key}").put(it.cost) })
        return JSONObject().put("Touch", JSONObject().put("key", key).put("near", others)).toString()
    }

    fun reconvert(selected: String, before: String): String {
        val text = JSONObject().put("selected", selected).put("before", before)
        return JSONObject().put("Reconvert", text).toString()
    }

    fun reply(text: String): Reply {
        val json = JSONObject(text)
        val screen = json.getJSONObject("screen")
        val page = screen.getJSONArray("page")
        return Reply(
            consumed = json.getBoolean("consumed"),
            commit = json.getString("commit"),
            screen = Screen(
                on = screen.getBoolean("on"),
                parts = screen.getJSONArray("parts").map {
                    Part(it.getString("text"), it.getBoolean("focused"))
                },
                cursor = screen.getInt("cursor"),
                candidates = screen.getJSONArray("candidates").map {
                    Item(it.getString("text"), it.getBoolean("learned"))
                },
                selected = if (screen.isNull("selected")) null else screen.getInt("selected"),
                page = page.getInt(0),
                pages = page.getInt(1),
                following = screen.getJSONArray("following").let { List(it.length(), it::getString) },
            ),
            again = json.opt("again").let { again ->
                when (again) {
                    "Ask" -> Again.Ask
                    is JSONObject -> again.getJSONObject("Replace").let {
                        Again.Replace(it.getString("text"), it.getBoolean("before"))
                    }
                    else -> null
                }
            },
        )
    }

    private fun <T> JSONArray.map(make: (JSONObject) -> T): List<T> =
        List(length()) { make(getJSONObject(it)) }

    const val STATE = "{\"Manage\":\"State\"}"
    const val CLEAR_LEARNING = "{\"Manage\":\"ClearLearning\"}"

    fun export(skip: Int): String = manage("Export", JSONObject().put("skip", skip))

    fun export(report: JSONObject): Page<String> {
        val page = report.getJSONObject("Export")
        val lines = page.getJSONArray("items")
        return Page(page.getInt("total"), List(lines.length()) { lines.getString(it) })
    }

    /** 調整ファイルを使う。[text]が空なら外す。 */
    fun tune(text: String): String = manage("Tune", JSONObject().put("text", text))

    /** 使っている調整ファイルの、語と打ち間違いの件数。 */
    fun tuning(report: JSONObject): Pair<Int, Int>? =
        report.getJSONObject("State").optJSONArray("tuning")?.let { it.getInt(0) to it.getInt(1) }

    /** [model]を移して、使い始める。[tokenizer]は、一緒に選んだときだけ。 */
    fun addModel(name: String, model: String, tokenizer: String?): String = manage(
        "AddModel",
        JSONObject()
            .put("name", name)
            .put("model", model)
            .put("tokenizer", tokenizer ?: JSONObject.NULL)
            .put("moves", true),
    )

    /** 使う変換モデルを替える。`null`は同梱のモデル。 */
    fun useModel(name: String?): String =
        manage("UseModel", JSONObject().put("name", name ?: JSONObject.NULL))

    fun removeModel(name: String): String = manage("RemoveModel", JSONObject().put("name", name))

    fun models(report: JSONObject): Models = report.getJSONObject("State").let { state ->
        val names = state.getJSONArray("models")
        Models(
            state.getString("bundled"),
            List(names.length(), names::getString),
            if (state.isNull("model")) null else state.getString("model"),
            state.getBoolean("model_failed"),
        )
    }

    fun set(preferences: Preferences): String {
        val values = JSONObject()
            .put("style", preferences.style)
            .put("learning", preferences.learning)
            .put("prediction", preferences.prediction)
            .put("correction", preferences.correction)
            .put("marks", preferences.marks)
            .put("following", preferences.following)
            .put("english", preferences.english)
        return manage("Set", values)
    }

    private fun manage(name: String, value: JSONObject): String =
        JSONObject().put("Manage", JSONObject().put(name, value)).toString()

    fun learned(query: String): String = manage("Learned", JSONObject().put("query", query))

    fun learned(report: JSONObject): Page<Learned> = page(report.getJSONObject("Learned")) {
        Learned(
            reading = it.getString("reading"),
            surface = it.getString("surface"),
            count = it.getInt("count"),
            lastUsed = it.getLong("last_used"),
            disabled = it.getBoolean("disabled"),
        )
    }

    fun setDisabled(entry: Learned, disabled: Boolean): String = manage(
        "SetDisabled",
        JSONObject()
            .put("reading", entry.reading)
            .put("surface", entry.surface)
            .put("disabled", disabled),
    )

    fun words(query: String): String = manage("Words", JSONObject().put("query", query))

    fun words(report: JSONObject): Page<Word> = page(report.getJSONObject("Words")) {
        Word(it.getString("reading"), it.getString("surface"), it.getString("note"))
    }

    fun addWord(word: Word): String = manage(
        "AddWord",
        JSONObject()
            .put("reading", word.reading)
            .put("surface", word.surface)
            .put("note", word.note),
    )

    fun removeWord(word: Word): String = manage(
        "RemoveWord",
        JSONObject().put("reading", word.reading).put("surface", word.surface),
    )

    fun revisions(query: String): String = manage("Revisions", JSONObject().put("query", query))

    fun revisions(report: JSONObject): Page<Revision> = page(report.getJSONObject("Revisions").getJSONObject("page")) {
        Revision(
            typed = it.getString("typed"),
            meant = it.getString("meant"),
            kind = it.getString("kind"),
            count = it.getInt("count"),
            lastUsed = it.getLong("last_used"),
            isLikely = it.getBoolean("is_likely"),
        )
    }

    /** 種類ごとの回数。多い順。 */
    fun kinds(report: JSONObject): List<Pair<String, Int>> {
        val kinds = report.getJSONObject("Revisions").getJSONArray("kinds")
        return List(kinds.length()) { kinds.getJSONArray(it) }.map { it.getString(0) to it.getInt(1) }
    }

    private fun <T> page(json: JSONObject, make: (JSONObject) -> T): Page<T> =
        Page(json.getInt("total"), json.getJSONArray("items").map(make))

    /** 設定の依頼への返事。失敗なら、画面に出せる説明を持つ例外。 */
    fun answer(text: String): Result<JSONObject> {
        val json = JSONObject(text)
        val report = json.optJSONObject("Ok")
        return if (report != null) Result.success(report)
        else Result.failure(IllegalStateException(json.optString("Err")))
    }

    fun preferences(report: JSONObject): Preferences {
        val values = report.getJSONObject("State").getJSONObject("preferences")
        return Preferences(
            style = values.getString("style"),
            learning = values.getBoolean("learning"),
            prediction = values.getBoolean("prediction"),
            correction = values.getBoolean("correction"),
            marks = values.getBoolean("marks"),
            following = values.getBoolean("following"),
            english = values.getBoolean("english"),
        )
    }
}
