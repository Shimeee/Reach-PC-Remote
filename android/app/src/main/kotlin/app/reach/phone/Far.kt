package app.reach.phone

import android.app.Application
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import computer.iroh.BiStream
import computer.iroh.Connection
import computer.iroh.Endpoint
import computer.iroh.EndpointAddr
import computer.iroh.EndpointBuilder
import computer.iroh.EndpointId
import computer.iroh.IrohAndroid
import computer.iroh.SecretKey
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.security.SecureRandom
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

class App : Application() {
    override fun onCreate() {
        super.onCreate()
        Far.app = this
    }
}

/** Where the PC is found from outside home: its public key, and the relay server it waits at. */
data class FarAddress(val id: String, val relay: String)

/** How this phone reaches the PC from outside: straight, or through a slow relay server. */
enum class Way { Direct, Relay }

/**
 * The tunnel to the PC from outside home. Both sides know each other by public key (iroh), meet at
 * a relay server and look for a direct way from there. Everything the app says to the PC runs
 * inside, with the same encryption as at home, so neither the relay nor the tunnel can read it.
 */
object Far {
    lateinit var app: Application
    private val ALPN = "reach/1".toByteArray()
    private const val RELAY_BYTES_PER_SECOND = 20_000
    private const val IDLE_SECONDS = 15L

    private val lock = Any()
    private val making = Any()
    private val clock = Executors.newSingleThreadScheduledExecutor { Thread(it, "reach-far-idle").apply { isDaemon = true } }
    private var endpoint: Endpoint? = null
    private var watcher: ConnectivityManager.NetworkCallback? = null
    @Volatile private var conn: Connection? = null
    private var target: FarAddress? = null
    private var users = 0
    private var closing: ScheduledFuture<*>? = null

    private val networks get() = app.getSystemService(ConnectivityManager::class.java)

    /** Whether this phone is on a network the PC could be on too. */
    fun onLocalNetwork(): Boolean {
        val c = networks.getNetworkCapabilities(networks.activeNetwork) ?: return false
        return c.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) || c.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)
    }

    /** This phone's public key, which the PC learns while the phone is at home. */
    fun myId(vault: Vault): String {
        // Never waits for `lock`: that is held while the tunnel searches, and a
        // greeting at home must not hang on the internet.
        vault.farKey?.let { return it.second }
        return synchronized(making) {
            vault.farKey?.let { return it.second }
            load()
            val secret = ByteArray(32).also(SecureRandom()::nextBytes)
            val id = SecretKey.fromBytes(secret).public().toString()
            vault.farKey = secret to id
            id
        }
    }

    /** How the open tunnel goes, or null without one. */
    fun way(): Way? = try {
        conn?.paths()?.let { p -> if (p.any { it.isSelected && it.isIp }) Way.Direct else Way.Relay }
    } catch (_: Exception) {
        null
    }

    /** One more stream through the tunnel, looking like a plain socket. Streams of a higher [rank] go first. */
    fun open(to: FarAddress, rank: Int): Socket {
        if (networks.activeNetwork == null) throw IOException("no network")
        try {
            val c = synchronized(lock) {
                closing?.cancel(false)
                users++
                try { connect(to) } catch (e: Throwable) { left(); throw e }
            }
            try {
                val s = runBlocking { withTimeout(8_000) { c.openBi() } }
                runBlocking { s.send().setPriority(rank) }
                return bridge(c, s)
            } catch (e: Throwable) {
                // Dead, but nobody told us yet.
                runCatching { c.close(0, ByteArray(0)) }
                left()
                throw e
            }
        } catch (e: IOException) {
            throw e
        } catch (e: Throwable) {
            // Also a phone whose processor the library was not made for.
            throw IOException("far", e)
        }
    }

    private val loaded by lazy { IrohAndroid.installAndroidContext(app) }
    private fun load() = loaded

    private fun connect(to: FarAddress): Connection {
        conn?.takeIf { target == to && it.closeReason() == null }?.let { return it }
        load()
        return runBlocking {
            val e = endpoint ?: withTimeout(10_000) {
                val key = Vault(app).farKey ?: throw IOException("no key yet")
                EndpointBuilder().apply { applyN0(); secretKey(key.first) }.bind()
            }.also { endpoint = it; watch(it) }
            val there = EndpointAddr(EndpointId.fromString(to.id), to.relay.ifEmpty { null }, emptyList())
            withTimeout(15_000) { e.connect(there, ALPN) }.also { conn = it; target = to }
        }
    }

    /** From Wi-Fi to mobile data and back: the tunnel moves along. */
    private fun watch(e: Endpoint) {
        val w = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(n: Network) = tell()
            override fun onLost(n: Network) = tell()
            private fun tell() { clock.execute { runCatching { runBlocking { withTimeout(5_000) { e.networkChange() } } } } }
        }
        networks.registerDefaultNetworkCallback(w)
        watcher = w
    }

    private fun left() = synchronized(lock) {
        users--
        if (users > 0) return@synchronized
        closing?.cancel(false)
        closing = clock.schedule(::shut, IDLE_SECONDS, TimeUnit.SECONDS)
    }

    private fun shut() = synchronized(lock) {
        if (users > 0) return@synchronized
        watcher?.let { w -> runCatching { networks.unregisterNetworkCallback(w) } }
        runCatching { conn?.close(0, ByteArray(0)) }
        val e = endpoint
        watcher = null
        conn = null
        endpoint = null
        if (e != null) runCatching {
            runBlocking { withTimeout(5_000) { e.shutdown() } }
            e.close()
        }
    }

    /** A socket pair inside this phone, because encryption on Android only sits on real sockets. */
    private fun bridge(c: Connection, s: BiStream): Socket {
        val mine = Socket()
        val other = ServerSocket().use { door ->
            // What waits in here already counts as sent.
            door.receiveBufferSize = 32 * 1024
            door.bind(InetSocketAddress(InetAddress.getLoopbackAddress(), 0), 4)
            mine.sendBufferSize = 64 * 1024
            mine.connect(door.localSocketAddress, 2000)
            door.soTimeout = 2000
            // Another app could knock at this moment too.
            var got = door.accept()
            while (got.port != mine.localPort) {
                got.close()
                got = door.accept()
            }
            got
        }
        other.tcpNoDelay = true
        val half = AtomicBoolean()
        fun over() { if (!half.compareAndSet(false, true)) left() }
        Thread({
            val send = s.send()
            try {
                val b = ByteArray(32 * 1024)
                val from = other.getInputStream()
                runBlocking {
                    while (true) {
                        val slow = way() == Way.Relay
                        val n = from.read(b, 0, if (slow) 4096 else b.size)
                        if (n < 0) break
                        send.writeAll(b.copyOf(n))
                        // More than a relay passes would queue up, and clicks behind it.
                        if (slow && n > 1024) Thread.sleep(n * 1000L / RELAY_BYTES_PER_SECOND)
                    }
                    send.finish()
                    withTimeout(3_000) { s.recv().stop(0uL) }
                }
            } catch (_: Exception) {
                // The other half notices as well.
            } finally {
                runCatching { other.close() }
                over()
            }
        }, "reach-far-up").start()
        Thread({
            val recv = s.recv()
            try {
                val to = other.getOutputStream()
                runBlocking {
                    while (true) {
                        val b = recv.read(64u * 1024u)
                        if (b.isEmpty()) break
                        to.write(b)
                    }
                }
                other.shutdownOutput()
            } catch (_: Exception) {
                runCatching { other.close() }
            } finally {
                over()
            }
        }, "reach-far-down").start()
        return mine
    }
}
