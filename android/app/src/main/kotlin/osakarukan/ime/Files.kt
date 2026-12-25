package osakarukan.ime

import android.content.Context
import java.io.File
import java.io.IOException

/** 変換エンジンはファイルを直接読むので、同梱のモデルと辞書をアプリ専用の領域に写す。 */
internal object Files {
    const val MODEL = "model.gguf"
    const val DICTIONARY = "mozc.dict"
    private val all = listOf(MODEL, "tokenizer.json", DICTIONARY)

    /** アプリを更新したときだけ写す。写したフォルダーを返す。 */
    fun install(context: Context): File {
        val updated = context.packageManager.getPackageInfo(context.packageName, 0).lastUpdateTime
        val root = context.noBackupFilesDir
        val folder = File(root, "data-$updated")
        if (folder.isDirectory) return folder

        root.listFiles { file -> file.name.startsWith("data-") }?.forEach { it.deleteRecursively() }
        // 途中で止まったものを使わないように、別名で写してから名前を変える
        val temporary = File(root, "data-copying").apply { mkdirs() }
        for (name in all) {
            context.assets.open(name).use { from ->
                File(temporary, name).outputStream().use { from.copyTo(it) }
            }
        }
        if (!temporary.renameTo(folder)) throw IOException("モデルと辞書を置けません")
        return folder
    }
}
