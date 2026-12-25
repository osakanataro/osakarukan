package osakarukan.ime

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.Configuration
import android.graphics.Color
import android.util.TypedValue
import android.view.Gravity
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView

/** 画面の下に横に並べる候補。 */
@SuppressLint("ViewConstructor")
internal class CandidateBar(context: Context, private val choose: (Int) -> Unit) :
    HorizontalScrollView(context) {

    private val row = LinearLayout(context)
    private val isDark = resources.configuration.uiMode and
        Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
    private val textColor = if (isDark) Color.WHITE else Color.rgb(0x20, 0x20, 0x20)
    private val noteColor = if (isDark) Color.LTGRAY else Color.DKGRAY
    private val selectedColor =
        if (isDark) Color.rgb(0x2B, 0x4C, 0x73) else Color.rgb(0xCF, 0xE3, 0xFA)

    init {
        setBackgroundColor(if (isDark) Color.rgb(0x26, 0x26, 0x26) else Color.rgb(0xF5, 0xF5, 0xF5))
        isHorizontalScrollBarEnabled = false
        row.gravity = Gravity.CENTER_VERTICAL
        addView(row)
    }

    fun show(screen: Screen) {
        row.removeAllViews()
        screen.candidates.forEachIndexed { index, item ->
            val isSelected = index == screen.selected
            // 予測は数字キーでは選べないので、番号を付けない
            val number = if (screen.selected != null) "${index + 1} " else ""
            val view = label(number + item.text + if (item.learned) " ★" else "", textColor)
            if (isSelected) view.setBackgroundColor(selectedColor)
            if (screen.selected != null) view.setOnClickListener { choose(index) }
            view.isSelected = isSelected
            row.addView(view)
        }
        if (screen.pages > 1) row.addView(label("${screen.page + 1}/${screen.pages}", noteColor))
        val selected = screen.selected?.let(row::getChildAt)
        post { scrollTo(((selected?.right ?: 0) - width).coerceAtLeast(0), 0) }
    }

    /** 高さを変えずに、中身だけを消す。 */
    fun clear() = showMode("")

    fun showMode(text: String) {
        row.removeAllViews()
        row.addView(label(text, noteColor))
        scrollTo(0, 0)
    }

    private fun label(text: String, color: Int) = TextView(context).apply {
        this.text = text
        setTextColor(color)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 18f)
        val density = resources.displayMetrics.density
        setPadding((12 * density).toInt(), (8 * density).toInt(), (12 * density).toInt(), (8 * density).toInt())
    }
}
