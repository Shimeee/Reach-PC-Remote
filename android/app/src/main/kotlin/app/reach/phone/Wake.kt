package app.reach.phone

import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.NetworkInterface

/** Turns the PC on: a "magic packet" its network card listens for while the PC is off. */
object Wake {
    fun packet(mac: String): ByteArray {
        val m = mac.split(':', '-').map { it.toInt(16).toByte() }
        require(m.size == 6)
        return ByteArray(102) { if (it < 6) 0xFF.toByte() else m[(it - 6) % 6] }
    }

    /** Returns false when nothing could be sent, for example without Wi-Fi. */
    fun send(macs: List<String>, addrs: List<String>): Boolean {
        val targets = buildSet<InetAddress> {
            add(InetAddress.getByName("255.255.255.255"))
            NetworkInterface.getNetworkInterfaces()?.asSequence().orEmpty()
                .filter { runCatching { it.isUp && !it.isLoopback }.getOrDefault(false) }
                .flatMap { it.interfaceAddresses }
                .mapNotNullTo(this) { it.broadcast }
            // Straight to its last address too: some routers hold back broadcasts.
            addrs.mapNotNullTo(this) { runCatching { InetAddress.getByName(it) }.getOrNull() }
        }
        var sent = false
        DatagramSocket().use { s ->
            s.broadcast = true
            repeat(4) { round ->
                if (round > 0) Thread.sleep(150)
                for (mac in macs) {
                    val p = packet(mac)
                    for (t in targets) for (port in intArrayOf(9, 7)) {
                        sent = runCatching { s.send(DatagramPacket(p, p.size, t, port)) }.isSuccess || sent
                    }
                }
            }
        }
        return sent
    }
}
