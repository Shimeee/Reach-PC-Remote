package app.reach.phone

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.accessibilityservice.GestureDescription.StrokeDescription
import android.annotation.SuppressLint
import android.graphics.Path
import android.graphics.Point
import android.hardware.display.DisplayManager
import android.os.Build
import android.view.Display
import android.view.KeyEvent
import android.view.accessibility.AccessibilityEvent
import android.view.inputmethod.EditorInfo
import androidx.annotation.RequiresApi
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONObject

/**
 * Touches and types on this phone for the PC, and only while this phone is showing
 * there. It asks Android for no events and no window contents, so it cannot read
 * what is on the screen. Everything here runs on the main thread.
 */
@SuppressLint("AccessibilityPolicy")
class Hands : AccessibilityService() {
    override fun onServiceConnected() {
        live = this
        changed?.invoke()
    }

    override fun onUnbind(i: android.content.Intent?): Boolean {
        gone()
        return super.onUnbind(i)
    }

    override fun onDestroy() {
        gone()
        super.onDestroy()
    }

    private fun gone() {
        if (live !== this) return
        live = null
        changed?.invoke()
    }

    override fun onAccessibilityEvent(e: AccessibilityEvent?) = Unit
    override fun onInterrupt() = Unit

    /** False when there is no text field to type into. */
    fun obey(m: JSONObject): Boolean {
        when (m.optString("t")) {
            "touch" -> touch(m.optString("a"), m.optDouble("x", 0.0), m.optDouble("y", 0.0))
            "scroll" -> scroll(m.optDouble("x", 0.0), m.optDouble("y", 0.0), m.optDouble("dx", 0.0), m.optDouble("dy", 0.0))
            "go" -> when (m.optString("to")) {
                "back" -> performGlobalAction(GLOBAL_ACTION_BACK)
                "home" -> performGlobalAction(GLOBAL_ACTION_HOME)
                "recents" -> performGlobalAction(GLOBAL_ACTION_RECENTS)
            }
            "text" -> if (Build.VERSION.SDK_INT >= 33) return write(m.optString("s"))
            "press" -> if (Build.VERSION.SDK_INT >= 33) return press(m.optString("key"))
        }
        return true
    }

    // ---- a finger ----

    private class Spot(val x: Float, val y: Float)
    private class Event(val down: Boolean, val up: Boolean, val at: Spot)

    /** What the finger does next. */
    private val events = ArrayDeque<Event>()
    /** The finger that is down, as far as Android was told. */
    private var stroke: StrokeDescription? = null
    private var at = Spot(0f, 0f)
    /** Android takes one piece of a gesture at a time. */
    private var busy = false
    private var swipe: FloatArray? = null

