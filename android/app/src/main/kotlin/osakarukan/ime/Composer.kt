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

    /** 最後に受け取った画面の内容。 */
    var screen: Screen? = null
        private set

    /** アプリに入れた未確定の文字と、その中でのカーソルの位置。 */
    private var written = ""
    private var caret = 0

    /** 未確定の範囲を知らせるアプリ。 */
    private var tellsRange = false

    /** 未確定の範囲がないと知らされた。遅れて届いた前の知らせか、アプリが未確定の印を外したかのどちらか。 */
    private var isInDoubt = false

    /** 利用者が未確定の文字の中に触れて、カーソルを移したときの、未確定の範囲の先頭。なければ負。 */
    private var touchedFrom = -1

    /** 最後に確定した文字。カーソルがその直後にあるかを調べる。 */
    private var last = ""

    /**
     * キーを処理したら`true`。`false`なら、キーをアプリに渡す。
     *
     * 画面キーボードのキーなら、[near]に近くのキーを渡す。オフの間も、英単語の続きを出せる。
     */
    fun press(key: String, near: List<Near>? = null): Boolean {
        val connection = connection() ?: return false
        if (isInDoubt) recover(connection)
        // 同じ働きのキーがいくつもあるので、キーでは分けない
        if (touchedFrom >= 0) place(connection)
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
        isInDoubt = false
        touchedFrom = -1
        tellsRange = false
        last = ""
        discard()
    }

    /**
     * 同じ欄の入力が始め直されたとき。打つたびに文字を入れ直すアプリや、画面の回転で起きる。
     *
     * 未確定の文字がカーソルの所に残っていれば、続きを打てるようにして`true`を返す。
     */
    fun resume(): Boolean {
        val connection = connection() ?: return false
        if (!isComposing || mark(connection) != true) return false
        isInDoubt = false
        return true
    }

    /** アプリが未確定の印を外していたら、付け直す。そのまま次の文字を入れると、同じ文字が重なる。 */
    private fun recover(connection: InputConnection) {
        isInDoubt = false
        if (mark(connection) == false && tellsRange) finish()
    }

    /**
     * 入れた文字がカーソルの所に残っていれば、未確定の範囲にする。なければ`false`、分からなければ`null`。
     *
     * 大文字に直すアプリがあるので、大文字と小文字は区別しない。
     */
    private fun mark(connection: InputConnection): Boolean? {
        val field = connection.getExtractedText(ExtractedTextRequest(), 0) ?: return null
        val text = field.text?.toString() ?: return null
        // 触れて移したカーソルは、まだ変換エンジンに伝わっていない
        val start = if (touchedFrom >= 0) touchedFrom - field.startOffset else field.selectionEnd - caret
        val end = start + written.length
        if (field.selectionStart != field.selectionEnd || start < 0 || end > text.length) return false
        if (field.selectionEnd !in start..end) return false
        if (!text.substring(start, end).equals(written, ignoreCase = true)) return false
        return if (connection.setComposingRegion(field.startOffset + start, field.startOffset + end)) true else null
    }

    /** 利用者が、未確定の文字の外にカーソルを移したとき。見えている文字はそのまま残す。 */
    fun selectionChanged(start: Int, end: Int, composingStart: Int, composingEnd: Int) {
        // 前のキーについての通知が遅れて届くことがあるので、範囲が分からないときは、次のキーで確かめる
        if (composingStart >= 0) tellsRange = true
        isInDoubt = isComposing && composingStart < 0
        val isOutside = composingStart >= 0 && (start < composingStart || end > composingEnd)
        // 末尾で打っている間に末尾が知らされるのは、前のキーについての遅れた通知
        val isOwn = start - composingStart == caret || (caret == written.length && start == composingEnd)
        touchedFrom = if (isComposing && !isOutside && start == end && !isOwn) composingStart else -1
        if (isOutside) finish()
        if (!isComposing && last.isNotEmpty() && hasMoved(start, end)) reset()
    }

    /** 触れて移したカーソルの位置を、変換エンジンに伝える。通知は遅れるので、今の位置を調べ直す。 */
    private fun place(connection: InputConnection) {
        val from = touchedFrom
        touchedFrom = -1
        if (screen?.isTyping != true) return
        val field = connection.getExtractedText(ExtractedTextRequest(), 0) ?: return
        val text = field.text ?: return
        val start = from - field.startOffset
        val position = field.selectionEnd - start
        if (field.selectionStart != field.selectionEnd || start < 0 || start + written.length > text.length) return
        if (position == caret || position !in 0..written.length) return
        if (!text.substring(start, start + written.length).equals(written, ignoreCase = true)) return
        send(Protocol.place(written.codePointCount(0, position)))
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
        isInDoubt = false
        present(Screen(on = false, emptyList(), 0, emptyList(), null, 0, 0))
    }

    private fun discard() {
        request(Protocol.DISCARD)?.let { present(Protocol.reply(it).screen) }
    }

    private fun present(screen: Screen) {
        this.screen = screen
        show(screen)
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
        touchedFrom = -1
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
                written = parts.joinToString("") { it.text }
                caret = caret(reply.screen, written)
                if (caret < written.length) moveCursor(connection)
            } else if (isComposing) {
                connection.setComposingText("", 1)
                connection.finishComposingText()
                isComposing = false
            }
        } finally {
            connection.endBatchEdit()
        }
        present(reply.screen)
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

    /** 未確定の文字の中で、カーソルを出す位置。読みの途中を直しているときのほかは、末尾にする。 */
    private fun caret(screen: Screen, text: String): Int {
        val count = text.codePointCount(0, text.length)
        if (screen.parts.any { it.focused } || screen.cursor >= count) return text.length
        return text.offsetByCodePoints(0, screen.cursor)
    }

    /** カーソルを、[written]の中の[caret]に移す。 */
    private fun moveCursor(connection: InputConnection) {
        val field = connection.getExtractedText(ExtractedTextRequest(), 0) ?: return
        val end = field.startOffset + field.selectionEnd
        val position = end - written.length + caret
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
