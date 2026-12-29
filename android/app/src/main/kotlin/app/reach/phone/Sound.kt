package app.reach.phone

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Process
import org.json.JSONObject
import java.io.DataInputStream
import java.io.IOException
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
    private val jitter = Jitter()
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
            val (s, _) = Dial.open(pc.addrs, pc.port, pc.fingerprint)
            socket = s
            if (over) return
            val out = s.outputStream
            out.write(frame(JSONObject().put("t", "hello").put("id", pc.id).put("key", pc.key).put("role", "audio")))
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
                if (b[0].toInt() == SOUND_FRAME) jitter.add(b)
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
        const val RATE = 48_000
    }
}
