package osakarukan.ime

import android.content.Context
import java.io.File
import java.io.IOException

/** 変換エンジンはファイルを直接読むので、同梱のモデルと辞書をアプリ専用の領域に写す。 */
internal object Files {
    const val MODEL = "model.gguf"
    const val DICTIONARY = "mozc.dict"
    private val all = listOf(MODEL, "tokenizer.json", DICTIONARY, "english.dict")

    /** 写したファイルの大きさの記録。 */
    private const val SIZES = "sizes"

    /** 追加するモデルを、変換エンジンに渡すまで置くフォルダー。 */
    fun incoming(context: Context) = File(context.noBackupFilesDir, "incoming")

    /** モデルを写すと空きが足りなくなるなら`false`。大きさが分からなければ、写してみる。 */
    fun hasRoom(context: Context, size: Long) = context.noBackupFilesDir.usableSpace >= size + SPARE

    /** 写す間に、ほかのアプリが使う分も残しておく。 */
    private const val SPARE = 16L * 1024 * 1024

    private fun sizes(folder: File) = all.joinToString("\n") { "$it ${File(folder, it).length()}" }

    /** 記録したとおりの大きさのファイルが、すべてあるか。 */
    private fun isWhole(folder: File) =
        runCatching { File(folder, SIZES).readText() }.getOrNull() == sizes(folder)

    /**
     * アプリを更新したときと、写したファイルが欠けているときだけ写す。写したフォルダーを返す。
     *
     * [again]なら、大きさが合っていても写し直す。
     */
    fun install(context: Context, again: Boolean = false): File {
        val updated = context.packageManager.getPackageInfo(context.packageName, 0).lastUpdateTime
        val root = context.noBackupFilesDir
        val folder = File(root, "data-$updated")
        if (!again && isWhole(folder)) return folder

        root.listFiles { file -> file.name.startsWith("data-") }?.forEach { it.deleteRecursively() }
        val needed = all.sumOf { name -> context.assets.open(name).use { it.available().toLong() } }
        if (root.usableSpace < needed + SPARE) throw IOException("空き容量が足りません")
        // 途中で止まったものを使わないように、別名で写してから名前を変える
        val temporary = File(root, "data-copying").apply { mkdirs() }
        try {
            for (name in all) {
                context.assets.open(name).use { from ->
                    File(temporary, name).outputStream().use { from.copyTo(it) }
                }
            }
            File(temporary, SIZES).writeText(sizes(temporary))
            if (!temporary.renameTo(folder)) throw IOException("モデルと辞書を置けません")
        } catch (error: IOException) {
            temporary.deleteRecursively()
            throw error
        }
        return folder
    }
}
