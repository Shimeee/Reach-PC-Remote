package app.reach.phone

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONObject
import java.net.URL
import javax.net.ssl.HttpsURLConnection
import kotlin.concurrent.thread

/**
 * Newer versions, from the project's releases on GitHub. The browser downloads them:
 * installing by itself would need a permission that many harmful apps ask for. Android
 * accepts an update only with the same signature as this app.
 */
object News {
    private const val FILES = "https://github.com/Shimeee/Reach-PC-Remote/releases/latest/download/"
    private const val PAUSE = 6 * 3600_000L
    private var looked = 0L

    /** The version that can be installed now. */
    var version by mutableStateOf<String?>(null)
        private set

    fun look(mine: String = BuildConfig.VERSION_NAME) {
        val now = System.currentTimeMillis()
        if (now - looked in 0..PAUSE) return
        looked = now
        thread(isDaemon = true) {
            runCatching {
                val c = URL(BuildConfig.UPDATES.ifEmpty { FILES + "latest.json" }).openConnection() as HttpsURLConnection
                c.connectTimeout = 10_000
                c.readTimeout = 10_000
                val text = c.inputStream.use { String(it.readNBytesOrLess(200_000)) }
                val v = JSONObject(text).getString("version")
                if (newer(v, mine)) version = v
            }.onFailure { looked = 0 }
        }
    }

    fun open(context: Context) {
        val file = if (Hands.AVAILABLE) "Reach-with-control.apk" else "Reach.apk"
        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(FILES + file))) }
    }

    fun newer(a: String, b: String): Boolean {
        fun parts(v: String): List<Int>? = v.removePrefix("v").split('.').map { it.toIntOrNull() ?: return null }
        val (x, y) = (parts(a) ?: return false) to (parts(b) ?: return false)
        for (i in 0 until maxOf(x.size, y.size)) {
            val d = x.getOrElse(i) { 0 } - y.getOrElse(i) { 0 }
            if (d != 0) return d > 0
        }
        return false
    }

    private fun java.io.InputStream.readNBytesOrLess(max: Int): ByteArray {
        val out = java.io.ByteArrayOutputStream()
        val buf = ByteArray(8192)
        while (out.size() < max) {
            val n = read(buf)
            if (n < 0) break
            out.write(buf, 0, n)
        }
        return out.toByteArray()
    }
}