    private fun size() = Point().also {
        @Suppress("DEPRECATION")
        getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY).getRealSize(it)
    }

    private fun spot(x: Double, y: Double): Spot {
        val s = size()
        return Spot((x * s.x).toFloat().coerceIn(0f, s.x - 1f), (y * s.y).toFloat().coerceIn(0f, s.y - 1f))
    }

    private fun touch(a: String, x: Double, y: Double) {
        if (a == "cancel") return letGo()
        events += Event(a == "down", a == "up", spot(x, y))
        go()
    }

    fun letGo() {
        if (stroke != null || events.isNotEmpty()) events += Event(down = false, up = true, at = events.lastOrNull()?.at ?: at)
        go()
    }

    /** Gives Android the next piece, when it is done with the one before. */
    private fun go() {
        if (busy) return
        val held = stroke
        if (held == null) while (events.firstOrNull()?.down == false) events.removeFirst()
        val turn = swipe
        val next = when {
            held != null && events.isNotEmpty() -> {
                val way = mutableListOf<Spot>()
                var up = false
                while (!up && events.isNotEmpty()) {
                    // The finger cannot go down twice, so its lifting must have been lost.
                    up = events.first().run { this.up || down }
                    if (!events.first().down) way += events.removeFirst().at
                }
                val from = at
                way.lastOrNull()?.let { at = it }
                held.continueStroke(line(from, way), 0, 16, !up)
            }
            held != null -> return
            events.isNotEmpty() -> {
                at = events.removeFirst().at
                StrokeDescription(line(at, emptyList()), 0, 10, true)
            }
            turn != null -> {
                swipe = null
                StrokeDescription(line(Spot(turn[0], turn[1]), listOf(Spot(turn[2], turn[3]))), 0, 120, false)
            }
            else -> return
        }
        stroke = next.takeIf { it.willContinue() }
        busy = true
        val sent = dispatchGesture(
            GestureDescription.Builder().addStroke(next).build(),
            object : GestureResultCallback() {
                override fun onCompleted(g: GestureDescription?) {
                    busy = false
                    go()
                }
                // The owner touched the screen: their finger is more important.
                override fun onCancelled(g: GestureDescription?) {
                    busy = false
                    stroke = null
                }
            },
            null,
        )
        if (!sent) {
            busy = false
            stroke = null
        }
    }

    private fun line(from: Spot, way: List<Spot>) = Path().apply {
        moveTo(from.x, from.y)
        if (way.isEmpty()) lineTo(from.x, from.y)
        way.forEach { lineTo(it.x, it.y) }
    }

    /** A turn of the wheel is a short swipe, away from the edges where swipes mean something else. */
    private fun scroll(x: Double, y: Double, dx: Double, dy: Double) {
        if (stroke != null || dx == 0.0 && dy == 0.0) return
        val s = size()
        val (x1, x2) = Reel.swipe(x, dx)
        val (y1, y2) = Reel.swipe(y, dy)
        swipe = floatArrayOf((x1 * s.x).toFloat(), (y1 * s.y).toFloat(), (x2 * s.x).toFloat(), (y2 * s.y).toFloat())
        go()
    }

    // ---- a keyboard ----

    @RequiresApi(33)
    private fun field() = inputMethod?.takeIf { it.currentInputStarted }?.currentInputConnection

    @RequiresApi(33)
    private fun write(s: String): Boolean {
        val f = field() ?: return false
        f.commitText(s, 1, null)
        return true
    }

    @RequiresApi(33)
    private fun press(key: String): Boolean {
        val f = field() ?: return false
        if (key == "SelectAll") {
            f.performContextMenuAction(android.R.id.selectAll)
            return true
        }
        if (key == "Enter") {
            val o = inputMethod?.currentInputEditorInfo?.imeOptions ?: 0
            val act = o and EditorInfo.IME_MASK_ACTION
            val has = act != EditorInfo.IME_ACTION_NONE && act != EditorInfo.IME_ACTION_UNSPECIFIED
            // Search, Send and so on; in other fields Enter begins a new line.
            if (has && o and EditorInfo.IME_FLAG_NO_ENTER_ACTION == 0) {
                f.performEditorAction(act)
                return true
            }
        }
        val code = keys[key] ?: return true
        f.sendKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
        f.sendKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
        return true
    }

    companion object {
        /** Set while the owner has this service switched on in Android's settings. */
        var live by mutableStateOf<Hands?>(null)
            private set
        /** Told when that changes. */
        var changed: (() -> Unit)? = null

        private val keys = mapOf(
            "Enter" to KeyEvent.KEYCODE_ENTER, "Backspace" to KeyEvent.KEYCODE_DEL, "Delete" to KeyEvent.KEYCODE_FORWARD_DEL,
            "ArrowLeft" to KeyEvent.KEYCODE_DPAD_LEFT, "ArrowRight" to KeyEvent.KEYCODE_DPAD_RIGHT,
            "ArrowUp" to KeyEvent.KEYCODE_DPAD_UP, "ArrowDown" to KeyEvent.KEYCODE_DPAD_DOWN, "Tab" to KeyEvent.KEYCODE_TAB,
        )
    }
}

object Reel {
    private const val LEAST = 0.12
    private const val MOST = 0.85

    /** From where to where a finger moves so that the page scrolls by [by], in parts of the screen. */
    fun swipe(at: Double, by: Double): Pair<Double, Double> {
        val d = -by.coerceIn(LEAST - MOST, MOST - LEAST)
        // Starts under the pointer if there is room, else as near to it as possible.
        val from = at.coerceIn(maxOf(LEAST, LEAST - d), minOf(MOST, MOST - d))
        return from to from + d
    }
}
