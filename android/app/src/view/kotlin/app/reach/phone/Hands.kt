package app.reach.phone

import org.json.JSONObject

/**
 * Control from the PC needs an accessibility service. Google Play Protect refuses to
 * install apps from outside the store that have one, so this variant only shows the
 * screen. The variant `control` has the real thing.
 */
class Hands private constructor() {
    @Suppress("UNUSED_PARAMETER")
    fun obey(m: JSONObject) = true
    fun letGo() = Unit

    companion object {
        const val AVAILABLE = false
        val live: Hands? = null
        var changed: (() -> Unit)? = null
    }
}
