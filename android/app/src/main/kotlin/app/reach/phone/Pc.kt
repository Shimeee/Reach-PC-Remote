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
) {
    fun json() = JSONObject()
        .put("id", id).put("key", key).put("name", name).put("port", port).put("f", fingerprint)
        .put("addrs", JSONArray(addrs)).put("macs", JSONArray(macs))

    companion object {
        fun of(o: JSONObject) = Pc(
            o.getString("id"), o.getString("key"), o.getString("name"), o.getInt("port"),
            o.getString("f"), o.strings("addrs"), o.strings("macs"),
        )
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
        prefs.getString("pc", null)?.let { saved ->
            val b = Base64.decode(saved, Base64.NO_WRAP)
            val c = Cipher.getInstance(MODE)
            c.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, b, 0, 12))
            Pc.of(JSONObject(String(c.doFinal(b, 12, b.size - 12))))
        }
    } catch (_: Exception) {
        null // Unreadable, for example after a restore to another phone: pair again.
    }

    fun save(pc: Pc?) {
        if (pc == null) return prefs.edit().remove("pc").apply()
        val c = Cipher.getInstance(MODE)
        c.init(Cipher.ENCRYPT_MODE, key())
        val sealed = c.iv + c.doFinal(pc.json().toString().toByteArray())
        prefs.edit().putString("pc", Base64.encodeToString(sealed, Base64.NO_WRAP)).apply()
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
