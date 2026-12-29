package app.reach.phone

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipData
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONObject
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.util.UUID
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit

enum class Step { Waiting, Running, Done, Failed }

/** One file on its way: [source] goes to the PC, or [path] on the PC comes here. */
class Transfer(val source: Uri?, val path: String, name: String?, size: Long) {
    val toPc = source != null
    /** Lets the PC go on with the same file after the network was gone. */
    val id = UUID.randomUUID().toString().replace("-", "")
    var name by mutableStateOf(name)
    var size by mutableLongStateOf(size)
    var done by mutableLongStateOf(0L)
    var step by mutableStateOf(Step.Waiting)
    var trouble by mutableStateOf<String?>(null)
    /** The finished copy on this phone. */
    var result by mutableStateOf<Uri?>(null)
    @Volatile var dropped = false
    @Volatile var line: FilesLine? = null
}

/** Everything that is being copied or was, since the app started. The list changes only on the main thread. */
object Transfers {
    val all = mutableStateListOf<Transfer>()
    /** Whether the app is on screen; otherwise a notification tells the result. */
    @Volatile var visible = false

    fun send(context: Context, uris: List<Uri>) = start(context, uris.map { Transfer(it, "", null, -1) })
    fun fetch(context: Context, item: Item) = start(context, listOf(Transfer(null, item.path, item.name, item.size)))

    fun retry(context: Context, t: Transfer) {
        all.remove(t)
        t.step = Step.Waiting
        t.trouble = null
        t.dropped = false
        start(context, listOf(t))
    }

    fun drop(t: Transfer) {
        val was = t.step
        t.dropped = true
        all.remove(t)
        // An upload first tells the PC to throw its half away.
        if (was == Step.Running) Handler(Looper.getMainLooper()).postDelayed({ t.line?.close() }, if (t.toPc) 3000 else 0)
    }

    fun dropAll() = all.filter { it.step == Step.Waiting || it.step == Step.Running }.forEach(::drop)
    fun clear() = all.removeAll { it.step == Step.Done || it.step == Step.Failed }

    private fun start(context: Context, new: List<Transfer>) {
        if (new.isEmpty()) return
        all.addAll(new)
        val i = Intent(context, TransferService::class.java)
        val uris = new.mapNotNull { it.source }
        if (uris.isNotEmpty()) {
            // The right to read these files goes along, for when the app is closed.
            i.clipData = ClipData.newRawUri("", uris[0]).apply { uris.drop(1).forEach { addItem(ClipData.Item(it)) } }
            i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        try {
            context.startForegroundService(i)
        } catch (_: SecurityException) {
            i.clipData = null
            i.flags = 0
            context.startForegroundService(i)
        }
    }
}

/** Copies one file after another, also while the app is in the background or the phone's screen is off. */
class TransferService : Service() {
    private val main = Handler(Looper.getMainLooper())
    private var worker: Thread? = null
    private var last = 0
    private var shownAt = 0L
    private var good = 0
    private var bad = 0
    private val notes by lazy { getSystemService(NotificationManager::class.java) }

    override fun onBind(i: Intent?) = null

    override fun onStartCommand(i: Intent?, flags: Int, id: Int): Int {
        last = id
        notes.createNotificationChannel(NotificationChannel(CHANNEL, "File transfers", NotificationManager.IMPORTANCE_LOW))
        val n = note("Copying files", null)
        if (Build.VERSION.SDK_INT >= 29) startForeground(RUNNING, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        else startForeground(RUNNING, n)
        if (i?.action == STOP) Transfers.dropAll()
        notes.cancel(RESULT)
        if (worker == null) work()
        return START_NOT_STICKY
    }

    /** Android ends long background work after some hours. */
    override fun onTimeout(id: Int, type: Int) {
        Transfers.dropAll()
        stopSelf()
    }

    private fun work() {
        worker = Thread({
            val awake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "reach:files")
            @Suppress("DEPRECATION")
            val wifi = getSystemService(WifiManager::class.java).createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "reach:files")
            awake.acquire(6 * 3600_000L)
            wifi.acquire()
            try {
                while (true) {
                    val waiting = Transfers.all.toList().filter { it.step == Step.Waiting && !it.dropped }
                    waiting.filter { it.name == null }.forEach(::name)
                    copy(waiting.firstOrNull() ?: break)
                }
            } finally {
                wifi.release()
                if (awake.isHeld) awake.release()
                main.post(::finished)
            }
        }, "reach-files").apply { start() }
    }

