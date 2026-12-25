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
)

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

internal data class Preferences(val style: String, val learning: Boolean, val prediction: Boolean)

internal object Protocol {
    const val DISCARD = "\"Discard\""

    fun press(key: String): String = JSONObject().put("Press", key).toString()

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

    fun set(preferences: Preferences): String {
        val values = JSONObject()
            .put("style", preferences.style)
            .put("learning", preferences.learning)
            .put("prediction", preferences.prediction)
        return JSONObject().put("Manage", JSONObject().put("Set", values)).toString()
    }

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
        )
    }
}
