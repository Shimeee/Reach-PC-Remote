package app.reach.phone

import android.app.Application
import android.graphics.Bitmap
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.view.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONArray
import org.json.JSONObject

enum class Link { Off, Trying, Waking, On }

/** The PC shuts down or sleeps at [at], on this phone's clock since it started. */
data class Planned(val action: String, val at: Long) {
    /** Its moment has come, or passed less than a minute ago. */
    fun isUp(now: Long) = now in at - 5_000..at + 60_000
    fun minutes(now: Long) = ((at - now + 59_999) / 60_000).coerceAtLeast(0)
}

class Shared(val files: List<android.net.Uri>, val text: String?)

/** Everything the screens show and do. State changes only on the main thread. */
class Remote(private val app: Application) {
    private val main = Handler(Looper.getMainLooper())
    private val vault = Vault(app)
    private var session: Session? = null
    private var giveUpAt = 0L
    @Volatile private var wakes = 0

    var pc by mutableStateOf(vault.load())
        private set
    var link by mutableStateOf(Link.Off)
        private set
    var notice by mutableStateOf<String?>(null)
    /** Set while connected from outside home. */
    var away by mutableStateOf<Way?>(null)
        private set
    private var connectedAway = false
    var pairing by mutableStateOf(false)
        private set
    var speed by mutableFloatStateOf(vault.speed)
        private set
    var quality by mutableStateOf(vault.quality)
        private set
    var watch by mutableStateOf(vault.watch)
        private set
    /** What to say in place of the picture, and the shape of the PC's screen. */
    var screenNote by mutableStateOf<String?>("Opening the screen…")
        private set
    var aspect by mutableFloatStateOf(16f / 9)
        private set
    private var screen: ScreenLink? = null
    var listen by mutableStateOf(vault.listen)
        private set
    private var sound: SoundLink? = null
    private val version = app.packageManager.getPackageInfo(app.packageName, 0).versionName.orEmpty()
    private var hasSound = false
    /** The PC's own volume from 0 to 1, null until it said so. */
    var volume by mutableStateOf<Float?>(null)
        private set
    var muted by mutableStateOf(false)
        private set
    private var volumeAt = 0L
    var planned by mutableStateOf<Planned?>(null)
        private set
    /** The last one, because the PC may report it done just before it goes. */
    private var latest: Planned? = null
    /** A restart or shutdown Windows only allows by force, waiting for a yes. */
    var force by mutableStateOf<String?>(null)
    private var asked = ""
    val browser = Browser { pc }
    val clip = Clip(app) { pc }
    var filesOpen by mutableStateOf(false)
        private set
    /** What another app shared, waiting for a yes. */
    var shared by mutableStateOf<Shared?>(null)
    /** Ctrl, Alt, Shift and Win stay armed until the next key. */
    val mods = mutableStateListOf<String>()

    fun changeSpeed(v: Float) {
        speed = v
        vault.speed = v
    }

    fun changeQuality(q: Quality) {
        quality = q
        vault.quality = q
    }

    fun toggleWatch() {
        watch = !watch
        vault.watch = watch
    }

    // ---- files ----

    fun showFiles(on: Boolean) {
        filesOpen = on
        if (!on) browser.reset()
    }

    /** After the owner said yes to what another app shared. */
    fun sendShared(s: Shared) {
        s.text?.let(clip::toPc)
        if (s.files.isNotEmpty()) {
            Transfers.send(app, s.files)
            showFiles(true)
        }
    }

    // ---- pairing ----

    fun pair(text: String) {
        val code = PairCode.parse(text)
        if (code == null) {
            notice = "That is not a Reach code. On the PC, open Reach and choose Pair a phone."
            return
        }
        if (pairing) return
        pairing = true
        notice = null
        val name = runCatching { Settings.Global.getString(app.contentResolver, "device_name") }.getOrNull()
            ?: android.os.Build.MODEL
        Thread {
            val result = runCatching { Dial.pair(code, name) }
            main.post {
                pairing = false
                result.onSuccess {
                    vault.save(it)
                    pc = it
                    connect()
                }.onFailure {
                    notice = when (it) {
                        is Denied -> "The PC did not accept this code. Codes work once and for 3 minutes; make a new one."
                        is WrongPc -> "Another device answered instead of your PC. Make a new code and try again."
                        else -> "The PC did not answer. Check that this phone is on the same network as the PC."
                    }
                }
            }
        }.start()
    }

    fun forget() {
        disconnect()
        Casting.stop(app)
        Casting.notice = null
        Transfers.dropAll()
        browser.reset()
        vault.save(null)
        pc = null
    }

    // ---- connection ----

    fun connect() = begin(Link.Trying, 8_000)

