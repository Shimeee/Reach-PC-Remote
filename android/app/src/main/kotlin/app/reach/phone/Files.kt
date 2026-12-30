package app.reach.phone

import android.content.Context
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONObject
import java.io.Closeable
import java.io.DataInputStream
import java.io.IOException
import java.util.Locale
import javax.net.ssl.SSLSocket

/** The PC understood, but will not or cannot do it. */
class Refused(val why: String) : IOException("refused: $why")

/** One connection to the part of the PC program that has the signed-in person's rights. */
class FilesLine(pc: Pc) : Closeable {
    private val way = Dial.open(pc)
    private val s: SSLSocket = way.socket
    val input = DataInputStream(s.inputStream.buffered(128 * 1024))

    init {
        try {
            say(JSONObject().put("t", "hello").put("id", pc.id).put("key", pc.key).put("role", "files"))
            val hi = input.readJson()
            if (hi.getString("t") != "welcome") throw Denied(hi.optString("why"))
            if (!hi.getJSONObject("pc").optBoolean("files")) throw Refused("old")
            s.soTimeout = 30_000
            // What waits here is already counted as sent, so it must stay small.
            if (way.via != null) s.sendBufferSize = 512 * 1024
        } catch (e: Exception) {
            close()
            throw e
        }
    }

    fun say(o: JSONObject) = write(frame(o))
    fun write(b: ByteArray, n: Int = b.size) = s.outputStream.write(b, 0, n)

    /** The next answer; a refusal is thrown. */
    fun hear(): JSONObject {
        while (true) {
            val m = input.readJson()
            when (m.optString("t")) {
                "pong" -> continue
                "error" -> throw Refused(m.optString("why"))
                else -> return m
            }
        }
    }

    // Closing TLS can write to the network, which Android forbids on the UI thread.
    override fun close() { Thread { runCatching { s.close() } }.start() }

    companion object {
        fun ask(pc: Pc, o: JSONObject): JSONObject = FilesLine(pc).use { it.say(o); it.hear() }
    }
}

/** What went wrong, in words for the phone's owner. */
fun explain(e: Throwable): String = when (e) {
    is Refused -> when (e.why) {
        "old" -> "Update Reach on the PC first. It runs an older version."
        "signin" -> "Sign in on the PC first."
        "locked" -> "The PC is locked. Unlock it, then try again."
        "gone" -> "It is not there any more."
        "refused" -> "Windows does not allow opening this."
        "busy" -> "Another program on the PC is using it. Try again."
        "full" -> "The PC's disk is full."
        "changed" -> "The file changed while it was being copied. Try again."
        "empty" -> "There is no text on the PC's clipboard."
        "big" -> "That text is too long for the clipboard."
        "source" -> "This file cannot be read any more. Choose it again."
        "phonefull" -> "This phone is out of space."
        "android" -> "Copying to this phone needs Android 10 or newer."
        else -> "That did not work."
    }
    is Denied -> "This phone was removed on the PC. Pair it again."
    is WrongPc -> "Another device answered at your PC's address."
    else -> "The PC is not answering. If it is off, turn it on first."
}

fun sizeText(n: Long): String {
    if (n < 1024) return "$n B"
    var v = n / 1024.0
    for (unit in listOf("KB", "MB", "GB")) {
        if (v < 1000) return String.format(Locale.ENGLISH, if (v < 10) "%.1f $unit" else "%.0f $unit", v)
        v /= 1024
    }
    return String.format(Locale.ENGLISH, "%.1f TB", v)
}

/** Whether version [a] is older than [b]; a PC that does not say its version is older. */
fun older(a: String, b: String): Boolean {
    fun parts(v: String) = v.split('.').map { it.toIntOrNull() ?: 0 } + listOf(0, 0, 0)
    return parts(a).zip(parts(b)).firstOrNull { it.first != it.second }?.let { it.first < it.second } ?: false
}

data class Item(val name: String, val path: String, val folder: Boolean, val size: Long, val time: Long) {
    companion object {
        fun all(answer: JSONObject, dir: String): List<Item> {
            val a = answer.getJSONArray("items")
            return List(a.length()) {
                val o = a.getJSONObject(it)
                val n = o.getString("n")
                Item(n, o.optString("p").ifEmpty { dir.trimEnd('\\') + "\\" + n }, o.optBoolean("d"), o.optLong("s"), o.optLong("m"))
            }
        }
    }
}

/** Walks through the PC's folders. State changes only on the main thread. */
class Browser(private val pc: () -> Pc?) {
    private val main = Handler(Looper.getMainLooper())
    private var turn = 0
    /** The folders on the way here; empty means the list of places. */
    val way = mutableStateListOf<Item>()
    var items by mutableStateOf<List<Item>?>(null)
        private set
    var more by mutableStateOf(0)
        private set
    var trouble by mutableStateOf<String?>(null)
        private set
    val path get() = way.lastOrNull()?.path.orEmpty()

    fun enter(folder: Item) { way.add(folder); load() }
    fun up() { way.removeAt(way.lastIndex); load() }
    fun reset() { way.clear(); items = null; trouble = null; turn++ }

    fun load() {
        val target = pc() ?: return
        val mine = ++turn
        val dir = path
        items = null
        trouble = null
        Thread {
            val r = runCatching {
                val a = FilesLine.ask(target, JSONObject().put("t", "list").put("path", dir))
                Item.all(a, dir) to a.optInt("more")
            }
            main.post {
                if (mine == turn) r.onSuccess { items = it.first; more = it.second }.onFailure { trouble = explain(it) }
            }
        }.start()
    }
}

/** Moves clipboard text and says how it went. */
class Clip(private val context: Context, private val pc: () -> Pc?) {
    private val main = Handler(Looper.getMainLooper())
    private val board = context.getSystemService(android.content.ClipboardManager::class.java)

    fun toPhone() = work({ FilesLine.ask(it, JSONObject().put("t", "clip")).getString("s") }) { s ->
        board.setPrimaryClip(android.content.ClipData.newPlainText("From the PC", s))
        "Copied. Paste it anywhere on this phone."
    }

    fun toPc() {
        val s = board.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
        if (s.isNullOrEmpty()) say("Copy some text on this phone first.") else toPc(s)
    }

    fun toPc(s: String) {
        if (s.toByteArray().size > 450_000) return say(explain(Refused("big")))
        work({ FilesLine.ask(it, JSONObject().put("t", "copy").put("s", s)) }) { "On the PC's clipboard now. Paste it there." }
    }

    private fun <T> work(ask: (Pc) -> T, done: (T) -> String) {
        val target = pc() ?: return
        Thread {
            val r = runCatching { ask(target) }
            main.post { say(r.fold(done, ::explain)) }
        }.start()
    }

    private fun say(s: String) = android.widget.Toast.makeText(context, s, android.widget.Toast.LENGTH_LONG).show()
}
