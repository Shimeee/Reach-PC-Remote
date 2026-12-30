package app.reach.phone

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Process
import org.json.JSONObject
import java.io.DataInputStream
import java.io.IOException
import java.nio.ByteBuffer
import javax.net.ssl.SSLSocket

/**
 * Evens out what Wi-Fi delivers in bursts. Holds back [start] pieces of 10 ms before playing,
 * and never lets more than [most] wait, so the sound stays close to the picture.
 */
class Jitter(private val start: Int = 8, private val most: Int = 30) {
    private val queue = ArrayDeque<ByteArray>()
    private var filling = true
    private var low = Int.MAX_VALUE
    private var played = 0

    @Synchronized fun add(b: ByteArray) {
        queue.add(b)
        if (queue.size > most) while (queue.size > start) queue.removeFirst()
    }

    /** The next piece, or null while there is nothing to play yet. */
    @Synchronized fun next(): ByteArray? {
        if (filling) {
            if (queue.size < start) return null
            filling = false
            low = Int.MAX_VALUE
            played = 0
        }
        val b = queue.removeFirstOrNull()
        if (b == null) {
            filling = true
            return null
        }
        low = minOf(low, queue.size)
        if (++played >= 200) {
            // Two seconds without ever needing the reserve: the phone's clock runs
            // slower than the PC's, or a burst left a delay behind.
            if (low >= start) queue.removeFirst()
            low = Int.MAX_VALUE
            played = 0
        }
        return b
    }
}

/** Plays what the PC plays. */
class SoundLink(context: Context, private val pc: Pc, private val ended: (Throwable?) -> Unit) {
    @Volatile private var over = false
    @Volatile private var quiet = false
    @Volatile private var socket: SSLSocket? = null
    @Volatile private var jitter = Jitter()
    private var unpack: Unpack? = null
    private val manager = context.getSystemService(AudioManager::class.java)
    private val kind = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build()
    // During a phone call the PC is silent here, and comes back afterwards.
    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN).setAudioAttributes(kind)
        .setOnAudioFocusChangeListener { quiet = it < 0 }.build()

    fun start() = apply {
        manager.requestAudioFocus(focus)
        Thread(::run, "reach-sound").start()
    }

    fun close() {
        if (over) return
        over = true
        manager.abandonAudioFocusRequest(focus)
        socket?.let { s -> Thread { runCatching { s.close() } }.start() }
    }

    private fun run() {
        var why: Throwable? = null
        try {
            val r = Dial.open(pc, rank = 2)
            val s = r.socket
            socket = s
            // The internet delivers less evenly, and less at all.
            val far = r.via == null
            if (far) jitter = Jitter(start = 20, most = 80)
            if (over) return
            val out = s.outputStream
            out.write(frame(JSONObject().put("t", "hello").put("id", pc.id).put("key", pc.key).put("role", "audio").put("codec", if (far) "aac" else "")))
            val input = DataInputStream(s.inputStream.buffered())
            val hi = input.readJson()
            if (hi.getString("t") != "welcome") throw Denied(hi.optString("why"))
            s.soTimeout = 15_000
            Thread(::play, "reach-play").start()
            val ping = frame(JSONObject().put("t", "ping"))
            var pingAt = 0L
            while (!over) {
                val n = input.readInt()
                if (n !in 1..64 * 1024) throw IOException("bad frame")
                val b = ByteArray(n).also(input::readFully)
                when (b[0].toInt()) {
                    SOUND_FRAME -> jitter.add(b)
                    AAC_FRAME -> (unpack ?: Unpack(jitter::add).also { unpack = it }).add(b)
                }
                val now = System.nanoTime() / 1_000_000
                if (now >= pingAt) {
                    pingAt = now + 4000
                    out.write(ping)
                }
            }
        } catch (e: Exception) {
            why = e
        } finally {
            val wanted = over
            close()
            unpack?.close()
            ended(if (wanted) null else why)
        }
    }

    private fun play() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
        val least = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_16BIT)
        val track = AudioTrack.Builder().setAudioAttributes(kind)
            .setAudioFormat(
                AudioFormat.Builder().setSampleRate(RATE).setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO).build(),
            )
            .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
            .setBufferSizeInBytes(maxOf(least, RATE * 4 / 25)).build()
        try {
            track.play()
            while (!over) {
                val b = jitter.next()
                if (b == null) Thread.sleep(4)
                else if (!quiet && track.write(b, 1, b.size - 1) < 0) return close()
            }
        } finally {
            runCatching { track.pause(); track.flush() }
            track.release()
        }
    }

    private companion object {
        const val SOUND_FRAME = 20
        const val AAC_FRAME = 21
        const val RATE = 48_000
    }
}

/** Collects samples and hands them on in pieces of 10 ms, which start with one byte for the kind of frame. */
class Pieces(private val out: (ByteArray) -> Unit) {
    private var piece = ByteArray(1 + SIZE)
    private var filled = 0

    fun add(b: ByteBuffer) {
        while (b.hasRemaining()) {
            val n = minOf(b.remaining(), SIZE - filled)
            b.get(piece, 1 + filled, n)
            filled += n
            if (filled == SIZE) {
                out(piece)
                piece = ByteArray(1 + SIZE)
                filled = 0
            }
        }
    }

    private companion object {
        const val SIZE = 480 * 4
    }
}

/** Turns the compressed sound back into samples. */
private class Unpack(out: (ByteArray) -> Unit) {
    private val pieces = Pieces(out)
    private val info = MediaCodec.BufferInfo()
    private var at = 0L
    private val codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_AUDIO_AAC).apply {
        val f = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_AAC, 48_000, 2)
        // AAC-LC, 48 kHz, stereo.
        f.setByteBuffer("csd-0", ByteBuffer.wrap(byteArrayOf(0x11, 0x90.toByte())))
        configure(f, null, null, 0)
        start()
    }

    /** [b] is a frame: its kind, then one packet. */
    fun add(b: ByteArray) {
        val i = codec.dequeueInputBuffer(20_000)
        if (i >= 0) {
            codec.getInputBuffer(i)!!.apply { clear(); put(b, 1, b.size - 1) }
            codec.queueInputBuffer(i, 0, b.size - 1, at, 0)
            at += 1024 * 1_000_000L / 48_000
        }
        while (true) {
            val o = codec.dequeueOutputBuffer(info, 0)
            if (o == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) continue
            if (o < 0) return
            codec.getOutputBuffer(o)!!.let { s ->
                s.position(info.offset).limit(info.offset + info.size)
                pieces.add(s)
            }
            codec.releaseOutputBuffer(o, false)
        }
    }

    fun close() {
        runCatching { codec.stop() }
        runCatching { codec.release() }
    }
}
