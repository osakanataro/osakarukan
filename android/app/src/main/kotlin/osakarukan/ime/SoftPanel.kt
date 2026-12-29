package osakarukan.ime

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Rect
import android.os.Build
import android.view.Gravity
import android.view.WindowInsets
import android.widget.LinearLayout

/** 画面の左右と下の端で、ボタンやカメラの穴に重なる幅。 */
internal fun edges(insets: WindowInsets): Rect {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        val sides = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
        return Rect(sides.left, 0, sides.right, sides.bottom)
    }
    val hole = insets.displayCutout
    @Suppress("DEPRECATION")
    return Rect(
        maxOf(insets.systemWindowInsetLeft, hole?.safeInsetLeft ?: 0),
        0,
        maxOf(insets.systemWindowInsetRight, hole?.safeInsetRight ?: 0),
        maxOf(insets.systemWindowInsetBottom, hole?.safeInsetBottom ?: 0),
    )
}

/** 画面キーボードと、その上の候補の帯。帯はいつも出しておき、アプリの画面が動かないようにする。 */
@SuppressLint("ViewConstructor")
internal class SoftPanel(
    context: Context,
    choose: (Int) -> Unit,
    press: (String, List<Near>) -> Unit,
) : LinearLayout(context) {
    private val style = CandidateStyle(context)
    private val bar = CandidateBar(context, style, choose)
    val keyboard = SoftKeyboard(context, style, press)

    init {
        orientation = VERTICAL
        // 一番上の段の長押しで選ぶ文字を、帯の上に重ねて出せるようにする
        clipChildren = false
        setBackgroundColor(style.keyboardColor)
        addView(bar, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
        val whole = LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT)
        addView(keyboard, whole.apply { gravity = Gravity.CENTER_HORIZONTAL })
        bar.showNote("")
    }

    fun show(screen: Screen) {
        showKeys(screen)
        val following = screen.following.map { Item(it, learned = false) }
        when {
            screen.candidates.isNotEmpty() -> bar.show(screen)
            screen.on && following.isNotEmpty() -> bar.show(screen.copy(candidates = following))
            else -> bar.showNote("")
        }
    }

    /** 候補の帯はそのままにして、キーだけを合わせる。 */
    fun showKeys(screen: Screen) {
        keyboard.look = keyboard.look.copy(
            isOn = screen.on,
            isComposing = screen.parts.isNotEmpty(),
            isConverting = screen.parts.any { it.focused },
        )
    }

    /** 横に長い画面では、候補もキーの真上にそろえる。 */
    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        val rest = MeasureSpec.getSize(widthSpec) - paddingLeft - paddingRight - style.pixels(SoftKeyboard.MAX_WIDTH)
        val side = (rest / 2).coerceAtLeast(0)
        if (bar.paddingLeft != side) bar.setPadding(side, 0, side, 0)
        super.onMeasure(widthSpec, heightSpec)
    }

    /**
     * 画面の端の、戻るボタンやカメラの穴に重ならないようにする。ボタンは、横向きでは左右に出ることがある。
     *
     * 物理キーボードを外した直後などは、配置の途中で知らせが届く。そのときの配置のやり直しは
     * 無視されて、一番下の段が隠れたままになるので、終わってからもう一度頼む。
     */
    override fun onApplyWindowInsets(insets: WindowInsets): WindowInsets {
        val edges = edges(insets)
        if (Rect(paddingLeft, 0, paddingRight, paddingBottom) != edges) {
            setPadding(edges.left, 0, edges.right, edges.bottom)
            post(::requestLayout)
        }
        return super.onApplyWindowInsets(insets)
    }
}
