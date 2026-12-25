package osakarukan.ime

import android.app.Activity
import android.os.Bundle
import android.widget.ArrayAdapter
import android.widget.ListView

/** 含まれる部品、モデル、辞書の作者と条件。長いので、段落ごとに並べて必要な分だけ描く。 */
class LicensesActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val text = assets.open(FILE).bufferedReader().use { it.readText() }
        val rows = object : ArrayAdapter<String>(this, android.R.layout.simple_list_item_1, paragraphs(text)) {
            override fun isEnabled(position: Int) = false
        }
        setContentView(ListView(this).apply {
            id = LIST
            fitsSystemWindows = true
            dividerHeight = 0
            adapter = rows
        })
    }

    internal companion object {
        const val FILE = "licenses.txt"
        const val LIST = 1

        /** 空行で分ける。見出しの上下の線は除く。 */
        fun paragraphs(text: String) = text.split(Regex("\n\\s*\n"))
            .map { part -> part.lines().filterNot { it.matches(Regex("={10,}")) }.joinToString("\n").trim() }
            .filter { it.isNotEmpty() }
    }
}
