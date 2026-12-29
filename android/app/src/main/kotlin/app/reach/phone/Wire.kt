package app.reach.phone

import org.json.JSONObject
import java.io.DataInputStream
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.concurrent.ExecutionException
import java.util.concurrent.ExecutorCompletionService
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509TrustManager

/** The PC answered, but not with the certificate from the QR code. */
class WrongPc : IOException("certificate does not match")

class Denied(val why: String) : IOException("denied: $why")

const val JSON_FRAME = 1
const val MOVE_FRAME = 2
const val SCROLL_FRAME = 3
const val PLACE_FRAME = 4

fun frame(kind: Int, body: ByteArray): ByteArray =
    ByteBuffer.allocate(5 + body.size).putInt(body.size + 1).put(kind.toByte()).put(body).array()

fun frame(o: JSONObject) = frame(JSON_FRAME, o.toString().toByteArray())

private const val MAX_REPLY = 1024 * 1024

fun DataInputStream.readJson(): JSONObject {
    while (true) {
        val n = readInt()
        if (n !in 1..MAX_REPLY) throw IOException("bad frame")
        val b = ByteArray(n).also { readFully(it) }
        if (b[0].toInt() == JSON_FRAME) return JSONObject(String(b, 1, n - 1))
    }
}

/** Trusts exactly one certificate: the one whose fingerprint was in the QR code. */
@Suppress("CustomX509TrustManager")
private class Pinned(private val fingerprint: String) : X509TrustManager {
    override fun checkServerTrusted(chain: Array<X509Certificate>, type: String) {
        val sum = MessageDigest.getInstance("SHA-256").digest(chain[0].encoded)
        val got = java.util.Base64.getUrlEncoder().withoutPadding().encodeToString(sum)
        if (got != fingerprint) throw CertificateException("pin")
    }
    override fun checkClientTrusted(chain: Array<X509Certificate>, type: String) = throw CertificateException()
    override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
}

object Dial {
    private const val WAIT_MS = 5000

    /** Tries every known address at once and keeps the first one that is really this PC. */
    fun open(addrs: List<String>, port: Int, fingerprint: String): Pair<SSLSocket, String> {
        val pool = Executors.newFixedThreadPool(addrs.size.coerceIn(1, 8))
        val race = ExecutorCompletionService<Pair<SSLSocket, String>>(pool)
        addrs.forEach { a -> race.submit { secure(a, port, fingerprint) to a } }
        var worst: Throwable = IOException("no answer")
        var winner: Pair<SSLSocket, String>? = null
        try {
            for (i in addrs.indices) {
                val done = race.poll(WAIT_MS * 2L, TimeUnit.MILLISECONDS) ?: break
                try {
                    winner = done.get()
                    break
                } catch (e: ExecutionException) {
                    if (worst !is WrongPc) worst = e.cause ?: e
                }
            }
        } finally {
            // Whoever finishes later must not leave a socket open.
            val left = addrs.size
            pool.shutdown()
            Thread {
                repeat(left) {
                    val late = race.poll(WAIT_MS * 2L, TimeUnit.MILLISECONDS) ?: return@Thread
                    runCatching { late.get() }.getOrNull()?.let { if (it !== winner) runCatching { it.first.close() } }
                }
            }.apply { isDaemon = true }.start()
        }
        return winner ?: throw worst
    }

    private fun secure(host: String, port: Int, fingerprint: String): SSLSocket {
        val raw = Socket()
        try {
            raw.tcpNoDelay = true
            raw.connect(InetSocketAddress(host, port), WAIT_MS)
            raw.soTimeout = WAIT_MS
            val tls = SSLContext.getInstance("TLS").apply { init(null, arrayOf(Pinned(fingerprint)), null) }
            val s = tls.socketFactory.createSocket(raw, host, port, true) as SSLSocket
            try {
                s.startHandshake()
            } catch (e: IOException) {
                throw if (generateSequence<Throwable>(e) { it.cause }.any { it is CertificateException }) WrongPc() else e
            }
            return s
        } catch (e: Exception) {
            runCatching { raw.close() }
            throw e
        }
    }

