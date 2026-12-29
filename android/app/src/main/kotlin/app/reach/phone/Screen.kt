package app.reach.phone

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import android.view.Surface
import android.view.TextureView
import android.widget.FrameLayout
import org.json.JSONObject
import java.io.DataInputStream
import java.io.IOException
import java.nio.ByteBuffer
import javax.net.ssl.SSLSocket
import kotlin.math.roundToInt

enum class Quality(val label: String, val height: Int, val fps: Int, val kbps: Int) {
    Sharp("Best", 1080, 60, 16_000),
    Balanced("Balanced", 1080, 30, 6_000),
    Saver("Data saver", 720, 20, 1_500),
}

/** Receives the PC's screen on its own connection and draws it on a surface. */
class ScreenLink(private val pc: Pc, private val quality: Quality, private val surface: Surface, private val events: Events) {
    /** Called on the network thread. */
    interface Events {
        fun size(width: Int, height: Int)
        fun waiting()
        fun shown()
        fun pointer(x: Int, y: Int, visible: Boolean)
        fun shape(b: Bitmap)
        fun ended(why: Throwable?)
    }

    @Volatile private var over = false
    @Volatile private var socket: SSLSocket? = null
    private var codec: MediaCodec? = null
    private var drain: Thread? = null

    fun start() = apply { Thread(::run, "reach-screen").start() }

    fun close() {
        over = true
        socket?.let { s -> Thread { runCatching { s.close() } }.start() }
    }

    private fun run() {
        var why: Throwable? = null
        try {
            val (s, _) = Dial.open(pc.addrs, pc.port, pc.fingerprint)
            socket = s
            if (over) return
            // The picture is only current if little of it waits in buffers.
            s.receiveBufferSize = 256 * 1024
            val want = JSONObject().put("height", quality.height).put("fps", quality.fps).put("kbps", quality.kbps)
            val out = s.outputStream
            out.write(frame(JSONObject().put("t", "hello").put("id", pc.id).put("key", pc.key).put("role", "screen").put("screen", want)))
            val input = DataInputStream(s.inputStream.buffered(64 * 1024))
            val hi = input.readJson()
            if (hi.getString("t") != "welcome") throw Denied(hi.optString("why"))
            if (!hi.getJSONObject("pc").optBoolean("screen")) throw Denied("old")
            s.soTimeout = 15_000
            var pingAt = SystemClock.elapsedRealtime()
            while (!over) {
                val n = input.readInt()
                if (n !in 1..MAX_FRAME) throw IOException("bad frame")
                val b = ByteArray(n).also(input::readFully)
                when (b[0].toInt()) {
                    JSON_FRAME -> told(JSONObject(String(b, 1, n - 1)))
                    VIDEO_FRAME -> {
                        decode(b)
                        out.write(frame(ACK_FRAME, b.copyOfRange(2, 6)))
                    }
                    POINTER_FRAME -> ByteBuffer.wrap(b, 1, 5).let { events.pointer(it.short.toInt(), it.short.toInt(), it.get() != 0.toByte()) }
                    SHAPE_FRAME -> events.shape(picture(b))
                }
                val now = SystemClock.elapsedRealtime()
                if (now >= pingAt) {
                    pingAt = now + 4000
                    out.write(PING)
                }
            }
        } catch (e: Exception) {
            why = e
        } finally {
            val wanted = over
            over = true
            stopCodec()
            runCatching { socket?.close() }
            events.ended(if (wanted) null else why)
        }
    }

    private fun told(m: JSONObject) {
        if (m.optString("t") != "screen") return
        if (m.optString("state") != "on") return events.waiting()
        stopCodec()
        val f = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, m.getInt("w"), m.getInt("h"))
        f.setInteger(MediaFormat.KEY_PRIORITY, 0)
        f.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, MAX_FRAME)
        if (Build.VERSION.SDK_INT >= 30) f.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
        val c = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
        codec = c
        c.configure(f, surface, null, 0)
        c.start()
        events.size(m.getInt("sw"), m.getInt("sh"))
        drain = Thread({ show(c) }, "reach-show").apply { start() }
    }

    private fun decode(b: ByteArray) {
        val c = codec ?: return
        while (!over) {
            val i = c.dequeueInputBuffer(10_000)
            if (i < 0) continue
            c.getInputBuffer(i)!!.apply { clear(); put(b, VIDEO_HEAD, b.size - VIDEO_HEAD) }
            c.queueInputBuffer(i, 0, b.size - VIDEO_HEAD, System.nanoTime() / 1000, 0)
            return
        }
    }

    private fun show(c: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        var first = true
        try {
            while (!over && codec === c) {
                val i = c.dequeueOutputBuffer(info, 20_000)
                if (i < 0) continue
                c.releaseOutputBuffer(i, true)
                if (first) events.shown()
                first = false
            }
        } catch (_: IllegalStateException) {
            // stopped while waiting
        }
    }

    private fun stopCodec() {
        val c = codec ?: return
        codec = null
        runCatching { drain?.join(500) }
        runCatching { c.stop() }
        runCatching { c.release() }
    }

    private fun picture(b: ByteArray): Bitmap {
        val d = ByteBuffer.wrap(b, 1, b.size - 1)
        val w = d.short.toInt()
        val h = d.short.toInt()
        if (w !in 1..512 || h !in 1..512 || d.remaining() != w * h * 4) throw IOException("bad pointer")
        val px = IntArray(w * h) {
            val r = d.get().toInt() and 255
            val g = d.get().toInt() and 255
            val bl = d.get().toInt() and 255
            (d.get().toInt() and 255 shl 24) or (r shl 16) or (g shl 8) or bl
        }
        return Bitmap.createBitmap(px, w, h, Bitmap.Config.ARGB_8888)
    }

    private companion object {
        const val VIDEO_FRAME = 10
        const val POINTER_FRAME = 11
        const val SHAPE_FRAME = 12
        const val ACK_FRAME = 13
        const val VIDEO_HEAD = 6 // kind, key, number
        const val MAX_FRAME = 4 * 1024 * 1024
        val PING = frame(JSONObject().put("t", "ping"))
    }
}

