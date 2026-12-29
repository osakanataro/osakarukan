package osakarukan.ime

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView

/** 候補の部品の作り方。横の帯と縦の一覧で共通。 */
internal class CandidateStyle(private val context: Context) {
    private val isDark = context.resources.configuration.uiMode and
        Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
    val textColor = if (isDark) Color.WHITE else Color.rgb(0x20, 0x20, 0x20)
    private val noteColor = if (isDark) Color.LTGRAY else Color.DKGRAY
    private val selectedColor =
        if (isDark) Color.rgb(0x2B, 0x4C, 0x73) else Color.rgb(0xCF, 0xE3, 0xFA)
    private val lineColor = if (isDark) Color.rgb(0x60, 0x60, 0x60) else Color.rgb(0xB0, 0xB0, 0xB0)
    val backColor = if (isDark) Color.rgb(0x26, 0x26, 0x26) else Color.rgb(0xF5, 0xF5, 0xF5)
    val keyboardColor = if (isDark) Color.rgb(0x18, 0x18, 0x18) else Color.rgb(0xE4, 0xE6, 0xEA)
    private val keyColor = if (isDark) Color.rgb(0x3C, 0x3C, 0x3C) else Color.WHITE
    private val specialColor =
        if (isDark) Color.rgb(0x2A, 0x2A, 0x2A) else Color.rgb(0xCB, 0xCF, 0xD6)

    fun pixels(size: Int): Int = (size * context.resources.displayMetrics.density).toInt()

    fun frame() = GradientDrawable().apply {
        setColor(backColor)
        setStroke(pixels(1), lineColor)
    }

    /** 画面キーボードのキーの背景。[isLit]は、Shiftが効いている印。 */
    fun key(isSpecial: Boolean, isLit: Boolean): Drawable {
        fun plate(color: Int) = GradientDrawable().apply {
            cornerRadius = pixels(6).toFloat()
            setColor(color)
        }
        val color = if (isLit) selectedColor else if (isSpecial) specialColor else keyColor
        return StateListDrawable().apply {
            addState(intArrayOf(android.R.attr.state_pressed), plate(selectedColor))
            addState(intArrayOf(), plate(color))
        }
    }

    /** 長押しで選ぶ文字の背景。下のキーと見分けられるように、枠を付ける。 */
    fun choice(isChosen: Boolean) = GradientDrawable().apply {
        setColor(if (isChosen) selectedColor else backColor)
        setStroke(pixels(1), lineColor)
    }

    fun note(text: String, space: Int): TextView = label(text, noteColor, space)

    /** 候補と、あればページ番号。 */
    fun items(screen: Screen, space: Int, choose: (Int) -> Unit): List<View> {
        val items = screen.candidates.mapIndexed { index, item ->
            // 予測は数字キーでは選べないので、番号を付けない
            val number = if (screen.selected != null) "${index + 1} " else ""
            label(number + item.text + if (item.learned) " ★" else "", textColor, space).apply {
                isSelected = index == screen.selected
                if (isSelected) setBackgroundColor(selectedColor)
                setOnClickListener { choose(index) }
            }
        }
        val page = if (screen.pages > 1) note("${screen.page + 1}/${screen.pages}", space) else null
        return items + listOfNotNull(page)
    }

    private fun label(text: String, color: Int, space: Int) = TextView(context).apply {
        this.text = text
        setTextColor(color)
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 18f)
        maxLines = 1
        ellipsize = TextUtils.TruncateAt.END
        setPadding(pixels(12), pixels(space), pixels(12), pixels(space))
    }
}

/**
 * 画面の下に横に並べる候補。
 *
 * 高さは、中身によらず一定にする。画面キーボードの高さが変わると、CPUが重いときに、
 * 直後のタッチが素通りして後ろのアプリに届き、キーボードが閉じる。
 */
@SuppressLint("ViewConstructor")
internal class CandidateBar(
    context: Context,
    private val style: CandidateStyle,
    private val choose: (Int) -> Unit,
) : HorizontalScrollView(context) {
    private val row = LinearLayout(context)

    /** 高さの見本。文字の高さは、文字の種類で違う。 */
    private val sample = style.note("漢あAg1", SPACE)

    init {
        setBackgroundColor(style.backColor)
        isHorizontalScrollBarEnabled = false
        row.gravity = Gravity.CENTER_VERTICAL
        addView(row, LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.MATCH_PARENT))
    }

    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        val free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED)
        sample.measure(free, free)
        super.onMeasure(widthSpec, MeasureSpec.makeMeasureSpec(sample.measuredHeight, MeasureSpec.EXACTLY))
    }

    fun show(screen: Screen) {
        row.removeAllViews()
        style.items(screen, SPACE, choose).forEach(row::addView)
        val selected = screen.selected?.let(row::getChildAt)
        post { scrollTo(((selected?.right ?: 0) - (width - paddingLeft - paddingRight)).coerceAtLeast(0), 0) }
    }

    fun showNote(text: String) {
        row.removeAllViews()
        row.addView(style.note(text, SPACE))
        scrollTo(0, 0)
    }

    private companion object {
        const val SPACE = 8
    }
}
