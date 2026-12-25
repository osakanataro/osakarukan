package osakarukan.ime

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Point
import android.view.View
import android.view.ViewGroup

/** 入力中の文字の近くに、縦に並べる候補。高さが足りないときは、列を分ける。 */
@SuppressLint("ViewConstructor")
internal class CandidateList(
    context: Context,
    private val style: CandidateStyle,
    private val choose: (Int) -> Unit,
) : ViewGroup(context) {
    private val line = style.pixels(1)

    /** 候補1つ分の大きさ。どの候補も同じにする。 */
    private var cellWidth = 0
    private var cellHeight = 0
    private var columns = 1

    init {
        background = style.frame()
        elevation = style.pixels(4).toFloat()
    }

    fun show(screen: Screen) = fill(style.items(screen, SPACE, choose))

    fun showNote(text: String) = fill(listOf(style.note(text, SPACE)))

    private fun fill(items: List<View>) {
        removeAllViews()
        items.forEach(::addView)
    }

    private fun rows(columns: Int) = (childCount + columns - 1) / columns

    /** [columns]列に分けたときの大きさ。先に`measure`を呼んでおく。 */
    fun size(columns: Int) =
        Point(columns * cellWidth + 2 * line, rows(columns) * cellHeight + 2 * line)

    fun layout(place: Point, columns: Int) {
        this.columns = columns
        val size = size(columns)
        layout(place.x, place.y, place.x + size.x, place.y + size.y)
    }

    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        val limit = MeasureSpec.makeMeasureSpec(MeasureSpec.getSize(widthSpec) - 2 * line, MeasureSpec.AT_MOST)
        val free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED)
        val items = List(childCount, ::getChildAt)
        items.forEach { it.measure(limit, free) }
        cellWidth = items.maxOfOrNull { it.measuredWidth } ?: 0
        cellHeight = items.maxOfOrNull { it.measuredHeight } ?: 0
        // 選んだ候補の色を、行の端まで付ける
        val width = MeasureSpec.makeMeasureSpec(cellWidth, MeasureSpec.EXACTLY)
        val height = MeasureSpec.makeMeasureSpec(cellHeight, MeasureSpec.EXACTLY)
        items.forEach { it.measure(width, height) }
        size(1).let { setMeasuredDimension(it.x, it.y) }
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        val rows = rows(columns)
        for (index in 0 until childCount) {
            val x = line + index / rows * cellWidth
            val y = line + index % rows * cellHeight
            getChildAt(index).layout(x, y, x + cellWidth, y + cellHeight)
        }
    }

    private companion object {
        const val SPACE = 5
    }
}