/** The PC's picture with its pointer, enlarged and moved as [Glass] says. */
@SuppressLint("ViewConstructor")
class ScreenView(context: Context, out: Glass.Out, private val events: Events) : FrameLayout(context) {
    interface Events {
        /** The surface is ready to draw on, or gone (null). */
        fun surface(s: Surface?)
    }

    private val glass = Glass(resources.displayMetrics.density, out)
    private val texture = TextureView(context)
    private var fingers = emptyList<Touchpad.Finger>()
    private var pcWidth = 0
    private var pcHeight = 0
    private var arrow: Bitmap? = null
    private var arrowX = 0
    private var arrowY = 0
    private var arrowOn = false
    private val smooth = Paint(Paint.FILTER_BITMAP_FLAG)
    private val hold = Runnable {
        if (glass.tick(SystemClock.uptimeMillis())) performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
    }

    init {
        contentDescription = "PC screen"
        setWillNotDraw(false)
        addView(texture, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        texture.pivotX = 0f
        texture.pivotY = 0f
        texture.surfaceTextureListener = object : TextureView.SurfaceTextureListener {
            private var mine: Surface? = null
            override fun onSurfaceTextureAvailable(s: SurfaceTexture, w: Int, h: Int) {
                mine = Surface(s).also(events::surface)
            }
            override fun onSurfaceTextureSizeChanged(s: SurfaceTexture, w: Int, h: Int) = Unit
            override fun onSurfaceTextureUpdated(s: SurfaceTexture) = Unit
            override fun onSurfaceTextureDestroyed(s: SurfaceTexture): Boolean {
                events.surface(null)
                mine = null
                return true
            }
        }
    }

    override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
        super.onSizeChanged(w, h, ow, oh)
        glass.size(w.toFloat(), h.toFloat())
        place()
    }

    fun pcSize(w: Int, h: Int) { pcWidth = w; pcHeight = h; invalidate() }

    fun pointer(x: Int, y: Int, on: Boolean) { arrowX = x; arrowY = y; arrowOn = on; invalidate() }

    fun shape(b: Bitmap) { arrow = b; invalidate() }

    fun touch(now: List<Touchpad.Finger>, time: Long) {
        val first = fingers.isEmpty() && now.isNotEmpty()
        fingers = now
        glass.update(now, time)
        if (first) postDelayed(hold, Touchpad.HOLD_MS + 10)
        if (now.isEmpty()) removeCallbacks(hold)
        place()
    }

    fun cancel() {
        removeCallbacks(hold)
        fingers = emptyList()
        glass.cancel()
    }

    private fun place() {
        texture.scaleX = glass.zoom
        texture.scaleY = glass.zoom
        texture.translationX = glass.left
        texture.translationY = glass.top
        invalidate()
    }

    override fun dispatchDraw(c: Canvas) {
        super.dispatchDraw(c)
        val b = arrow ?: return
        if (!arrowOn || pcWidth == 0) return
        val s = width * glass.zoom / pcWidth
        // On a phone the real size would be a few dots: never smaller than a third of life size.
        val size = s.coerceAtLeast(resources.displayMetrics.density / 2.2f)
        val x = glass.left + arrowX * s
        val y = glass.top + arrowY * s
        c.drawBitmap(b, null, RectF(x, y, x + (b.width * size).roundToInt(), y + (b.height * size).roundToInt()), smooth)
    }

    override fun onDetachedFromWindow() {
        cancel()
        super.onDetachedFromWindow()
    }
}
