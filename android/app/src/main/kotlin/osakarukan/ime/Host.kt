package osakarukan.ime

import android.content.Context
import android.os.Handler
import android.os.Looper
import java.io.File
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger

/** 変換エンジンの読み込みと、裏で行う仕事。アプリのプロセスに1つ。 */
internal object Host {
    enum class State { LOADING, READY, FAILED, UNSUPPORTED }

    private const val THREADS = 2

    /** 確定してから学習を保存するまでの時間。続けて打っている間は保存しない。 */
    private const val SAVE_AFTER = 1000L

    /** 変換してから、候補を前もって求めるまでの時間。すぐに確定するときは求めない。 */
    private const val AHEAD_AFTER = 100L

    private val worker: ExecutorService = Executors.newSingleThreadExecutor()

    /** 変換モデルを読み込むスレッド。その間も、[worker]でキーの合間の仕事ができる。 */
    private val loader: ExecutorService = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private val save = Runnable { worker.execute(Engine::save) }
    private val ahead = Runnable { worker.execute(Engine::prepareCandidates) }

    @Volatile
    var state: State? = null
        private set

    /** まだなら読み込みを始める。終わったら、画面のスレッドで[done]を呼ぶ。 */
    fun load(context: Context, done: (State) -> Unit = {}) {
        val application = context.applicationContext
        if (state != State.READY) state = State.LOADING
        worker.execute {
            val result = if (state == State.READY) State.READY else open(application)
            state = result
            main.post { done(result) }
        }
    }

    /** 壊れたファイルを写し直した。ほかの原因で読めないときに、何度も写さない。 */
    private var hasCopiedAgain = false

    private fun open(context: Context): State {
        if (!Cpu.isSupported()) return State.UNSUPPORTED
        // 追加の途中で終わったときの残り
        Files.incoming(context).deleteRecursively()
        val user = File(context.noBackupFilesDir, "user").apply { mkdirs() }
        fun open(files: File) = Engine.open(
            File(files, Files.MODEL).path,
            File(files, Files.DICTIONARY).path,
            user.path,
            THREADS,
        )
        return try {
            var isOpen = open(Files.install(context))
            if (!isOpen && !hasCopiedAgain) {
                hasCopiedAgain = true
                isOpen = open(Files.install(context, again = true))
            }
            if (isOpen) State.READY else State.FAILED
        } catch (_: java.io.IOException) {
            State.FAILED
        }
    }

    /** 使えなければ`null`。異常が起きた後は、次の[load]で読み込み直す。 */
    fun request(message: String): String? {
        if (state != State.READY) return null
        asking.incrementAndGet()
        val reply = try {
            Engine.request(message)
        } finally {
            asking.decrementAndGet()
        }
        if (reply == null) state = State.FAILED
        return reply
    }

    /** エンジンの返事を待っている依頼の数。合間の仕事は、これがなくなるまで続きをしない。 */
    private val asking = AtomicInteger()

    /** 最後のキーの番号。 */
    @Volatile
    private var latest = 0

    /** キーの合間の仕事をする。[suggest]は、変換が済んだら画面のスレッドで呼ぶ。次のキーが来ていれば呼ばない。 */
    fun afterKey(suggest: (() -> Unit)? = null) {
        val key = latest + 1
        latest = key
        worker.execute {
            // 続けて打っている間は、古い読みの変換で次のキーを待たせない
            while (key == latest && !Engine.prepare(suggest != null)) {
                while (asking.get() > 0) Thread.sleep(1)
            }
            if (suggest != null) main.post { if (key == latest) suggest() }
        }
        main.removeCallbacks(ahead)
        main.postDelayed(ahead, AHEAD_AFTER)
        main.removeCallbacks(save)
        main.postDelayed(save, SAVE_AFTER)
    }

    fun saveNow() {
        main.removeCallbacks(save)
        if (state == State.READY) save.run()
    }

    /** 設定の依頼。返事は、画面のスレッドで[done]に渡す。変換モデルを替える依頼は[changeModel]で送る。 */
    fun manage(message: String, done: (Result<org.json.JSONObject>) -> Unit) = manage(worker, message, done)

    /** 変換モデルを替える依頼。 */
    fun changeModel(message: String, done: (Result<org.json.JSONObject>) -> Unit) = manage(loader, message, done)

    private fun manage(on: ExecutorService, message: String, done: (Result<org.json.JSONObject>) -> Unit) {
        on.execute {
            val answer = request(message)?.let(Protocol::answer)
                ?: Result.failure(IllegalStateException("変換エンジンを使えません"))
            main.post { done(answer) }
        }
    }
}

/** 変換エンジンが使う命令があるか。ないまま動かすと、アプリが落ちる。 */
internal object Cpu {
    fun isSupported(): Boolean {
        if (android.os.Build.SUPPORTED_ABIS.firstOrNull() != "arm64-v8a") return true
        val info = runCatching { File("/proc/cpuinfo").readText() }.getOrNull() ?: return false
        return hasDotProduct(info)
    }

    fun hasDotProduct(info: String): Boolean {
        val features = info.lines().filter { it.startsWith("Features") }
        // 速さの違うコアが混ざっていても、すべてにあることを確かめる
        return features.isNotEmpty() && features.all { "asimddp" in it.split(' ', '\t', ':') }
    }
}
