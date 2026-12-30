package app.reach.phone

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Point
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.view.Display
import android.view.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.IntentCompat
import org.json.JSONObject
import java.io.DataInputStream
import java.io.IOException
import java.nio.ByteBuffer
import javax.net.ssl.SSLSocket

/** Showing this phone's screen on the PC. State changes only on the main thread. */
object Casting {
    enum class State { Off, Connecting, On }

    var state by mutableStateOf(State.Off)
        internal set
    /** Why it ended or did not start. */
    var notice by mutableStateOf<String?>(null)

    /** Android's own question, which has to be answered every time. */
    fun question(c: Context): Intent {
        val m = c.getSystemService(MediaProjectionManager::class.java)
        // The whole screen: with a single app, clicks from the PC would not match the picture.
        return if (Build.VERSION.SDK_INT >= 34) m.createScreenCaptureIntent(android.media.projection.MediaProjectionConfig.createConfigForDefaultDisplay())
        else m.createScreenCaptureIntent()
    }

    fun start(c: Context, answer: Int, data: Intent?) {
        if (answer != Activity.RESULT_OK || data == null) return
        notice = null
        c.startForegroundService(Intent(c, CastService::class.java).putExtra(CastService.ANSWER, data))
    }

    fun stop(c: Context) {
        if (state != State.Off) c.startService(Intent(c, CastService::class.java).setAction(CastService.STOP))
    }

    /** The picture is as sharp as a window on a monitor needs. Its sides are multiples of [stepX] and [stepY]. */
    fun fit(width: Int, height: Int, stepX: Int = 2, stepY: Int = 2, longest: Int = 1920): Pair<Int, Int> {
        val by = minOf(1.0, longest.toDouble() / maxOf(width, height))
        fun side(v: Int, step: Int) = maxOf(1, (v * by / step).toInt()) * step
        return side(width, stepX) to side(height, stepY)
    }
}

class CastService : Service() {
    private val main = Handler(Looper.getMainLooper())
    private var projection: MediaProjection? = null
    private var awake: PowerManager.WakeLock? = null
    @Volatile private var over = false
    @Volatile private var line: Line? = null
    /** Lives as long as the permission: Android allows only one for each yes. */
    private var display: VirtualDisplay? = null
    /** This phone's encoder accepts only the simplest settings. */
    private var plain = false

    override fun onBind(i: Intent?) = null

    override fun onStartCommand(i: Intent?, flags: Int, id: Int): Int {
        val answer = i?.let { IntentCompat.getParcelableExtra(it, ANSWER, Intent::class.java) }
        when {
            i?.action == STOP -> end(null)
            answer == null -> if (projection == null) stopSelf()
            projection == null -> begin(answer)
        }
        return START_NOT_STICKY
    }

    private fun begin(answer: Intent) {
        getSystemService(NotificationManager::class.java)
            .createNotificationChannel(NotificationChannel(CHANNEL, "Showing this phone on the PC", NotificationManager.IMPORTANCE_LOW))
        val n = note()
        if (Build.VERSION.SDK_INT >= 29) startForeground(NOTE, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
        else startForeground(NOTE, n)
        val p = try {
            getSystemService(MediaProjectionManager::class.java).getMediaProjection(Activity.RESULT_OK, answer)
        } catch (_: SecurityException) { null }
        if (p == null) return end("Android did not allow it. Try again.")
        projection = p
        p.registerCallback(object : MediaProjection.Callback() {
            // Also when the phone gets locked, on newer versions of Android.
            override fun onStop() = end(null)
        }, main)
        Casting.state = Casting.State.Connecting
        // A phone that turns its screen off has nothing to show.
        @Suppress("DEPRECATION")
        awake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.SCREEN_DIM_WAKE_LOCK, "reach:cast").apply { acquire(12 * 3600_000L) }
        Hands.changed = { line?.let { l -> Thread { runCatching { l.control() } }.start() } }
        Thread({ run(p) }, "reach-cast").start()
    }

    /** From any thread. The first reason counts. */
    private fun end(why: String?) {
        main.post {
            if (over) return@post
            over = true
            Casting.state = Casting.State.Off
            if (why != null) Casting.notice = why
            Hands.changed = null
            Hands.live?.letGo()
            val l = line
            Thread {
                // A dead network must not keep the recording alive.
                Thread { l?.bye() }.apply { start(); join(1000) }
                main.post(::release)
            }.start()
        }
    }

