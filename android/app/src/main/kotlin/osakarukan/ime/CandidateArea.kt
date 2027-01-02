package osakarukan.ime

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Point
import android.graphics.Rect
import android.graphics.RectF
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.inputmethod.CursorAnchorInfo

/**
 * 候補を置く、画面いっぱいの透明な場所。
 *
 * 入力中の文字の位置が分かれば、その近くに一覧を出す。分からないときや、収まらないときは、
 * 下端に横の帯を出す。
 */
@SuppressLint("ViewConstructor")
internal class CandidateArea(context: Context, choose: (Int) -> Unit) : ViewGroup(context) {
    private val style = CandidateStyle(context)
    private val bar = CandidateBar(context, style, choose)
    private val list = CandidateList(context, style, choose)

    /** 未確定の文字の先頭から、候補を出す文字までの長さ。 */
    private var offset = 0
    private var isEmpty = true
    private var isFloating = false
    private val origin = IntArray(2)

    /** 画面の端の、ボタンやタスクバー、カメラの穴に重なる幅。 */
    private var edges = Rect()

    /** 画面全体を使える。`false`なら、下端の帯だけを出す。 */
    var isFull = true
        set(value) {
            if (field != value) requestLayout()
            field = value
        }

    /** アプリが知らせた文字の位置。 */
    var anchor: CursorAnchorInfo? = null
        set(value) {
            field = value
            if (!isEmpty) requestLayout()
        }

    /** 触れる部分。何も出していなければ空。 */
    val touchable: Rect
        get() = when {
            !isFloating -> bounds(bar)
            isEmpty -> Rect()
            else -> bounds(list)
        }

    /** アプリに空けてもらう部分の上端。空けなくてよければ、この場所の下端。配置が済むまでも同じ。 */
    val contentTop: Int get() = if (isFloating || bar.height == 0) height else bar.top

    init {
        addView(bar)
        addView(list)
        clear()
    }

    fun show(screen: Screen) {
        offset = screen.parts.takeWhile { !it.focused }.sumOf { it.text.length }
        // どの文節も選んでいない（入力中の予測など）
        if (screen.parts.none { it.focused }) offset = 0
        bar.show(screen)
        list.show(screen)
        fill(false)
    }

    fun showMode(text: String) {
        offset = 0
        bar.showNote(text)
        list.showNote(text)
        fill(false)
    }

    /** 帯は高さを変えずに中身だけを消し、一覧は隠す。 */
    fun clear() {
        bar.showNote("")
        fill(true)
    }

    private fun fill(empty: Boolean) {
        isEmpty = empty
        requestLayout()
    }

    /** 候補を置ける下端。帯だけのときは、この場所がもうボタンの上にある。 */
    private fun floor(height: Int) = if (isFull) (height - edges.bottom).coerceAtLeast(0) else height

    private fun bounds(view: View) = Rect(view.left, view.top, view.right, view.bottom)

    override fun onApplyWindowInsets(insets: WindowInsets): WindowInsets {
        val new = edges(insets)
        if (edges != new) {
            edges = new
            bar.setPadding(new.left, 0, new.right, 0)
            post(::requestLayout)
        }
        return super.onApplyWindowInsets(insets)
    }

    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        val width = MeasureSpec.getSize(widthSpec)
        val height = when (MeasureSpec.getMode(heightSpec)) {
            MeasureSpec.UNSPECIFIED -> resources.displayMetrics.heightPixels
            else -> MeasureSpec.getSize(heightSpec)
        }
        val free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED)
        bar.measure(MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY), free)
        val inside = (width - edges.left - edges.right).coerceAtLeast(0)
        list.measure(MeasureSpec.makeMeasureSpec(inside, MeasureSpec.AT_MOST), free)
        setMeasuredDimension(width, if (isFull) height else bar.measuredHeight.coerceAtMost(height))
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        val width = right - left
        val height = bottom - top
        // 空の間は、前の出し方を保つ。帯が出たり消えたりして、アプリの画面が動くのを防ぐ
        val isPlaced = !isEmpty && isFull && placeList(width, height)
        if (!isEmpty || !isFull) isFloating = isPlaced
        if (!isPlaced) list.layout(0, 0, 0, 0)
        if (isFloating) {
            bar.layout(0, 0, 0, 0)
        } else {
            bar.layout(0, floor(height) - bar.measuredHeight, width, floor(height))
        }
    }

    /** 文字の近くに一覧を置く。縦に収まらなければ列を分ける。置けなければ`false`。 */
    private fun placeList(width: Int, height: Int): Boolean {
        val line = anchor?.let { line(it, offset) } ?: return false
        getLocationOnScreen(origin)
        line.offset(-origin[0].toFloat() - edges.left, -origin[1].toFloat())
        val inside = width - edges.left - edges.right
        for (columns in 1..MAX_COLUMNS) {
            val size = list.size(columns)
            val place = place(line, size.x, size.y, inside, floor(height), style.pixels(GAP)) ?: continue
            place.offset(edges.left, 0)
            list.layout(place, columns)
            return true
        }
        return false
    }

    internal companion object {
        private const val GAP = 2
        private const val MAX_COLUMNS = 3

        /**
         * 未確定の文字のうち[offset]番目の、画面での位置。分からなければ`null`。
         *
         * 知らせは文字を入れた後に遅れて届く。未確定の文字の先頭は打ち進めても動かないので、
         * 1つ前の知らせでも位置は合う。
         */
        fun line(info: CursorAnchorInfo, offset: Int): RectF? {
            val start = info.composingTextStart
            val bounds = if (start < 0) null else {
                info.getCharacterBounds(start + offset) ?: info.getCharacterBounds(start)
            }
            val line = bounds ?: run {
                val flags = info.insertionMarkerFlags
                if (flags and CursorAnchorInfo.FLAG_HAS_VISIBLE_REGION == 0) return null
                val x = info.insertionMarkerHorizontal
                RectF(x, info.insertionMarkerTop, x, info.insertionMarkerBottom)
            }
            if (listOf(line.left, line.top, line.bottom).any { it.isNaN() }) return null
            return RectF(line).also { info.matrix.mapRect(it) }
        }

        /** 文字の下、入らなければ上に置く。どちらにも入らなければ`null`。 */
        fun place(line: RectF, width: Int, height: Int, areaWidth: Int, areaHeight: Int, gap: Int): Point? {
            if (line.bottom <= 0 || line.top >= areaHeight || width > areaWidth) return null
            val x = line.left.toInt().coerceIn(0, areaWidth - width)
            val below = line.bottom.toInt() + gap
            val above = line.top.toInt() - gap - height
            return when {
                below + height <= areaHeight -> Point(x, below)
                above >= 0 -> Point(x, above)
                else -> null
            }
        }
    }
}
