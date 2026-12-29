package app.reach.phone

import kotlin.math.abs
import kotlin.math.hypot

/**
 * Turns fingers into mouse actions. Plain Kotlin, no Android classes, so it can be tested.
 * One finger moves; tap clicks; two fingers scroll; two-finger tap right-clicks;
 * three-finger tap middle-clicks; press and hold, then move, drags.
 */
class Touchpad(private val density: Float, private val out: Out) {
    interface Out {
        fun move(dx: Int, dy: Int)
        fun scroll(v: Int, h: Int)
        fun click(button: String)
        fun hold(down: Boolean)
    }

    class Finger(val id: Int, val x: Float, val y: Float)

    var speed = 1f
    val dragging get() = holding

    private var last = emptyMap<Int, Finger>()
    private var startAt = 0L
    private var lastAt = 0L
    private var travel = 0f
    private var most = 0
    private var holding = false
    private var sideways: Boolean? = null
    private var restX = 0f
    private var restY = 0f

    /** Call with all fingers that are on the glass now; an empty list means all lifted. */
    fun update(fingers: List<Finger>, time: Long) {
        if (fingers.isEmpty()) return finish(time)
        if (last.isEmpty()) {
            startAt = time
            travel = 0f
            most = 0
            sideways = null
            restX = 0f
            restY = 0f
        }
        most = maxOf(most, fingers.size)
        // A finger that just landed or left must not make the pointer jump.
        val same = last.size == fingers.size && fingers.all { it.id in last }
        if (same) {
            val dx = fingers.map { it.x - last.getValue(it.id).x }.average().toFloat() / density
            val dy = fingers.map { it.y - last.getValue(it.id).y }.average().toFloat() / density
            val before = travel
            travel += hypot(dx, dy)
            if (before > SLOP || travel > SLOP || holding) act(fingers.size, dx, dy, (time - lastAt).coerceAtLeast(1))
        }
        last = fingers.associateBy { it.id }
        lastAt = time
    }

    /** Call now and then while a finger rests. Returns true when a drag just began. */
    fun tick(time: Long): Boolean {
        if (last.size != 1 || most != 1 || holding || travel > SLOP || time - startAt < HOLD_MS) return false
        holding = true
        out.hold(true)
        return true
    }

    fun cancel() {
        if (holding) out.hold(false)
        holding = false
        last = emptyMap()
    }

    private fun act(count: Int, dx: Float, dy: Float, ms: Long) {
        if (count >= 2 && !holding) {
            if (count > 2) return
            // Lock to one direction, so scrolling a page does not drift sideways.
            val h = sideways ?: (abs(dx) > abs(dy)).also { sideways = it }
            if (h) restX -= dx * WHEEL else restY += dy * WHEEL
            val v = restY.toInt()
            val s = restX.toInt()
            if (v != 0 || s != 0) out.scroll(v, s)
            restX -= s
            restY -= v
        } else if (most == 1 || holding) {
            // Slow is precise, fast crosses the screen.
            val gain = speed * (1f + (hypot(dx, dy) / ms * 1.6f).coerceAtMost(2.5f))
            restX += dx * gain
            restY += dy * gain
            val x = restX.toInt()
            val y = restY.toInt()
            if (x != 0 || y != 0) out.move(x, y)
            restX -= x
            restY -= y
        }
    }

    private fun finish(time: Long) {
        if (last.isEmpty()) return
        last = emptyMap()
        if (holding) {
            holding = false
            out.hold(false)
        } else if (travel <= SLOP && time - startAt < HOLD_MS) {
            out.click(if (most == 1) "left" else if (most == 2) "right" else "middle")
        }
    }

    companion object {
        const val HOLD_MS = 380L
        private const val SLOP = 7f
        private const val WHEEL = 3.2f
    }
}

/** What to send to the PC when the text box changed from [old] to [new]. */
class Edit(old: String, new: String) {
    val backspaces: Int
    val text: String

    init {
        var n = 0
        while (n < old.length && n < new.length && old[n] == new[n]) n++
        // Never cut an emoji in half.
        if (n > 0 && old[n - 1].isHighSurrogate()) n--
        backspaces = old.codePointCount(n, old.length)
        text = new.substring(n)
    }
}
