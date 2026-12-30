package app.reach.phone

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import org.json.JSONArray
import org.json.JSONObject
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** A paired PC and everything needed to reach, trust and wake it. */
data class Pc(
    val id: String,
    val key: String,
    val name: String,
    val port: Int,
    val fingerprint: String,
    val addrs: List<String>,
    val macs: List<String>,
    /** Set while the PC may be used from outside home. */
    val far: FarAddress? = null,
) {
    fun json() = JSONObject()
        .put("id", id).put("key", key).put("name", name).put("port", port).put("f", fingerprint)
        .put("addrs", JSONArray(addrs)).put("macs", JSONArray(macs))
        .put("far", far?.let { JSONObject().put("id", it.id).put("relay", it.relay) })

    companion object {
        fun of(o: JSONObject) = Pc(
            o.getString("id"), o.getString("key"), o.getString("name"), o.getInt("port"),
            o.getString("f"), o.strings("addrs"), o.strings("macs"),
            far(o),
        )

        /** What the PC says about being used from outside; null when that is off. */
        fun far(o: JSONObject): FarAddress? = o.optJSONObject("far")?.let { f ->
            f.optString("id").takeIf { it.isNotEmpty() }?.let { FarAddress(it, f.optString("relay")) }
        }
    }
}

fun JSONObject.strings(key: String): List<String> =
    optJSONArray(key)?.let { a -> List(a.length()) { a.getString(it) } } ?: emptyList()

/** What the QR code says: where the PC is, which certificate is really it, and a one-time code. */
data class PairCode(val addrs: List<String>, val port: Int, val fingerprint: String, val token: String) {
    companion object {
        fun parse(text: String): PairCode? {
            val query = text.trim().removePrefix("reach://pair?").takeIf { it != text.trim() } ?: return null
            val q = query.split('&').associate { it.substringBefore('=') to it.substringAfter('=', "") }
            val port = q["p"]?.toIntOrNull()?.takeIf { it in 1..65535 } ?: return null
            val addrs = q["a"].orEmpty().split(',').filter { it.isNotBlank() }
            val print = q["f"].orEmpty()
            val token = q["t"].orEmpty()
            if (q["v"] != "1" || addrs.isEmpty() || print.length != 43 || token.isEmpty()) return null
            return PairCode(addrs, port, print, token)
        }
    }
}

/** Keeps the paired PC on the phone, encrypted with a key the Android keystore never gives out. */
class Vault(context: Context) {
    private val prefs = context.getSharedPreferences("reach", Context.MODE_PRIVATE)

    var speed: Float
        get() = prefs.getFloat("speed", 1f)
        set(v) = prefs.edit().putFloat("speed", v).apply()

    var quality: Quality
        get() = Quality.entries.firstOrNull { it.name == prefs.getString("quality", null) } ?: Quality.Sharp
        set(v) = prefs.edit().putString("quality", v.name).apply()

    /** Whether the PC's sound plays on this phone while connected. */
    var listen: Boolean
        get() = prefs.getBoolean("listen", false)
        set(v) = prefs.edit().putBoolean("listen", v).apply()

    /** Whether the PC's screen is shown while connected. */
    var watch: Boolean
        get() = prefs.getBoolean("watch", true)
        set(v) = prefs.edit().putBoolean("watch", v).apply()

    fun load(): Pc? = try {
        prefs.getString("pc", null)?.let { Pc.of(JSONObject(String(open(it)))) }
    } catch (_: Exception) {
        null // Unreadable, for example after a restore to another phone: pair again.
    }

    fun save(pc: Pc?) {
        if (pc == null) return prefs.edit().remove("pc").apply()
        prefs.edit().putString("pc", seal(pc.json().toString().toByteArray())).apply()
    }

    /** This phone's secret and public key for reaching the PC from outside. */
    var farKey: Pair<ByteArray, String>?
        get() = try {
            prefs.getString("far", null)?.let(::open)?.let { it.copyOf(32) to String(it, 32, it.size - 32) }
        } catch (_: Exception) {
            null
        }
        set(v) = prefs.edit().putString("far", v?.let { seal(it.first + it.second.toByteArray()) }).apply()

    private fun open(sealed: String): ByteArray {
        val b = Base64.decode(sealed, Base64.NO_WRAP)
        val c = Cipher.getInstance(MODE)
        c.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, b, 0, 12))
        return c.doFinal(b, 12, b.size - 12)
    }

    private fun seal(plain: ByteArray): String {
        val c = Cipher.getInstance(MODE)
        c.init(Cipher.ENCRYPT_MODE, key())
        return Base64.encodeToString(c.iv + c.doFinal(plain), Base64.NO_WRAP)
    }

    private fun key(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
            .apply { init(spec) }.generateKey()
    }

    private companion object {
        const val ALIAS = "reach"
        const val MODE = "AES/GCM/NoPadding"
    }
}
