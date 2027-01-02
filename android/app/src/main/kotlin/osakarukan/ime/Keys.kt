package osakarukan.ime

import android.view.KeyEvent

/** 物理キーボードのキーを、変換エンジンに送る名前にする。 */
internal object Keys {
    private val special = mapOf(
        KeyEvent.KEYCODE_ZENKAKU_HANKAKU to "Zenkaku",
        KeyEvent.KEYCODE_HENKAN to "Henkan",
        KeyEvent.KEYCODE_MUHENKAN to "Muhenkan",
        KeyEvent.KEYCODE_KATAKANA_HIRAGANA to "Hiragana",
        KeyEvent.KEYCODE_EISU to "Eisu",
        KeyEvent.KEYCODE_SPACE to "Space",
        KeyEvent.KEYCODE_ENTER to "Enter",
        KeyEvent.KEYCODE_NUMPAD_ENTER to "Enter",
        KeyEvent.KEYCODE_ESCAPE to "Escape",
        KeyEvent.KEYCODE_DEL to "Backspace",
        KeyEvent.KEYCODE_FORWARD_DEL to "Delete",
        KeyEvent.KEYCODE_INSERT to "Insert",
        KeyEvent.KEYCODE_TAB to "Tab",
        KeyEvent.KEYCODE_DPAD_LEFT to "Left",
        KeyEvent.KEYCODE_DPAD_RIGHT to "Right",
        KeyEvent.KEYCODE_DPAD_UP to "Up",
        KeyEvent.KEYCODE_DPAD_DOWN to "Down",
        KeyEvent.KEYCODE_MOVE_HOME to "Home",
        KeyEvent.KEYCODE_MOVE_END to "End",
        KeyEvent.KEYCODE_PAGE_UP to "PageUp",
        KeyEvent.KEYCODE_PAGE_DOWN to "PageDown",
    )

    /** Googlebookで、ほかの言語やキーボードに切り替えるキー。 */
    /** 入力の仕方を切り替えるキーか。押し続けている間に、何度も切り替えない。 */
    fun isSwitch(name: String) =
        name.substringAfterLast('+') in setOf("Zenkaku", "Eisu", "Hiragana", "Muhenkan")

    /** 入力を終えるキーか。押し続けている間の続きを、アプリに渡さない。 */
    fun isFinal(name: String) = name.substringAfterLast('+') in setOf("Enter", "Escape", "Tab") || name == "Ctrl+m"

    fun isNextKeyboard(code: Int, meta: Int): Boolean {
        val both = KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON
        val others = KeyEvent.META_ALT_ON or KeyEvent.META_META_ON
        return code == KeyEvent.KEYCODE_SPACE && meta and (both or others) == both
    }

    /**
     * 変換エンジンが扱わないキーなら`null`。
     *
     * [character]は、`KeyEvent.META_SHIFT_ON`などの組み合わせで打つ文字を返す。なければ0。
     */
    fun name(code: Int, meta: Int, character: (Int) -> Int): String? {
        fun isOn(mask: Int) = meta and mask != 0
        if (isOn(KeyEvent.META_META_ON)) return null
        if (isOn(KeyEvent.META_ALT_ON)) {
            // 半角/全角キーのないキーボードでは、Windowsと同じ「Alt+`」で切り替える。
            // Androidが先に半角/全角キーに変えて、Altを押したまま届けることもある
            val isSwitch = code == KeyEvent.KEYCODE_GRAVE || code == KeyEvent.KEYCODE_ZENKAKU_HANKAKU
            return if (isSwitch) "Zenkaku" else null
        }
        val ctrl = isOn(KeyEvent.META_CTRL_ON)
        val shift = isOn(KeyEvent.META_SHIFT_ON)
        if (ctrl && code == KeyEvent.KEYCODE_SPACE) return if (shift) null else "Zenkaku"
        val prefix = if (ctrl) "Ctrl+" else ""
        val named = special[code] ?: function(code)
        if (named != null) {
            return if (named == "Zenkaku") named else prefix + (if (shift) "Shift+" else "") + named
        }
        // Shiftは文字に含まれる。Ctrlと一緒なら、文字ではなくキーとして扱う
        val kept = KeyEvent.META_CAPS_LOCK_ON or KeyEvent.META_NUM_LOCK_ON or
            (if (ctrl) 0 else KeyEvent.META_SHIFT_ON)
        val typed = character(meta and kept)
        // 負の値は、次の文字と合わさるアクセント記号
        if (typed <= ' '.code || !Character.isDefined(typed) || Character.isISOControl(typed)) {
            return null
        }
        return prefix + (if (ctrl && shift) "Shift+" else "") + String(Character.toChars(typed))
    }

    private fun function(code: Int): String? =
        if (code in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12) {
            "F${code - KeyEvent.KEYCODE_F1 + 1}"
        } else {
            null
        }
}