    fun wake() {
        val target = pc ?: return
        if (!Far.onLocalNetwork()) {
            notice = "Turning the PC on works only at home: this phone has to be on the same network."
            return
        }
        begin(Link.Waking, 180_000)
        val mine = ++wakes
        Thread {
            var first = true
            // Again and again until the PC answers: one sent while it is still
            // shutting down, or while its network link comes back, is lost.
            while (link == Link.Waking && mine == wakes) {
                val sent = runCatching { Wake.send(target.macs, target.addrs) }.getOrDefault(false)
                if (first && !sent) main.post {
                    disconnect()
                    notice = "Could not send the power-on signal. Is Wi-Fi on?"
                }
                first = false
                Thread.sleep(3000)
            }
        }.start()
    }

    private fun begin(how: Link, forMs: Long) {
        if (pc == null) return
        session?.close()
        notice = null
        link = how
        giveUpAt = now() + forMs
        dial()
    }

    fun disconnect() {
        link = Link.Off
        force = null
        mods.clear()
        main.removeCallbacksAndMessages(null)
        closeSound()
        session?.close()
        session = null
        away = null
    }

    private fun dial() {
        val target = pc ?: return
        lateinit var mine: Session
        // Late news from a session that was already replaced is ignored.
        fun ui(f: () -> Unit) = main.post { if (session === mine) f() }
        // Waking works only at home, and there the search over the internet would hold it up.
        val far = link != Link.Waking
        val id = { runCatching { Far.myId(vault) }.getOrDefault("") }
        mine = Session(target, id, far, object : Session.Events {
            override fun up(pc: Pc, info: JSONObject, away: Boolean) {
                ui {
                    this@Remote.pc = pc
                    vault.save(pc)
                    link = Link.On
                    connectedAway = away
                    seeWay()
                    notice = if (older(info.optString("version"), version)) "Update Reach on the PC too. It still runs an older version." else null
                    hasSound = info.optBoolean("audio")
                    plan(info.optJSONObject("timer"))
                    if (listen) openSound()
                }
            }
            override fun message(m: JSONObject) { ui { received(m) } }
            override fun down(why: Throwable?) { ui { lost(why) } }
        })
        session = mine
        mine.start()
    }

    private fun lost(why: Throwable?) {
        if (link == Link.Off) return
        if (why is Denied || why is WrongPc) {
            disconnect()
            notice = if (why is Denied) "This phone was removed on the PC. Pair it again."
            else "Another device answered at your PC's address."
            return
        }
        val done = latest?.takeIf { link == Link.On && it.isUp(now()) }
        if (done != null) {
            // The timer was up. Calling it again could wake a PC that just fell asleep.
            latest = null
            disconnect()
            notice = if (done.action == "sleep") "The PC went to sleep by its timer." else "The PC shut down by its timer."
            return
        }
        if (link == Link.On) {
            // A short network drop: come back by itself.
            link = Link.Trying
            away = null
            closeSound()
            mods.clear()
            giveUpAt = now() + 20_000
        }
        if (now() < giveUpAt) {
            main.postDelayed({ if (link != Link.Off) dial() }, 1000)
        } else {
            val woke = link == Link.Waking
            disconnect()
            notice = if (woke) "The PC did not wake up. Check that its network cable is in and the light next to it stays on while the PC is off."
            else if (Far.onLocalNetwork()) "The PC is not answering. If it is off, turn it on from here."
            else if (pc?.far != null) "The PC is not answering. It has to be on and connected to the internet."
            else "This phone is not on your home network. To use the PC from outside, turn that on in Reach on the PC, then connect once at home."
        }
    }

    private fun received(m: JSONObject) {
        if (m.optString("why") == "locked") {
            force = asked
            return
        }
        when (m.optString("t")) {
            "timer" -> plan(m)
            "pong" -> {
                m.optJSONObject("timer")?.let(::plan)
                seeWay()
                // Switched on or off at the PC since we connected.
                val now = pc
                if (now != null && m.has("far") && Pc.far(m) != now.far) pc = now.copy(far = Pc.far(m)).also(vault::save)
            }
            // While a finger is on the slider, the finger is right.
            "volume" -> if (now() - volumeAt > 700) {
                volume = m.optDouble("v").toFloat()
                muted = m.optBoolean("mute")
            }
        }
        if (m.optString("t") == "error") notice = when (m.optString("why")) {
            "power" -> "Windows refused that."
            "volume" -> "The PC has no speakers or headphones to control."
            else -> "The PC runs an older version of Reach. Update it there."
        }
    }

    private fun seeWay() { away = if (connectedAway) Far.way() ?: Way.Relay else null }

    private fun now() = android.os.SystemClock.elapsedRealtime()

    // ---- the PC's screen ----