    private fun release() {
        runCatching { display?.release() }
        runCatching { projection?.stop() }
        awake?.let { if (it.isHeld) it.release() }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        end(null)
        super.onDestroy()
    }

    private fun run(p: MediaProjection) {
        var until = now() + 10_000
        while (!over) {
            var why: Exception
            try {
                val pc = Vault(this).load() ?: return end(null)
                Line(pc).use { l ->
                    line = l
                    if (over) return
                    l.start()
                    l.pictures(p)
                }
                return
            } catch (e: Exception) {
                why = e
                // It worked before: a lost connection comes back by itself.
                if (line?.worked == true) until = now() + 60_000
            } finally {
                line = null
            }
            if (over) return
            when {
                why is Denied -> return end(
                    when (why.why) {
                        "window" -> "Open Reach on the PC first. Its icon has to be next to the clock."
                        "old" -> "Update Reach on the PC to show this phone there."
                        "stop" -> null
                        else -> "This phone was removed on the PC. Pair it again."
                    },
                )
                why is WrongPc -> return end("Another device answered at your PC's address.")
                // An encoder may also fail only once it runs.
                why !is IOException && !plain -> plain = true
                why !is IOException -> return end("This phone could not record its screen. ($why)")
                now() > until -> return end("The PC is not answering.")
            }
            main.post { if (!over) Casting.state = Casting.State.Connecting }
            Thread.sleep(1000)
        }
    }

    /** One connection. ui/phone.js on the PC has the list of messages. */
    private inner class Line(pc: Pc) : AutoCloseable {
        private val s: SSLSocket = Dial.open(pc, far = false).socket
        private val input = DataInputStream(s.inputStream.buffered())
        private val flow = Object()
        private var sent = 0
        private var arrived = 0
        private var trouble: Exception? = null
        private var fresh = false
        @Volatile var worked = false
            private set

        init {
            try {
                s.outputStream.write(frame(JSONObject().put("t", "hello").put("id", pc.id).put("key", pc.key).put("role", "cast")))
                val hi = input.readJson()
                if (hi.getString("t") != "welcome") throw Denied(hi.optString("why"))
                if (!hi.getJSONObject("pc").optBoolean("cast")) throw Denied("old")
                // The window may need a moment to open; after that the PC asks every two seconds.
                s.soTimeout = 25_000
            } catch (e: Exception) {
                close()
                throw e
            }
        }

        private fun write(b: ByteArray) = synchronized(s) { s.outputStream.write(b) }
        private fun say(o: JSONObject) = write(frame(o))

        fun control() = say(JSONObject().put("t", "control").put("on", Hands.live != null).put("can", Hands.AVAILABLE).put("typing", Build.VERSION.SDK_INT >= 33))

        fun bye() {
            runCatching {
                say(JSONObject().put("t", "bye"))
                // Hanging up at once could overtake the word; the window answers by closing.
                synchronized(flow) { if (trouble == null) flow.wait(800) }
            }
            close()
        }

        override fun close() {
            runCatching { s.close() }
        }

        fun start() {
            control()
            Thread({
                try {
                    while (true) read()
                } catch (e: Exception) {
                    synchronized(flow) {
                        trouble = if (e is IOException) e else IOException(e)
                        flow.notifyAll()
                    }
                    close() // frees a write that waits for a dead network
                }
            }, "reach-cast-read").start()
        }

        private fun read() {
            val n = input.readInt()
            if (n !in 1..MAX_MESSAGE) throw IOException("bad frame")
            val b = ByteArray(n).also(input::readFully)
            if (b[0].toInt() == ARRIVED_FRAME && n == 5) {
                synchronized(flow) {
                    arrived = maxOf(arrived, ByteBuffer.wrap(b, 1, 4).int)
                    flow.notifyAll()
                }
                return
            }
            if (b[0].toInt() != JSON_FRAME) return
            val m = JSONObject(String(b, 1, n - 1))
            when (m.optString("t")) {
                "ping" -> {
                    if (!worked) {
                        worked = true
                        s.soTimeout = 8000
                        main.post { if (!over) Casting.state = Casting.State.On }
                    }
                    say(PONG)
                }
                "error" -> throw Denied(m.optString("why"))
                "stop" -> throw Denied("stop")
                "key" -> synchronized(flow) { fresh = true; flow.notifyAll() }
                else -> main.post {
                    if (!over && Hands.live?.obey(m) == false) Thread { runCatching { say(JSONObject().put("t", "nofield")) } }.start()
                }
            }
        }

        /** Sends the screen until the connection ends. */
        fun pictures(p: MediaProjection) {
            val screen = getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY)
            while (true) {
                val real = Point().also { @Suppress("DEPRECATION") screen.getRealSize(it) }
                say(JSONObject().put("t", "size").put("width", real.x).put("height", real.y))
                val codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
                var surface: Surface? = null
                try {
                    val (w, h) = if (plain) Casting.fit(real.x, real.y, 16, 16)
                    else codec.codecInfo.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_AVC).videoCapabilities.let {
                        Casting.fit(real.x, real.y, maxOf(2, it.widthAlignment), maxOf(2, it.heightAlignment))
                    }
                    try {
                        codec.configure(format(w, h), null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
                        surface = codec.createInputSurface()
                        codec.start()
                    } catch (e: Exception) {
                        // Some encoders refuse a wish instead of ignoring it.
                        if (plain) throw e
                        plain = true
                        continue
                    }
                    aim(p, w, h, surface)
                    drain(codec) {
                        val now = Point().also { @Suppress("DEPRECATION") screen.getRealSize(it) }
                        now == real
                    }
                } finally {
                    runCatching { display?.surface = null }
                    runCatching { codec.stop() }
                    codec.release()
                    surface?.release()
                }
            }
        }

