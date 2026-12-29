package app.reach.phone

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.os.SystemClock
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.HapticFeedbackConstants
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputConnectionWrapper
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import kotlin.math.hypot

/** The touch surface. Dots around the finger light up, so you can see it is following. */
@SuppressLint("ViewConstructor")
class TouchpadView(context: Context, out: Touchpad.Out) : View(context) {
    private val dp = resources.displayMetrics.density
    val pad = Touchpad(dp, out)
    private val dot = Paint(Paint.ANTI_ALIAS_FLAG)
    private var fingers = emptyList<Touchpad.Finger>()
    private val hold = Runnable {
        if (pad.tick(SystemClock.uptimeMillis())) {
            performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
            invalidate()
        }
    }

    init { contentDescription = "Touchpad" }

    @SuppressLint("ClickableViewAccessibility") // clicks go to the PC, not to this view
    override fun onTouchEvent(e: MotionEvent): Boolean {
        when (e.actionMasked) {
            MotionEvent.ACTION_CANCEL -> { fingers = emptyList(); pad.cancel() }
            else -> {
                val left = when (e.actionMasked) {
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> e.actionIndex
                    else -> -1
                }
                fingers = (0 until e.pointerCount).filter { it != left }
                    .map { Touchpad.Finger(e.getPointerId(it), e.getX(it), e.getY(it)) }
                pad.update(fingers, e.eventTime)
            }
        }
        if (e.actionMasked == MotionEvent.ACTION_DOWN) {
            parent?.requestDisallowInterceptTouchEvent(true)
            postDelayed(hold, Touchpad.HOLD_MS + 10)
        }
        if (fingers.isEmpty()) removeCallbacks(hold)
        invalidate()
        return true
    }

    override fun onDetachedFromWindow() {
        removeCallbacks(hold)
        pad.cancel()
        super.onDetachedFromWindow()
    }

    override fun onDraw(c: Canvas) {
        val step = 26 * dp
        val reach = 95 * dp
        val lit = if (pad.dragging) Color.rgb(255, 196, 107) else Color.rgb(95, 214, 191)
        var y = (height % step) / 2
        while (y < height) {
            var x = (width % step) / 2
            while (x < width) {
                val near = fingers.maxOfOrNull { 1 - hypot(it.x - x, it.y - y) / reach }?.coerceAtLeast(0f) ?: 0f
                dot.color = if (near > 0) lit else Color.rgb(58, 65, 71)
                dot.alpha = if (near > 0) (90 + 165 * near).toInt() else 255
                c.drawCircle(x, y, (1.4f + 2.2f * near) * dp, dot)
                x += step
            }
            y += step
        }
    }
}

/** Shows what you type and sends every change to the PC as it happens. */
@SuppressLint("ViewConstructor", "AppCompatCustomView")
class KeyBox(
    context: Context,
    private val typed: (Edit) -> Boolean,
    private val key: (String) -> Unit,
) : EditText(context) {
    private var before = ""
    private var quiet = false

    init {
        setTextColor(Color.rgb(236, 238, 233))
        setHintTextColor(Color.rgb(152, 162, 166))
        hint = "Type here"
        textSize = 17f
        background = null
        isSingleLine = true
        textDirection = TEXT_DIRECTION_FIRST_STRONG_LTR
        secret(false)
        addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence, a: Int, b: Int, c: Int) = Unit
            override fun onTextChanged(s: CharSequence, a: Int, b: Int, c: Int) = Unit
            override fun afterTextChanged(s: Editable) {
                val now = s.toString()
                if (quiet || now == before) return
                val edit = Edit(before, now)
                before = now
                if (typed(edit)) post(::reset)
            }
        })
        setOnEditorActionListener { _, _, e ->
            if (e == null || e.action == KeyEvent.ACTION_DOWN) {
                key("enter")
                reset()
            }
            true
        }
    }

    fun secret(on: Boolean) {
        inputType = InputType.TYPE_CLASS_TEXT or
            if (on) InputType.TYPE_TEXT_VARIATION_PASSWORD else InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        // What is typed here may be a Windows password: the keyboard must not learn it.
        imeOptions = EditorInfo.IME_ACTION_GO or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING or
            EditorInfo.IME_FLAG_NO_EXTRACT_UI
        setSelection(text.length)
    }

    /** Starts afresh, because the cursor on the PC may be somewhere else now. */
    fun reset() {
        if (text.isEmpty()) return
        quiet = true
        before = ""
        setText("")
        quiet = false
        context.getSystemService(InputMethodManager::class.java)?.restartInput(this)
    }

    /** Backspace on a keyboard connected to the phone, with nothing typed here. */
    override fun onKeyDown(code: Int, e: KeyEvent): Boolean {
        if (code == KeyEvent.KEYCODE_DEL && text.isEmpty()) {
            key("backspace")
            return true
        }
        return super.onKeyDown(code, e)
    }

    /** The same for the on-screen keyboard, which does not send key events. */
    override fun onCreateInputConnection(info: EditorInfo): InputConnection? {
        val real = super.onCreateInputConnection(info) ?: return null
        return object : InputConnectionWrapper(real, true) {
            override fun deleteSurroundingText(b: Int, a: Int): Boolean {
                if (b > 0 && text.isEmpty()) {
                    key("backspace")
                    return true
                }
                return super.deleteSurroundingText(b, a)
            }
            override fun sendKeyEvent(e: KeyEvent): Boolean {
                if (e.keyCode == KeyEvent.KEYCODE_DEL && text.isEmpty()) {
                    if (e.action == KeyEvent.ACTION_DOWN) key("backspace")
                    return true
                }
                return super.sendKeyEvent(e)
            }
        }
    }
}
