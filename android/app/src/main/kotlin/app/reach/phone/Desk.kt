package app.reach.phone

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.GenericShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val stand = GenericShape { s, _ ->
    listOf(.3f to 0f, .7f to 0f, .74f to .78f, 1f to .78f, 1f to 1f, 0f to 1f, 0f to .78f, .26f to .78f)
        .forEachIndexed { i, (x, y) -> if (i == 0) moveTo(x * s.width, y * s.height) else lineTo(x * s.width, y * s.height) }
    close()
}

private val stars = listOf(.10f to .62f, .24f to .5f, .43f to .64f, .56f to .2f, .68f to .52f, .8f to .14f, .9f to .58f)

/**
 * The PC as a screen on a desk, like in the PC's own window. [day] is how far the sun is
 * up: 0 at night, while nothing is connected, 1 once it is there.
 */
@Composable
fun Desk(name: String, state: String, day: Float, onClick: (() -> Unit)? = null) {
    val sun by animateFloatAsState(day, tween(1400), label = "sun")
    val bezel = Color(0xFF33406B)
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        val shape = RoundedCornerShape(22.dp)
        Box(
            Modifier.widthIn(max = 420.dp).fillMaxWidth().aspectRatio(1.62f).clip(shape).background(bezel)
                .then(if (onClick == null) Modifier else Modifier.clickable(onClickLabel = "Connect", role = Role.Button, onClick = onClick))
                .padding(9.dp).clip(RoundedCornerShape(14.dp)),
        ) {
            Canvas(Modifier.fillMaxSize()) {
                val (w, h) = size
                fun sky(night: Long, dawn: Long) = lerp(Color(night), Color(dawn), sun)
                drawRect(
                    Brush.verticalGradient(
                        0f to sky(0xFF0A1024, 0xFF2A2A66), .45f to sky(0xFF141D3C, 0xFF843E7C),
                        .74f to sky(0xFF1B2549, 0xFFEE6D59), 1f to sky(0xFF212D57, 0xFFFFC15A),
                    ),
                )
                stars.forEach { (x, y) -> drawCircle(Color(0xFFCFD8F7), 1.2.dp.toPx(), Offset(x * w, y * h), alpha = 1 - sun) }
                val r = h * .17f
                val at = Offset(w * .72f, h * (1.25f - .57f * sun))
                drawCircle(Brush.radialGradient(listOf(Color(0x99FFD06A), Color(0x00FFD06A)), at, r * 2.2f), r * 2.2f, at)
                drawCircle(Color(0xFFFFE08A), r, at)
                fun dune(a: Float, b: Float, c: Float, color: Color) = drawPath(
                    Path().apply {
                        moveTo(0f, h * a)
                        cubicTo(w * .17f, h * (a - .17f), w * .33f, h * (a - .17f), w * .5f, h * b)
                        cubicTo(w * .67f, h * (b + .1f), w * .83f, h * (b + .08f), w, h * c)
                        lineTo(w, h); lineTo(0f, h); close()
                    },
                    color,
                )
                dune(.86f, .83f, .8f, sky(0xFF141C3A, 0xFF6A2C5E))
                dune(.95f, .9f, .9f, sky(0xFF0B1126, 0xFF3C1B48))
            }
            Column(Modifier.padding(18.dp, 16.dp)) {
                Text(
                    name, color = Color.White, fontFamily = Brand, fontWeight = FontWeight.SemiBold, fontSize = 24.sp, lineHeight = 32.sp,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
                Text(state, color = Color(0xFFD9DFF5), fontSize = 15.sp, lineHeight = 21.sp)
            }
        }
        Box(Modifier.size(112.dp, 28.dp).clip(stand).background(bezel))
        Box(Modifier.fillMaxWidth().height(3.dp).clip(RoundedCornerShape(2.dp)).background(Line))
    }
}
