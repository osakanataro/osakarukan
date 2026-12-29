package osakarukan.ime

/**
 * 画面キーボードのキー。
 *
 * [name]は、変換エンジンに送る名前か、[SoftKeys]にある画面キーボードだけの操作。
 */
internal data class SoftKey(
    val name: String,
    val label: String,
    val width: Float = 1f,
    /** 長押しで選べるほかの文字。真ん中のものが、はじめに選ばれている。 */
    val choices: List<SoftKey> = emptyList(),
) {
    /** 押し続けると繰り返す。 */
    val repeats: Boolean get() = name in REPEATED

    /** 文字を打つキー。 */
    val isCharacter: Boolean get() = name.codePointCount(0, name.length) == 1

    /** 隣のキーと押し間違えたときに、直した語を探すキー。大文字は英単語なので除く。 */
    val isCorrectable: Boolean get() = name == "-" || name.length == 1 && name[0] in 'a'..'z'

    private companion object {
        val REPEATED = setOf("Backspace", "Left", "Right")
    }
}

/** 触れた場所の近くにあったキーと、それを押すつもりだったと考えるときの費用。 */
internal data class Near(val key: Char, val cost: Int)

/** 英字配列（QWERTY）の画面キーボードの並び。 */
internal object SoftKeys {
    const val SHIFT = "@shift"
    const val LETTERS = "@letters"
    const val SYMBOLS = "@symbols"
    const val MORE = "@more"

    /** 日本語入力のオンとオフ。 */
    const val MODE = "@mode"

    /** 選んでいる文節を、短くするか長くする。 */
    const val SHORTEN = "Shift+Left"
    const val LENGTHEN = "Shift+Right"

    /** 日本語の「。」の長押しで選ぶもの。 */
    private val MARKS = listOf(SoftKey("!", "！"), SoftKey(",", "、"), SoftKey("?", "？"))

    enum class Shift { OFF, ONCE, LOCKED }

    /** 並びを決めるもの。 */
    data class Look(
        val page: String = LETTERS,
        val shift: Shift = Shift.OFF,
        val isOn: Boolean = false,
        /** 日本語を入力できる欄か。 */
        val isAllowed: Boolean = true,
        /** 未確定の文字がある。 */
        val isComposing: Boolean = false,
        /** 変換して、文節を選んでいる。この間は、Shiftの場所を、文節の区切りを変えるキーにする。 */
        val isConverting: Boolean = false,
        /** 矢印のキーで、選んでいる文節の長さを変える。 */
        val isResizing: Boolean = false,
        /** 未確定の文字がないときの、Enterの働き。 */
        val action: String = "改行",
    )

    fun rows(look: Look): List<List<SoftKey>> = when (look.page) {
        SYMBOLS -> listOf(
            characters("1234567890"),
            characters("@#&_():;\"'"),
            sides(SoftKey(MORE, "他"), "!?/*+=%"),
        )
        MORE -> listOf(
            characters("~`|\\^{}[]$"),
            characters("<>¥「」・…〜※々"),
            sides(SoftKey(SYMBOLS, "123"), "→←↑↓○×△"),
        )
        else -> listOf(
            letters("qwertyuiop", look).zip(characters("1234567890")) { key, digit -> key.copy(choices = listOf(digit)) },
            letters("asdfghjkl", look) + SoftKey("-", if (look.isOn) "ー" else "-"),
            sides(SoftKey(SHIFT, shift(look)), "zxcvbnm", look),
        )
    } + listOf(bottom(look))

    private fun shift(look: Look) = when {
        look.isConverting -> "区切"
        look.shift == Shift.LOCKED -> "⇪"
        else -> "⇧"
    }

    private fun characters(text: String) = text.map { SoftKey("$it", "$it") }

    private fun letters(text: String, look: Look) =
        characters(if (look.shift == Shift.OFF) text else text.uppercase())

    private fun sides(first: SoftKey, middle: String, look: Look = Look()) =
        listOf(first.copy(width = 1.5f)) + letters(middle, look) + SoftKey("Backspace", "⌫", 1.5f)

    private fun bottom(look: Look) = listOf(
        if (look.page == LETTERS) SoftKey(SYMBOLS, "123", 1.3f) else SoftKey(LETTERS, "ABC", 1.3f),
        SoftKey(MODE, if (look.isOn) "あ" else "A", 1.2f),
        SoftKey(",", if (look.isOn) "、" else ","),
        SoftKey("Space", if (look.isOn && look.isComposing) "変換" else "空白", 2.5f),
        if (look.isOn) SoftKey(".", "。", choices = MARKS) else SoftKey(".", "."),
        if (look.isResizing) SoftKey(SHORTEN, "短", 0.9f) else SoftKey("Left", "◀", 0.9f),
        if (look.isResizing) SoftKey(LENGTHEN, "長", 0.9f) else SoftKey("Right", "▶", 0.9f),
        SoftKey("Enter", if (look.isComposing) "確定" else look.action, 1.5f),
    )
}
