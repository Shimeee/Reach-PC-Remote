package app.reach.phone

import kotlin.math.abs
import kotlin.math.hypot

/**
 * Touching the PC's picture directly. Plain Kotlin, so it can be tested.
 * Tap clicks there; hold and let go right-clicks; hold and move drags; one finger scrolls,
 * or moves the picture when it is enlarged; two fingers enlarge.
 */
class Glass(private val density: Float, private val out: Out) {
    interface Out {
        /** A place on the PC's screen; 0 to 65535 is one edge to the other. */
        fun place(x: Int, y: Int)
        fun scroll(v: Int, h: Int)
        fun click(button: String)
        fun hold(down: Boolean)
    }

    // The picture without enlarging, and how it is enlarged and moved now.
    private var w = 1f
    private var h = 1f
    var zoom = 1f
        private set
    var left = 0f
        private set
    var top = 0f
        private set
    val held get() = pressed

    private var last = emptyMap<Int, Touchpad.Finger>()
    private var startAt = 0L
    private var x0 = 0f
    private var y0 = 0f
    private var travel = 0f
    private var most = 0
    private var pressed = false
    private var dragging = false
    private var sideways: Boolean? = null
    private var restX = 0f
    private var restY = 0f
    private var tapAt = -1000L
    private var tapX = 0f
    private var tapY = 0f

    fun size(width: Float, height: Float) {
        if (width == w && height == h) return
        w = width
        h = height
        zoom = 1f
        left = 0f
        top = 0f
    }

    fun update(fingers: List<Touchpad.Finger>, time: Long) {
        if (fingers.isEmpty()) return finish(time)
        if (last.isEmpty()) {
            startAt = time
            x0 = fingers[0].x
            y0 = fingers[0].y
            travel = 0f
            most = 0
            sideways = null
            restX = 0f
            restY = 0f
        }
        most = maxOf(most, fingers.size)
        if (last.size == fingers.size && fingers.all { it.id in last }) {
            if (fingers.size == 2 && !pressed) pinch(fingers)
            else if (fingers.size == 1 && (most == 1 || pressed)) one(fingers[0])
        }
        last = fingers.associateBy { it.id }
    }

    /** Call when a finger has rested for a while. Returns true when it now counts as held. */
    fun tick(time: Long): Boolean {
        if (last.size != 1 || most != 1 || pressed || travel > SLOP || time - startAt < Touchpad.HOLD_MS) return false
        pressed = true
        travel = 0f
        return true
    }

    fun cancel() {
        if (dragging) out.hold(false)
        dragging = false
        pressed = false
        last = emptyMap()
    }

    private fun one(f: Touchpad.Finger) {
        val was = last.getValue(f.id)
        val dx = f.x - was.x
        val dy = f.y - was.y
        travel += hypot(dx, dy) / density
        if (travel <= SLOP && !dragging) return
        if (pressed) {
            if (!dragging) {
                dragging = true
                put(x0, y0)
                out.hold(true)
            }
            put(f.x, f.y)
        } else if (zoom > 1f) {
            left += dx
            top += dy
            keepInside()
        } else {
            // The wheel acts on whatever is under the pointer.
            val side = sideways ?: (abs(dx) > abs(dy)).also { sideways = it; put(x0, y0) }
            if (side) restX -= dx / density * WHEEL else restY += dy / density * WHEEL
            val v = restY.toInt()
            val s = restX.toInt()
            if (v != 0 || s != 0) out.scroll(v, s)
            restX -= s
            restY -= v
        }
    }

    private fun pinch(f: List<Touchpad.Finger>) {
        val a = last.getValue(f[0].id)
        val b = last.getValue(f[1].id)
        val before = hypot(a.x - b.x, a.y - b.y).coerceAtLeast(1f)
        val after = hypot(f[0].x - f[1].x, f[0].y - f[1].y).coerceAtLeast(1f)
        val cx = (a.x + b.x) / 2
        val cy = (a.y + b.y) / 2
        val z = (zoom * after / before).coerceIn(1f, MOST)
        // What was between the fingers stays between the fingers.
        left = (f[0].x + f[1].x) / 2 - (cx - left) * z / zoom
        top = (f[0].y + f[1].y) / 2 - (cy - top) * z / zoom
        zoom = z
        keepInside()
    }

    private fun keepInside() {
        left = left.coerceIn(w - w * zoom, 0f)
        top = top.coerceIn(h - h * zoom, 0f)
    }

    private fun put(x: Float, y: Float) {
        fun part(v: Float, start: Float, size: Float) = ((v - start) / (size * zoom)).coerceIn(0f, 1f)
        out.place((part(x, left, w) * 65535).toInt(), (part(y, top, h) * 65535).toInt())
    }

    private fun finish(time: Long) {
        if (last.isEmpty()) return
        last = emptyMap()
        if (dragging) {
            out.hold(false)
        } else if (pressed) {
            put(x0, y0)
            out.click("right")
        } else if (most == 1 && travel <= SLOP) {
            // Windows only takes two clicks on the same spot as a double click,
            // which two taps never are.
            if (time - tapAt > 450 || hypot(x0 - tapX, y0 - tapY) > 28 * density) {
                tapX = x0
                tapY = y0
            }
            tapAt = time
            put(tapX, tapY)
            out.click("left")
        }
        dragging = false
        pressed = false
    }

    private companion object {
        const val SLOP = 8f
        const val WHEEL = 3.2f
        const val MOST = 6f
    }
}
