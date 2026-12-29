package osakarukan.ime

import android.annotation.SuppressLint
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.text.TextPaint
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import osakarukan.ime.SoftKeys.Look
import osakarukan.ime.SoftKeys.Shift

/**
 * 画面キーボード。[press]に、[SoftKey.name]と、触れた場所の近くにあったほかの文字のキーを渡す。
 *
 * 指を離したときに打つ。離す前に次のキーに触れたら、前のキーを先に打つ。
 * ほかの文字も打てるキーは、長押しで選ぶものを出し、指を横に動かして選ぶ。
 */
@SuppressLint("ViewConstructor")
internal class SoftKeyboard(
    context: Context,
    private val style: CandidateStyle,
    private val press: (String, List<Near>) -> Unit,
) : ViewGroup(context) {
    private inner class KeyView(var key: SoftKey) : TextView(context) {
        /** キーの間も含めた、触れる範囲。 */
        var end = 0f
        var row = 0
    }

    private val main = Handler(Looper.getMainLooper())
    private var views = emptyList<KeyView>()
    private var rowCount = 0
    private var rowHeight = 0

    /** 押しているキーと、その指。 */
    private var active: KeyView? = null
    private var pointer = -1
    private var hasRepeated = false

    /** 長押しで出した、選べる文字。キーの上に重ねる。 */
    private var choices = emptyList<KeyView>()
    private var chosen: KeyView? = null

    /** 最後に触れた位置。 */
    private var touchX = 0f
    private var touchY = 0f
    private var shiftedAt = 0L

    var look = Look()
        set(new) {
            val value = new.copy(isResizing = new.isResizing && new.isConverting)
            if (field == value) return
            // 同じ場所が別のキーになるので、押している途中のキーは打たない
            if (field.page != value.page) release()
            field = value
            arrange()
        }

    private val repeat = object : Runnable {
        override fun run() {
            val key = active?.key ?: return
            hasRepeated = true
            press(key.name, emptyList())
            main.postDelayed(this, REPEAT)
        }
    }

    private val open = Runnable { active?.let(::open) }

    init {
        setBackgroundColor(style.keyboardColor)
        isMotionEventSplittingEnabled = false
        arrange()
    }

    /** 並びが変わっても、押している途中の指を見失わないように、できるだけ同じ部品を使う。 */
    private fun arrange() {
        val rows = SoftKeys.rows(look)
        val keys = rows.flatten()
        if (keys.size != views.size) {
            release()
            removeAllViews()
            views = keys.map(::KeyView)
            views.forEach(::addView)
        }
        var index = 0
        rows.forEachIndexed { row, items ->
            for (key in items) views[index++].also { it.row = row; fill(it, key) }
        }
        rowCount = rows.size
        // 次の描画を待つ間に触れられても、正しいキーを選べるようにする
        if (width > 0) place(width)
        requestLayout()
    }

    private fun fill(view: KeyView, key: SoftKey) {
        view.key = key
        view.text = key.label
        val isDivider = key.name == SoftKeys.SHIFT && look.isConverting
        view.contentDescription = if (isDivider) "文節の区切りを変える" else NAMES[key.name] ?: key.label
        view.gravity = Gravity.CENTER
        view.maxLines = 1
        view.ellipsize = TextUtils.TruncateAt.END
        view.setTextColor(style.textColor)
        val isLit = if (isDivider) look.isResizing else key.name == SoftKeys.SHIFT && look.shift != Shift.OFF
        view.background = style.key(isSpecial = !key.isCharacter && key.name != "Space", isLit)
        view.isEnabled = key.name != SoftKeys.MODE || look.isAllowed
        view.alpha = if (view.isEnabled) 1f else 0.4f
        // 指の操作は、この部品全体で受ける。読み上げの機能からは、キーを1つずつ押せる
        view.setOnClickListener { if (view.isEnabled) type(view.key, emptyList()) }
    }

    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        val limit = resources.displayMetrics.heightPixels * MAX_SCREEN / 100 / rowCount
        rowHeight = style.pixels(ROW).coerceAtMost(limit)
        // 横に長い画面では、キーが平たく、遠くなりすぎないようにする
        val width = MeasureSpec.getSize(widthSpec).coerceAtMost(style.pixels(MAX_WIDTH))
        setMeasuredDimension(width, rowHeight * rowCount)
        // 文字の大きさは、配置の前に決めておく
        place(width)
    }

    /**
     * 端末の文字の大きさに合わせる。キーに入りきらなければ、入る大きさにする。
     *
     * アプリが決めた長いボタン名は、小さくしすぎず、終わりを省く。
     */
    private fun fit(view: KeyView, width: Int, height: Int) {
        val size = if (view.key.isCharacter) 22f else 16f
        val wanted = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, size, resources.displayMetrics)
        val paint = TextPaint(view.paint).apply { textSize = wanted }
        val metrics = paint.fontMetrics
        val wide = paint.measureText(view.text.toString()).coerceAtLeast(1f)
        val narrowed = (width * FILLED / wide).coerceAtLeast(style.pixels(MIN_LETTER) / wanted)
        val scale = minOf(1f, height / (metrics.bottom - metrics.top), narrowed)
        if (scale > 0) view.setTextSize(TypedValue.COMPLEX_UNIT_PX, wanted * scale)
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) = place(right - left)

    private fun place(width: Int) {
        val gap = style.pixels(GAP)
        for ((row, items) in views.groupBy { it.row }) {
            val unit = width / items.sumOf { it.key.width.toDouble() }.toFloat()
            var x = 0f
            for (view in items) {
                val end = x + unit * view.key.width
                view.end = end
                val keyWidth = (end - x).toInt() - 2 * gap
                val height = rowHeight - 2 * gap
                fit(view, keyWidth, height)
                view.measure(
                    MeasureSpec.makeMeasureSpec(keyWidth.coerceAtLeast(0), MeasureSpec.EXACTLY),
                    MeasureSpec.makeMeasureSpec(height.coerceAtLeast(0), MeasureSpec.EXACTLY),
                )
                val y = row * rowHeight + gap
                view.layout(x.toInt() + gap, y, x.toInt() + gap + keyWidth, y + height)
                x = end
            }
        }
    }

    /** 触れた場所のキー。文字のキーどうしの境目だけは、[aimedX]で決める。 */
    private fun find(): KeyView? {
        val touched = find(touchX, touchY)
        if (touched?.key?.isCorrectable != true) return touched
        return find(aimedX(), touchY)?.takeIf { it.key.isCorrectable } ?: touched
    }

    /** 押すつもりだった横の位置。指は画面の端まで届ききらず、中央寄りに触れやすいので、外側へずらす。 */
    private fun aimedX(): Float {
        val fromCenter = touchX * 2 / width - 1
        return touchX + fromCenter * OUTWARD * width / KEYS_IN_ROW
    }

    private fun find(x: Float, y: Float): KeyView? {
        if (rowHeight == 0) return null
        val row = (y / rowHeight).toInt().coerceIn(0, rowCount - 1)
        val items = views.filter { it.row == row }
        return items.firstOrNull { x < it.end } ?: items.lastOrNull()
    }

    override fun onInterceptTouchEvent(event: MotionEvent) = true

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        val index = event.actionIndex
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                finish()
                aim(event, index)
                begin(find(), event.getPointerId(index))
            }
            MotionEvent.ACTION_MOVE -> move(event)
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP ->
                if (event.getPointerId(index) == pointer) finish()
            MotionEvent.ACTION_CANCEL -> release()
        }
        return true
    }

    private fun begin(view: KeyView?, id: Int) {
        if (view == null || !view.isEnabled) return
        active = view
        pointer = id
        hasRepeated = false
        view.isPressed = true
        if (view.key.repeats) main.postDelayed(repeat, REPEAT_AFTER)
        if (view.key.choices.isNotEmpty()) main.postDelayed(open, REPEAT_AFTER)
    }

    /** 指が隣のキーに動いたら、そのキーに移る。 */
    private fun move(event: MotionEvent) {
        val index = event.findPointerIndex(pointer)
        val now = active ?: return
        if (index < 0) return
        aim(event, index)
        if (choices.isNotEmpty()) return choose()
        val next = find()
        if (next === now || next == null || !next.isEnabled || hasRepeated) return
        val id = pointer
        release()
        begin(next, id)
    }

    /**
     * [view]の1つ上に、選べる文字を並べる。真ん中のものを指の上に置き、画面の端からはみ出さないようにする。
     *
     * 一番上の段では、候補の帯に重ねる。
     */
    private fun open(view: KeyView) {
        val size = maxOf(view.width, style.pixels(MIN_CHOICE))
        val whole = size * view.key.choices.size
        val first = view.key.choices.size / 2
        val left = ((view.left + view.right - size) / 2 - first * size).coerceIn(0, (width - whole).coerceAtLeast(0))
        val bottom = view.top - style.pixels(GAP)
        val height = view.height.coerceAtMost(top + bottom).coerceAtLeast(0)
        choices = view.key.choices.mapIndexed { index, key ->
            KeyView(key).also {
                fill(it, key)
                fit(it, size, height)
                it.measure(
                    MeasureSpec.makeMeasureSpec(size, MeasureSpec.EXACTLY),
                    MeasureSpec.makeMeasureSpec(height, MeasureSpec.EXACTLY),
                )
                it.layout(left + index * size, bottom - height, left + (index + 1) * size, bottom)
                overlay.add(it)
            }
        }
        light(choices[first])
    }

    /** 指の横の位置にある文字を選ぶ。左右に大きく外れたら、何も選ばない。 */
    private fun choose() {
        val size = choices.first().width
        val from = choices.first().left
        val index = Math.floorDiv((touchX - from).toInt(), size)
        light(if (index < -1 || index > choices.size) null else choices[index.coerceIn(choices.indices)])
    }

    private fun light(view: KeyView?) {
        if (chosen === view) return
        chosen = view
        for (item in choices) item.background = style.choice(item === view)
    }

    private fun aim(event: MotionEvent, index: Int) {
        touchX = event.getX(index)
        touchY = event.getY(index)
    }

    /**
     * 触れた場所の近くにある、[pressed]とは別の文字のキー。
     *
     * 指の位置は、押すつもりのキーの中心の周りにばらつくと考え、中心までの距離から費用を求める。
     */
    private fun near(pressed: SoftKey): List<Near> {
        if (!pressed.isCorrectable || rowHeight == 0) return emptyList()
        val keyWidth = width / KEYS_IN_ROW
        val aimed = aimedX()
        fun distance(view: View): Float {
            val x = (aimed - (view.left + view.right) / 2f) / keyWidth
            val y = (touchY - (view.top + view.bottom) / 2f) / rowHeight
            return x * x + y * y
        }
        val here = views.firstOrNull { it.key == pressed }?.let(::distance) ?: return emptyList()
        return views.filter { it.key.isCorrectable && it.key != pressed }.mapNotNull {
            val cost = PER_DISTANCE * (distance(it) - here).coerceAtLeast(0f)
            if (cost > MAX_COST) null else Near(it.key.name.single(), cost.toInt())
        }
    }

    private fun finish() {
        val key = active?.key
        val isDone = hasRepeated
        val (hasChoices, choice) = choices.isNotEmpty() to chosen?.key
        release()
        if (hasChoices) {
            choice?.let { type(it, emptyList()) }
        } else if (key != null && !isDone) {
            type(key, near(key))
        }
    }

    private fun release() {
        main.removeCallbacks(repeat)
        main.removeCallbacks(open)
        choices.forEach(overlay::remove)
        choices = emptyList()
        chosen = null
        active?.isPressed = false
        active = null
        pointer = -1
        hasRepeated = false
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        release()
    }

    private fun type(key: SoftKey, near: List<Near>) {
        when (key.name) {
            SoftKeys.SHIFT -> if (look.isConverting) look = look.copy(isResizing = !look.isResizing) else shift()
            SoftKeys.LETTERS, SoftKeys.SYMBOLS, SoftKeys.MORE ->
                look = look.copy(page = key.name, shift = Shift.OFF)
            else -> {
                press(key.name, near)
                if (key.isCharacter && look.shift == Shift.ONCE) look = look.copy(shift = Shift.OFF)
            }
        }
    }

    /** 1回で次の1文字だけ、続けて2回で押し続けた状態にする。 */
    private fun shift() {
        val now = android.os.SystemClock.uptimeMillis()
        val next = when (look.shift) {
            Shift.OFF -> Shift.ONCE
            Shift.ONCE -> if (now - shiftedAt < DOUBLE) Shift.LOCKED else Shift.OFF
            Shift.LOCKED -> Shift.OFF
        }
        shiftedAt = now
        look = look.copy(shift = next)
    }

    internal companion object {
        /** 1段の高さ（dp）と、画面の高さに占める割合の上限（%）。 */
        private const val ROW = 56
        private const val MAX_SCREEN = 40

        /** 横幅の上限（dp）。 */
        const val MAX_WIDTH = 960
        private const val GAP = 3

        /** 大きすぎる文字を縮めるときの、キーの幅に対する割合。 */
        private const val FILLED = 0.96f

        /** 幅に合わせて縮めるときの、文字の大きさの下限（dp）。 */
        private const val MIN_LETTER = 12

        /** 長押しで選ぶ文字の幅の下限（dp）。 */
        private const val MIN_CHOICE = 48
        private const val KEYS_IN_ROW = 10f

        /** 画面の端で、触れた位置を外側へずらす幅。キーの幅に対する割合。中央に近いほど小さくする。 */
        private const val OUTWARD = 0.2f

        /** 押し間違いの費用。変換エンジンの辞書と同じ尺度（-500・log 確率）。ばらつきは、キーの幅の0.35倍とみなす。 */
        private const val PER_DISTANCE = 2040f
        private const val MAX_COST = 3000f

        const val REPEAT_AFTER = 400L
        const val REPEAT = 50L
        const val DOUBLE = 400L

        /** 読み上げの機能に伝える名前。 */
        private val NAMES = mapOf(
            SoftKeys.SHIFT to "シフト",
            SoftKeys.MODE to "日本語入力の切り替え",
            SoftKeys.LETTERS to "英字",
            SoftKeys.SYMBOLS to "数字と記号",
            SoftKeys.MORE to "ほかの記号",
            "Backspace" to "1文字削除",
            "Left" to "左へ",
            "Right" to "右へ",
            SoftKeys.SHORTEN to "文節を短く",
            SoftKeys.LENGTHEN to "文節を長く",
        )
    }
}