        private fun aim(p: MediaProjection, w: Int, h: Int, to: Surface) {
            val dpi = resources.displayMetrics.densityDpi
            val d = display
            if (d == null) {
                display = p.createVirtualDisplay("Reach", w, h, dpi, DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, to, null, main)
                    ?: throw IllegalStateException("no display")
            } else {
                d.resize(w, h, dpi)
                d.surface = to
            }
        }

        /** Returns when a new encoder is needed: the phone was turned, or the PC lost the thread. */
        private fun drain(codec: MediaCodec, same: () -> Boolean) {
            val info = MediaCodec.BufferInfo()
            var head = ByteArray(0)
            var look = 0L
            val began = now()
            synchronized(flow) { fresh = false }
            while (true) {
                synchronized(flow) {
                    // While the PC is behind, the encoder waits and Android skips pictures.
                    if (trouble == null && sent - arrived >= AHEAD) flow.wait(200)
                    trouble?.let { throw it }
                    if (fresh && now() - began > 1000) return
                }
                if (now() - look > 200) {
                    look = now()
                    if (!same()) return
                }
                if (synchronized(flow) { sent - arrived >= AHEAD }) continue
                val i = codec.dequeueOutputBuffer(info, 50_000)
                if (i < 0) continue
                val data = codec.getOutputBuffer(i)!!
                data.position(info.offset).limit(info.offset + info.size)
                if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) {
                    head = ByteArray(info.size).also(data::get)
                } else if (info.size > 0) {
                    val key = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
                    val front = if (key) head.size else 0
                    val b = ByteBuffer.allocate(10 + front + info.size)
                    b.putInt(6 + front + info.size).put(PICTURE_FRAME.toByte()).put(if (key) 1 else 0).putInt(++sent)
                    if (key) b.put(head)
                    b.put(data)
                    write(b.array())
                }
                codec.releaseOutputBuffer(i, false)
            }
        }

        private fun format(w: Int, h: Int) = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, w, h).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, 8_000_000)
            setInteger(MediaFormat.KEY_FRAME_RATE, if (plain) 30 else 60)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 3600)
            if (plain) return@apply
            // Sharpens a screen that stopped moving.
            setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 100_000)
            setInteger(MediaFormat.KEY_PRIORITY, 0)
            setInteger(MediaFormat.KEY_LATENCY, 1)
            if (Build.VERSION.SDK_INT >= 29) setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
        }
    }

    private fun note(): Notification {
        val open = PendingIntent.getActivity(this, 1, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val stop = PendingIntent.getService(this, 1, Intent(this, CastService::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.ic_screen).setContentTitle("This phone is showing on the PC")
            .setContentIntent(open).setOngoing(true).addAction(Notification.Action.Builder(null, "Stop", stop).build()).build()
    }

    private fun now() = SystemClock.elapsedRealtime()

    companion object {
        const val ANSWER = "answer"
        const val STOP = "stop"
        private const val CHANNEL = "casting"
        private const val NOTE = 3
        private const val PICTURE_FRAME = 10
        private const val ARRIVED_FRAME = 13
        private const val MAX_MESSAGE = 256 * 1024
        /** Pictures on their way at most. */
        private const val AHEAD = 4
        private val PONG = JSONObject().put("t", "pong")
    }
}
