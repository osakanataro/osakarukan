package osakarukan.ime

import android.annotation.SuppressLint
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.ViewGroup
import android.widget.TextView
import osakarukan.ime.SoftKeys.Look
import osakarukan.ime.SoftKeys.Shift

/**
 * 画面キーボード。[press]に、[SoftKey.name]を渡す。
 *
 * 指を離したときに打つ。離す前に次のキーに触れたら、前のキーを先に打つ。
 */
@SuppressLint("ViewConstructor")
internal class SoftKeyboard(
    context: Context,
    private val style: CandidateStyle,
    private val press: (String) -> Unit,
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
    private var shiftedAt = 0L

    var look = Look()
        set(value) {
            if (field == value) return
            field = value
            arrange()
        }

    private val repeat = object : Runnable {
        override fun run() {
            val key = active?.key ?: return
            hasRepeated = true
            press(key.name)
            main.postDelayed(this, REPEAT)
        }
    }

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
        view.contentDescription = NAMES[key.name] ?: key.label
        view.gravity = Gravity.CENTER
        view.maxLines = 1
        view.ellipsize = TextUtils.TruncateAt.END
        view.setTextColor(style.textColor)
        view.setTextSize(TypedValue.COMPLEX_UNIT_SP, if (key.isCharacter) 22f else 16f)
        val isLit = key.name == SoftKeys.SHIFT && look.shift != Shift.OFF
        view.background = style.key(isSpecial = !key.isCharacter && key.name != "Space", isLit)
        view.isEnabled = key.name != SoftKeys.MODE || look.isAllowed
        view.alpha = if (view.isEnabled) 1f else 0.4f
        // 指の操作は、この部品全体で受ける。読み上げの機能からは、キーを1つずつ押せる
        view.setOnClickListener { if (view.isEnabled) type(view.key) }
    }

    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        val limit = resources.displayMetrics.heightPixels * MAX_SCREEN / 100 / rowCount
        rowHeight = style.pixels(ROW).coerceAtMost(limit)
        setMeasuredDimension(MeasureSpec.getSize(widthSpec), rowHeight * rowCount)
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
                begin(find(event.getX(index), event.getY(index)), event.getPointerId(index))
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
        view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
        if (view.key.repeats) main.postDelayed(repeat, REPEAT_AFTER)
    }

    /** 指が隣のキーに動いたら、そのキーに移る。 */
    private fun move(event: MotionEvent) {
        val index = event.findPointerIndex(pointer)
        val now = active ?: return
        if (index < 0) return
        val next = find(event.getX(index), event.getY(index))
        if (next === now || next == null || !next.isEnabled || hasRepeated) return
        val id = pointer
        release()
        begin(next, id)
    }

    private fun finish() {
        val key = active?.key
        val isDone = hasRepeated
        release()
        if (key != null && !isDone) type(key)
    }

    private fun release() {
        main.removeCallbacks(repeat)
        active?.isPressed = false
        active = null
        pointer = -1
        hasRepeated = false
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        release()
    }

    private fun type(key: SoftKey) {
        when (key.name) {
            SoftKeys.SHIFT -> shift()
            SoftKeys.LETTERS, SoftKeys.SYMBOLS, SoftKeys.MORE ->
                look = look.copy(page = key.name, shift = Shift.OFF)
            else -> {
                press(key.name)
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
        private const val GAP = 3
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
        )
    }
}