    private fun finished() {
        worker = null
        if (Transfers.all.any { it.step == Step.Waiting }) return work()
        if (!Transfers.visible && good + bad > 0) {
            val text = listOfNotNull(
                if (good > 0) "$good ${if (good == 1) "file" else "files"} copied" else null,
                if (bad > 0) "$bad failed" else null,
            ).joinToString(", ")
            notes.notify(RESULT, note(text, null, over = true))
        }
        good = 0
        bad = 0
        stopSelf(last)
    }

    private fun name(t: Transfer) {
        runCatching {
            contentResolver.query(t.source!!, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    t.name = c.getString(0)
                    if (!c.isNull(1)) t.size = c.getLong(1)
                }
            }
        }
        if (t.name == null) t.name = t.source?.lastPathSegment?.substringAfterLast('/') ?: "file"
    }

    private fun copy(t: Transfer) {
        t.step = Step.Running
        show(t, now = true)
        val out = if (t.toPc) null else Saved(this, t)
        // A PC that is off should be reported soon; one that was there gets more time.
        var until = now() + 12_000
        var error: Exception
        while (true) {
            val before = t.done
            try {
                val pc = Vault(this).load() ?: throw Refused("source")
                FilesLine(pc).use { line ->
                    t.line = line
                    if (t.dropped) throw IOException("dropped")
                    if (t.toPc) upload(t, line) else download(t, line, out!!)
                }
                if (t.dropped) throw IOException("dropped")
                t.done = t.size
                t.step = Step.Done
                good++
                return
            } catch (e: Exception) {
                error = e
            } finally {
                t.line = null
            }
            if (t.dropped) break
            if (error is Refused || error is Denied || error is WrongPc || error !is IOException) break
            if (t.done != before) until = now() + 60_000
            if (now() > until) break
            Thread.sleep(1000)
        }
        out?.discard()
        if (!t.toPc) t.done = 0
        if (t.dropped) return
        t.trouble = explain(error)
        t.step = Step.Failed
        bad++
    }

    private fun upload(t: Transfer, line: FilesLine) {
        val file = try { contentResolver.openInputStream(t.source!!) } catch (_: Exception) { null } ?: throw Refused("source")
        file.use {
            line.say(JSONObject().put("t", "put").put("name", t.name).put("size", t.size).put("id", t.id))
            var sent = line.hear().getLong("have")
            if (!skip(file, sent)) throw Refused("source")
            t.done = sent
            // Listens meanwhile: a full disk is said once, in the middle of the file.
            val answer = CompletableFuture<JSONObject>()
            Thread({
                try {
                    answer.complete(line.hear())
                } catch (e: Exception) {
                    answer.completeExceptionally(e)
                    line.close() // frees a write that waits for a dead network
                }
            }, "reach-answer").start()
            val b = ByteArray(5 + CHUNK)
            var pingAt = now() + PING_MS
            fun ping() {
                if (now() < pingAt) return
                pingAt = now() + PING_MS
                line.say(PING)
            }
            try {
                while (!answer.isDone && !t.dropped) {
                    val n = try { file.read(b, 5, CHUNK) } catch (_: Exception) { throw Refused("source") }
                    if (n < 0) break
                    java.nio.ByteBuffer.wrap(b).putInt(n + 1).put(DATA_FRAME.toByte())
                    line.write(b, 5 + n)
                    sent += n
                    t.done = sent
                    ping()
                    show(t)
                }
                if (!answer.isDone) line.say(if (t.dropped) JSONObject().put("t", "drop") else JSONObject().put("t", "end").put("size", sent))
                while (!answer.isDone) {
                    runCatching { answer.get(500, TimeUnit.MILLISECONDS) }
                    if (!answer.isDone) ping()
                }
            } catch (e: IOException) {
                // If the PC said why, that is the better reason.
                if (e is Refused || !answer.isDone) throw e
            }
            val r = try { answer.get() } catch (e: java.util.concurrent.ExecutionException) { throw e.cause ?: e }
            if (r.optString("t") == "saved") {
                t.size = sent
                t.name = r.getString("name")
            }
        }
    }

    private fun skip(s: InputStream, n: Long): Boolean {
        var left = n
        while (left > 0) {
            val k = s.skip(left)
            if (k > 0) left -= k else if (s.read() < 0) return false else left--
        }
        return true
    }

    private fun download(t: Transfer, line: FilesLine, out: Saved) {
        line.say(JSONObject().put("t", "get").put("path", t.path).put("from", t.done).put("m", out.time))
        val head = line.hear()
        t.size = head.getLong("size")
        out.open(head.getString("name"), head.getLong("m"))
        val b = ByteArray(CHUNK * 2)
        var pingAt = now() + PING_MS
        while (true) {
            val n = line.input.readInt() - 1
            val kind = line.input.readByte().toInt()
            if (n < 0 || n > b.size) throw IOException("bad frame")
            line.input.readFully(b, 0, n)
            if (kind == DATA_FRAME) {
                out.write(b, n)
                t.done += n
                show(t)
            } else if (kind == JSON_FRAME) {
                val m = JSONObject(String(b, 0, n))
                if (m.optString("t") == "error") throw Refused(m.optString("why"))
                if (m.optString("t") == "end") break
            }
            if (now() >= pingAt) {
                pingAt = now() + PING_MS
                line.say(PING)
            }
        }
        if (t.done != t.size) throw Refused("changed")
        if (!t.dropped) t.result = out.finish()
    }

    /** A new file in Downloads/Reach, invisible to other apps until it is complete. */
    private class Saved(private val context: Context, private val t: Transfer) {
        private var uri: Uri? = null
        private var stream: OutputStream? = null
        var time = 0L
            private set

        /** Does nothing when going on after a lost connection. */
        fun open(name: String, m: Long) {
            if (stream != null) return
            if (Build.VERSION.SDK_INT < 29) throw Refused("android")
            time = m
            val v = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, name)
                put(MediaStore.Downloads.MIME_TYPE, mime(name))
                put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/Reach")
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            val r = context.contentResolver
            uri = r.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, v)
            stream = uri?.let(r::openOutputStream) ?: throw Refused("phonefull")
        }

        fun write(b: ByteArray, n: Int) = try { stream!!.write(b, 0, n) } catch (_: IOException) { throw Refused("phonefull") }

        fun finish(): Uri {
            try { stream!!.close() } catch (_: IOException) { throw Refused("phonefull") }
            context.contentResolver.update(uri!!, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
            return uri!!
        }

        fun discard() {
            runCatching { stream?.close() }
            uri?.let { runCatching { context.contentResolver.delete(it, null, null) } }
        }
    }

    private fun show(t: Transfer, now: Boolean = false) {
        if (!now && now() < shownAt + 700) return
        shownAt = now()
        val waiting = Transfers.all.toList().count { it.step == Step.Waiting }
        notes.notify(RUNNING, note((if (t.toPc) "Sending " else "Receiving ") + t.name + if (waiting > 0) " and $waiting more" else "", t))
    }

    private fun note(text: String, t: Transfer?, over: Boolean = false): Notification {
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java).setAction(MainActivity.FILES),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val b = Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.ic_file).setContentTitle(text)
            .setContentIntent(open).setOnlyAlertOnce(true).setOngoing(!over).setAutoCancel(over)
        if (over) return b.build()
        val part = if (t == null || t.size <= 0) 0 else (t.done * 100 / t.size).toInt()
        b.setProgress(100, part, t == null || t.size <= 0)
        val stop = PendingIntent.getService(this, 0, Intent(this, TransferService::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE)
        return b.addAction(Notification.Action.Builder(null, "Cancel", stop).build()).build()
    }

    private fun now() = SystemClock.elapsedRealtime()

    companion object {
        const val DATA_FRAME = 30
        private const val CHUNK = 64 * 1024
        private const val PING_MS = 3000L
        private const val CHANNEL = "transfers"
        private const val RUNNING = 1
        private const val RESULT = 2
        private const val STOP = "stop"
        private val PING = JSONObject().put("t", "ping")

        fun mime(name: String): String =
            MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "application/octet-stream"
    }
}
