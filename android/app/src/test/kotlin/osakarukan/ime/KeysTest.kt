package osakarukan.ime

import android.text.InputType
import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class KeysTest {
    private fun name(code: Int, meta: Int = 0): String? = Keys.name(code, meta) { state ->
        when (code) {
            KeyEvent.KEYCODE_A -> if (state and KeyEvent.META_SHIFT_ON != 0) 'A'.code else 'a'.code
            KeyEvent.KEYCODE_GRAVE -> '`'.code
            KeyEvent.KEYCODE_APOSTROPHE -> Int.MIN_VALUE or 0x301
            else -> 0
        }
    }

    @Test
    fun keysHaveTheNamesTheEngineKnows() {
        assertEquals("a", name(KeyEvent.KEYCODE_A))
        assertEquals("A", name(KeyEvent.KEYCODE_A, KeyEvent.META_SHIFT_ON))
        assertEquals("Ctrl+a", name(KeyEvent.KEYCODE_A, KeyEvent.META_CTRL_ON))
        val both = KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON
        assertEquals("Ctrl+Shift+a", name(KeyEvent.KEYCODE_A, both))
        assertEquals("Shift+Left", name(KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.META_SHIFT_ON))
        assertEquals("Backspace", name(KeyEvent.KEYCODE_DEL))
        assertEquals("F10", name(KeyEvent.KEYCODE_F10))
    }

    @Test
    fun japaneseKeysAndTheirSubstitute() {
        assertEquals("Zenkaku", name(KeyEvent.KEYCODE_ZENKAKU_HANKAKU))
        assertEquals("Zenkaku", name(KeyEvent.KEYCODE_GRAVE, KeyEvent.META_ALT_ON))
        assertEquals("Zenkaku", name(KeyEvent.KEYCODE_ZENKAKU_HANKAKU, KeyEvent.META_ALT_ON))
        assertEquals("Shift+Henkan", name(KeyEvent.KEYCODE_HENKAN, KeyEvent.META_SHIFT_ON))
    }

    @Test
    fun ctrlSpaceSwitchesKeyboardsWithoutJapaneseKeys() {
        assertEquals("Zenkaku", name(KeyEvent.KEYCODE_SPACE, KeyEvent.META_CTRL_ON))
        val both = KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON
        assertNull(name(KeyEvent.KEYCODE_SPACE, both))
        assertTrue(Keys.isNextKeyboard(KeyEvent.KEYCODE_SPACE, both or KeyEvent.META_CTRL_LEFT_ON))
        assertFalse(Keys.isNextKeyboard(KeyEvent.KEYCODE_SPACE, both or KeyEvent.META_ALT_ON))
        assertFalse(Keys.isNextKeyboard(KeyEvent.KEYCODE_SPACE, KeyEvent.META_CTRL_ON))
        assertNull(name(KeyEvent.KEYCODE_SPACE, KeyEvent.META_META_ON))
    }

    @Test
    fun keysForTheSystemAreLeftAlone() {
        assertNull(name(KeyEvent.KEYCODE_A, KeyEvent.META_ALT_ON))
        assertNull(name(KeyEvent.KEYCODE_A, KeyEvent.META_META_ON))
        assertNull(name(KeyEvent.KEYCODE_BACK))
        assertNull(name(KeyEvent.KEYCODE_VOLUME_UP))
        assertNull(name(KeyEvent.KEYCODE_APOSTROPHE))
    }

    @Test
    fun passwordsAndNumbersAreNotConverted() {
        val text = InputType.TYPE_CLASS_TEXT
        assertTrue(ImeService.isJapaneseField(text or InputType.TYPE_TEXT_FLAG_MULTI_LINE))
        assertFalse(ImeService.isJapaneseField(text or InputType.TYPE_TEXT_VARIATION_PASSWORD))
        assertFalse(ImeService.isJapaneseField(text or InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD))
        assertFalse(ImeService.isJapaneseField(InputType.TYPE_CLASS_NUMBER))
        assertFalse(ImeService.isJapaneseField(InputType.TYPE_NULL))
    }

    @Test
    fun everyCoreNeedsTheInstruction() {
        val fast = "Features\t: fp asimd asimddp"
        assertTrue(Cpu.hasDotProduct("$fast\n$fast"))
        assertFalse(Cpu.hasDotProduct("$fast\nFeatures\t: fp asimd"))
        assertFalse(Cpu.hasDotProduct("processor: 0"))
    }
}
