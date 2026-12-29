package osakarukan.ime

import android.graphics.Color
import android.text.SpannableString
import android.text.Spanned
import android.text.style.BackgroundColorSpan
import android.text.style.UnderlineSpan
import android.view.inputmethod.ExtractedTextRequest
import android.view.inputmethod.InputConnection

/** キーを変換エンジンに送り、返ってきた文字をアプリに入れる。 */
internal class Composer(
    private val request: (String) -> String?,
    private val connection: () -> InputConnection?,
    private val show: (Screen) -> Unit,
) {
    /** アプリに未確定の文字がある。 */
    var isComposing = false
        private set

    /** 最後に確定した文字。カーソルがその直後にあるかを調べる。 */
    private var last = ""

    /**
     * キーを処理したら`true`。`false`なら、キーをアプリに渡す。
     *
     * 画面キーボードのキーなら、[near]に近くのキーを渡す。オフの間も、英単語の続きを出せる。
     */
    fun press(key: String, near: List<Near>? = null): Boolean {
        val connection = connection() ?: return false
        var reply = send(if (near == null) Protocol.press(key) else Protocol.touch(key, near)) ?: return false
        if (reply.again == Again.Ask) {
            reply = reconvert(connection) ?: return false
        }
        return apply(connection, reply) && reply.consumed
    }

    /** 次に来そうな語の[index]番目を入れる。 */
    fun follow(index: Int) {
        val connection = connection() ?: return
        send(Protocol.follow(index))?.let { apply(connection, it) }
    }

    /** 入力の途中の候補に、合間に済ませた変換を加えたもの。 */
    fun suggest(): Screen? = send(Protocol.SUGGEST)?.screen

    /** 入力先が変わったとき。未確定の文字を次の入力先に持ち込まない。 */
    fun reset() {
        isComposing = false
        last = ""
        discard()
    }

    /** 利用者が、未確定の文字の外にカーソルを移したとき。見えている文字はそのまま残す。 */
    fun selectionChanged(start: Int, end: Int, composingStart: Int, composingEnd: Int) {
        // 前のキーについての通知が遅れて届くことがあるので、範囲が分からないときは何もしない
        val isOutside = composingStart >= 0 && (start < composingStart || end > composingEnd)
        if (isOutside) finish()
        if (!isComposing && last.isNotEmpty() && hasMoved(start, end)) reset()
    }

    /** カーソルが、最後に確定した文字の直後ではない。調べられないアプリでは`false`。 */
    private fun hasMoved(start: Int, end: Int): Boolean {
        if (start != end) return true
        val before = connection()?.getTextBeforeCursor(last.length, 0) ?: return false
        return before.toString() != last
    }

    /** 未確定の文字があれば、見えているとおりに確定する。 */
    fun finish() {
        if (isComposing) {
            connection()?.finishComposingText()
            reset()
        }
    }

    private fun send(message: String): Reply? {
        val reply = request(message)?.let(Protocol::reply)
        if (reply == null) lost()
        return reply
    }

    /** 変換エンジンを使えなくなった。見えている文字はアプリに残す。 */
    private fun lost() {
        if (isComposing) connection()?.finishComposingText()
        isComposing = false
        show(Screen(on = false, emptyList(), 0, emptyList(), null, 0, 0))
    }

    private fun discard() {
        request(Protocol.DISCARD)?.let { show(Protocol.reply(it).screen) }
    }

    /** アプリの文字を調べて、再変換を頼む。できなければ`null`。 */
    private fun reconvert(connection: InputConnection): Reply? {
        val selected = connection.getSelectedText(0)?.toString().orEmpty()
        val before = connection.getTextBeforeCursor(BEFORE, 0)?.toString() ?: return null
        if (selected.length > MAX_SELECTED) return null
        return send(Protocol.reconvert(selected, before))?.takeIf { it.consumed }
    }

    /** アプリに入れられなければ`false`。 */
    private fun apply(connection: InputConnection, reply: Reply): Boolean {
        connection.beginBatchEdit()
        try {
            val replace = reply.again as? Again.Replace
            if (replace != null && !take(connection, replace)) {
                discard()
                return false
            }
            if (reply.commit.isNotEmpty()) {
                connection.commitText(reply.commit, 1)
                last = reply.commit
                isComposing = false
            }
            val parts = reply.screen.parts
            if (parts.isNotEmpty()) {
                connection.setComposingText(styled(parts), 1)
                isComposing = true
                moveCursor(connection, reply.screen)
            } else if (isComposing) {
                connection.setComposingText("", 1)
                connection.finishComposingText()
                isComposing = false
            }
        } finally {
            connection.endBatchEdit()
        }
        show(reply.screen)
        return true
    }

    /**
     * 再変換する文字を、未確定の文字と置き換えられるようにする。
     *
     * 調べた後に文章が変わっていたら、別の文字を消さないように`false`を返す。
     */
    private fun take(connection: InputConnection, replace: Again.Replace): Boolean {
        val length = replace.text.length
        if (!replace.before) {
            // 選んでいる範囲は、次に入れる文字で置き換わる
            return connection.getSelectedText(0)?.toString() == replace.text
        }
        return connection.getTextBeforeCursor(length, 0)?.toString() == replace.text &&
            connection.deleteSurroundingText(length, 0)
    }

    private fun styled(parts: List<Part>): CharSequence {
        val text = SpannableString(parts.joinToString("") { it.text })
        text.setSpan(UnderlineSpan(), 0, text.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE or COMPOSING)
        var start = 0
        for (part in parts) {
            val end = start + part.text.length
            if (part.focused) {
                val mark = BackgroundColorSpan(FOCUSED)
                text.setSpan(mark, start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE or COMPOSING)
            }
            start = end
        }
        return text
    }

    /** 読みの途中を直しているときは、カーソルをその位置に出す。変換中は末尾のままにする。 */
    private fun moveCursor(connection: InputConnection, screen: Screen) {
        val text = screen.parts.joinToString("") { it.text }
        val count = text.codePointCount(0, text.length)
        if (screen.parts.any { it.focused } || screen.cursor >= count) return
        val field = connection.getExtractedText(ExtractedTextRequest(), 0) ?: return
        val end = field.startOffset + field.selectionEnd
        val position = end - text.length + text.offsetByCodePoints(0, screen.cursor)
        connection.setSelection(position, position)
    }

    private companion object {
        /** 再変換のために調べる、カーソルの前の文字数。 */
        const val BEFORE = 100
        const val MAX_SELECTED = 256

        /** 未確定の間だけの飾り。確定すると消える。 */
        const val COMPOSING = Spanned.SPAN_COMPOSING
        val FOCUSED = Color.argb(0x66, 0x4A, 0x90, 0xD9)
    }
}
