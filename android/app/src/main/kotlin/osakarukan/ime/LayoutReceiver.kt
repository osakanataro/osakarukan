package osakarukan.ime

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * 物理キーボードの日本語配列を、Androidに見つけてもらうための目印。
 *
 * Androidはマニフェストに書かれた配列の一覧だけを読む。呼び出されても、することはない。
 */
class LayoutReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) = Unit
}