    fun pair(code: PairCode, phoneName: String): Pc {
        val (s, via) = open(code.addrs, code.port, code.fingerprint)
        s.use {
            it.outputStream.write(frame(JSONObject().put("t", "pair").put("token", code.token).put("name", phoneName)))
            val r = DataInputStream(it.inputStream).readJson()
            if (r.getString("t") != "paired") throw Denied(r.optString("why"))
            val pc = r.getJSONObject("pc")
            return Pc(
                r.getString("id"), r.getString("key"), pc.getString("name"), code.port, code.fingerprint,
                (listOf(via) + code.addrs + pc.strings("addrs")).distinct(), pc.strings("macs"),
            )
        }
    }
}

/** One live session. Writes happen on their own thread, so touch never waits for the network. */
class Session(private val pc: Pc, private val events: Events) {
    interface Events {
        /** [info] is everything the PC says about itself. */
        fun up(pc: Pc, info: JSONObject)
        fun message(m: JSONObject)
        fun down(why: Throwable?)
    }

    private val lock = Object()
    private val queue = ArrayDeque<ByteArray>()
    private var dx = 0
    private var dy = 0
    @Volatile private var socket: SSLSocket? = null
    @Volatile private var over = false

    fun start() = apply { Thread(::run, "reach-read").start() }

    private fun run() {
        var why: Throwable? = null
        try {
            val (s, via) = Dial.open(pc.addrs, pc.port, pc.fingerprint)
            socket = s
            if (over) return
            val input = DataInputStream(s.inputStream.buffered())
            s.outputStream.write(frame(JSONObject().put("t", "hello").put("id", pc.id).put("key", pc.key)))
            val hi = input.readJson()
            if (hi.getString("t") != "welcome") throw Denied(hi.optString("why"))
            val now = hi.getJSONObject("pc")
            s.soTimeout = 15_000 // the PC answers a ping every 5 seconds
            Thread(::write, "reach-write").start()
            events.up(
                pc.copy(
                    name = now.getString("name"),
                    addrs = (listOf(via) + pc.addrs + now.strings("addrs")).distinct().take(8),
                    macs = now.strings("macs").ifEmpty { pc.macs },
                ),
                now,
            )
            while (true) events.message(input.readJson())
        } catch (e: Exception) {
            why = e
        } finally {
            val wanted = over
            close()
            events.down(if (wanted) null else why)
        }
    }

    private fun write() {
        val ping = frame(JSONObject().put("t", "ping"))
        // By the clock, not only when idle: the PC answers nothing but pings, and
        // without an answer for 15 seconds the reader takes the PC for gone.
        var pingAt = now() + PING_MS
        try {
            while (!over) {
                val next = synchronized(lock) {
                    val left = pingAt - now()
                    if (queue.isEmpty() && dx == 0 && dy == 0 && left > 0) lock.wait(left)
                    if (over) return
                    if (now() >= pingAt) {
                        pingAt = now() + PING_MS
                        ping
                    } else {
                        queue.removeFirstOrNull() ?: takeMove()
                    }
                } ?: continue
                socket?.outputStream?.write(next)
            }
        } catch (_: IOException) {
            close() // the reader notices and reports it
        }
    }

    /** Moves that pile up while the network is busy are sent as one. */
    fun move(x: Int, y: Int) = synchronized(lock) {
        dx += x
        dy += y
        lock.notify()
    }

    fun send(b: ByteArray) = synchronized(lock) {
        // Moves made before this click must land before it.
        takeMove()?.let(queue::add)
        queue.add(b)
        lock.notify()
    }

    private fun takeMove(): ByteArray? {
        if (dx == 0 && dy == 0) return null
        val b = pair(MOVE_FRAME, dx, dy)
        dx = 0
        dy = 0
        return b
    }

    fun close() {
        over = true
        synchronized(lock) { lock.notifyAll() }
        val s = socket
        // Closing TLS can write to the network, which Android forbids on the UI thread.
        if (s != null) Thread { runCatching { s.close() } }.start()
    }

    private fun now() = System.nanoTime() / 1_000_000

    companion object {
        private const val PING_MS = 5000L

        fun pair(kind: Int, a: Int, b: Int): ByteArray {
            fun fit(v: Int) = v.coerceIn(-32768, 32767)
            return raw(kind, fit(a), fit(b))
        }

        fun place(x: Int, y: Int) = raw(PLACE_FRAME, x.coerceIn(0, 65535), y.coerceIn(0, 65535))

        private fun raw(kind: Int, a: Int, b: Int) =
            frame(kind, ByteBuffer.allocate(4).putShort(a.toShort()).putShort(b.toShort()).array())
    }
}
