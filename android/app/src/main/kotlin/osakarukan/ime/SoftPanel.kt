package osakarukan.ime

import android.annotation.SuppressLint
import android.content.Context
import android.view.WindowInsets
import android.widget.LinearLayout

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
        setBackgroundColor(style.keyboardColor)
        addView(bar, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
        addView(keyboard, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
        bar.showNote("")
    }

    fun show(screen: Screen) {
        if (screen.candidates.isEmpty()) bar.showNote("") else bar.show(screen)
        keyboard.look = keyboard.look.copy(isOn = screen.on, isComposing = screen.parts.isNotEmpty())
    }

    /** 画面の下端の、戻るボタンなどに重ならないようにする。 */
    override fun onApplyWindowInsets(insets: WindowInsets): WindowInsets {
        @Suppress("DEPRECATION")
        setPadding(0, 0, 0, insets.systemWindowInsetBottom)
        return super.onApplyWindowInsets(insets)
    }
}