    fun openScreen(surface: Surface, view: ScreenView) {
        val target = pc ?: return
        screen?.close()
        lateinit var mine: ScreenLink
        fun ui(f: () -> Unit) = main.post { if (screen === mine) f() }
        mine = ScreenLink(target, quality, surface, object : ScreenLink.Events {
            override fun size(width: Int, height: Int) { ui { aspect = width.toFloat() / height; view.pcSize(width, height) } }
            override fun waiting() { ui { screenNote = "Waiting for the PC's screen…" } }
            override fun shown() { ui { screenNote = null } }
            override fun pointer(x: Int, y: Int, visible: Boolean) { ui { view.pointer(x, y, visible) } }
            override fun shape(b: Bitmap) { ui { view.shape(b) } }
            override fun ended(why: Throwable?) {
                ui {
                    screenNote = if (why is Denied && why.why == "old") "Update Reach on the PC to see its screen here."
                    else "The picture stopped. Opening it again…"
                    // While the remote itself is connected, keep trying.
                    if (why != null && !(why is Denied)) main.postDelayed({
                        if (screen === mine && link == Link.On && surface.isValid) openScreen(surface, view)
                    }, 1200)
                }
            }
        })
        screen = mine
        screenNote = "Opening the screen…"
        mine.start()
    }

    fun closeScreen() {
        screen?.close()
        screen = null
    }

    // ---- the PC's sound ----

    fun toggleListen() {
        listen = !listen
        vault.listen = listen
        if (listen) openSound() else closeSound()
    }

    private fun openSound() {
        val target = pc?.takeIf { link == Link.On } ?: return
        closeSound()
        if (!hasSound) {
            notice = "Update Reach on the PC to hear its sound here."
            return
        }
        lateinit var mine: SoundLink
        mine = SoundLink(app, target) { why ->
            main.post {
                if (sound === mine && why != null) main.postDelayed({ if (sound === mine && link == Link.On) openSound() }, 1200)
            }
        }
        sound = mine
        mine.start()
    }

    private fun closeSound() {
        sound?.close()
        sound = null
    }

    fun askVolume() = send(JSONObject().put("t", "volume"))

    fun changeVolume(v: Float) {
        val before = volume
        volume = v
        muted = false
        volumeAt = now()
        // A slider reports every pixel; the PC only needs whole percents.
        if (before == null || (before * 100).toInt() != (v * 100).toInt())
            send(JSONObject().put("t", "volume").put("v", v.toDouble()).put("mute", false))
    }

    fun toggleMute() {
        muted = !muted
        volumeAt = now()
        send(JSONObject().put("t", "volume").put("mute", muted))
    }

    // ---- timer ----

    private fun plan(m: JSONObject?) {
        val a = m?.optString("a").orEmpty()
        planned = if (a.isEmpty()) null else Planned(a, now() + m!!.optLong("left") * 1000).also { latest = it }
    }

    fun startTimer(action: String, minutes: Int, forced: Boolean) =
        send(JSONObject().put("t", "timer").put("a", action).put("secs", minutes * 60).put("force", forced))

    fun cancelTimer() {
        latest = null
        send(JSONObject().put("t", "timer"))
    }

    // ---- actions ----

    private fun send(o: JSONObject) { session?.takeIf { link == Link.On }?.send(frame(o)) }

    fun move(dx: Int, dy: Int) { session?.takeIf { link == Link.On }?.move(dx, dy) }
    fun place(x: Int, y: Int) { session?.takeIf { link == Link.On }?.send(Session.place(x, y)) }
    fun scroll(v: Int, h: Int) { session?.takeIf { link == Link.On }?.send(Session.pair(SCROLL_FRAME, v, h)) }
    fun button(b: String, down: Boolean) = send(JSONObject().put("t", "button").put("b", b).put("down", down))
    fun click(b: String) { button(b, true); button(b, false) }

    fun key(name: String) {
        send(JSONObject().put("t", "key").put("k", name).put("mods", JSONArray(mods.toList())))
        mods.clear()
    }

    /** A ready-made shortcut; Ctrl and the others stay as they are. */
    fun shortcut(key: String, vararg mods: String) =
        send(JSONObject().put("t", "key").put("k", key).put("mods", JSONArray(mods.toList())))

    /** Returns true when the letter was used as a shortcut, such as Ctrl+C. */
    fun type(edit: Edit): Boolean {
        val c = edit.text.singleOrNull()
        if (mods.isNotEmpty() && edit.backspaces == 0 && c != null && (c in 'a'..'z' || c in 'A'..'Z' || c in '0'..'9')) {
            key(c.lowercase())
            return true
        }
        repeat(edit.backspaces) { key("backspace") }
        if (edit.text.isNotEmpty()) send(JSONObject().put("t", "text").put("s", edit.text))
        return false
    }

    fun toggle(mod: String) { if (!mods.remove(mod)) mods.add(mod) }

    fun power(action: String, forced: Boolean = false) {
        asked = action
        force = null
        send(JSONObject().put("t", "power").put("a", action).put("force", forced))
        if (action != "lock") main.postDelayed({
            // Give Windows a moment to refuse before leaving the screen.
            if (link == Link.On && notice == null && force == null) {
                disconnect()
                notice = mapOf("sleep" to "The PC is going to sleep.", "restart" to "The PC is restarting.")[action]
                    ?: "The PC is shutting down."
            }
        }, 1200)
    }
}
