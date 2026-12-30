package app.reach.phone

import android.app.Activity
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.net.Uri
import android.os.SystemClock
import android.provider.Settings
import android.view.Surface
import android.view.inputmethod.InputMethodManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import kotlinx.coroutines.delay
import kotlin.math.roundToInt

val Ink = Color(0xFF0F1526)
val Card = Color(0xFF1A2340)
val Line = Color(0xFF2B3659)
val Paper = Color(0xFFF1F3FC)
val Soft = Color(0xFF98A4C8)
val Go = Color(0xFFFFC24B)
private val OnGo = Color(0xFF241703)
val Amber = Color(0xFFFF9A8F)
val Lit = Color(0xFF34395F)
val Raised = Color(0xFF28345C)

/** Also has the Arabic letters, for the names of PCs. */
val Brand = FontFamily(Font(R.font.alexandria_500, FontWeight.Medium), Font(R.font.alexandria_600, FontWeight.SemiBold))

@Composable
fun ReachApp(r: Remote) {
    val colors = darkColorScheme(
        primary = Go, onPrimary = OnGo, background = Ink, onBackground = Paper, surface = Ink, onSurface = Paper,
        onSurfaceVariant = Soft, surfaceContainer = Card, surfaceContainerHigh = Card, outline = Line,
        secondaryContainer = Lit, onSecondaryContainer = Go,
    )
    val type = Typography().run {
        copy(
            headlineSmall = headlineSmall.copy(fontFamily = Brand, fontWeight = FontWeight.SemiBold, fontSize = 21.sp),
            labelLarge = labelLarge.copy(fontFamily = Brand, fontWeight = FontWeight.Medium),
        )
    }
    MaterialTheme(colors, typography = type) {
        // Left click must stay on the left, also on a phone set to Arabic.
        CompositionLocalProvider(LocalLayoutDirection provides LayoutDirection.Ltr, LocalContentColor provides Paper) {
            Box(Modifier.fillMaxSize().background(Ink).safeDrawingPadding()) {
                when {
                    r.pc == null -> PairScreen(r)
                    r.filesOpen -> FilesScreen(r)
                    r.link == Link.On -> RemoteScreen(r)
                    else -> HomeScreen(r)
                }
                if (r.link == Link.On) Casting.notice?.let {
                    LaunchedEffect(it) { r.notice = it; Casting.notice = null }
                }
                val s = r.shared
                if (s != null && r.pc != null) {
                    val what = when {
                        s.files.size == 1 -> "this file"
                        s.files.isNotEmpty() -> "${s.files.size} files"
                        else -> "this text"
                    }
                    Confirm(
                        "Send $what to ${r.pc?.name}?",
                        if (s.files.isNotEmpty()) "It goes to the Downloads folder on the PC." else "It goes to the PC's clipboard, ready to paste there.",
                        "Send", { r.shared = null },
                    ) { r.sendShared(s) }
                }
            }
        }
    }
}

@Composable
private fun Notice(r: Remote) {
    r.notice?.let {
        Text(it, Modifier.fillMaxWidth().padding(top = 20.dp), color = Amber, fontSize = 15.sp)
    }
}

@Composable
private fun PairScreen(r: Remote) {
    val context = LocalContext.current
    val scan = rememberLauncherForActivityResult(ScanContract()) { it.contents?.let(r::pair) }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(20.dp), Arrangement.Center) {
        NewVersion()
        Desk("Reach", if (r.pairing) "Pairing…" else "No PC yet", if (r.pairing) .6f else 0f)
        Text("Pair with your PC", Modifier.padding(top = 28.dp), fontFamily = Brand, fontSize = 24.sp, fontWeight = FontWeight.SemiBold)
        Text(
            "On the PC, open Reach and choose Pair a phone. Then scan the code it shows.",
            Modifier.padding(top = 10.dp, bottom = 28.dp), color = Soft, fontSize = 16.sp, lineHeight = 24.sp,
        )
        Button(
            {
                scan.launch(
                    ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                        .setPrompt("Point at the code on the PC").setBeepEnabled(false).setOrientationLocked(false),
                )
            },
            Modifier.fillMaxWidth().height(58.dp), enabled = !r.pairing, shape = RoundedCornerShape(18.dp),
        ) { Text(if (r.pairing) "Pairing…" else "Scan the code", fontSize = 17.sp) }
        TextButton(
            {
                val clip = context.getSystemService(ClipboardManager::class.java)?.primaryClip
                r.pair(clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty())
            },
            Modifier.fillMaxWidth().padding(top = 6.dp), enabled = !r.pairing,
        ) { Text("Paste a copied code") }
        Notice(r)
    }
}

@Composable
private fun HomeScreen(r: Remote) {
    val pc = r.pc ?: return
    val busy = r.link != Link.Off
    var forget by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(20.dp), Arrangement.Center) {
        if (!busy) NewVersion()
        val (state, day) = when (r.link) {
            Link.Trying -> "Connecting…" to .8f
            Link.Waking -> "Turning on. This can take a minute or two." to .4f
            else -> "Not connected" to 0f
        }
        Desk(pc.name, state, day, if (busy) null else r::connect)
        Spacer(Modifier.height(24.dp))
        if (busy) Wide("Stop") { r.disconnect() } else {
            Button(
                { r.connect() }, Modifier.fillMaxWidth().height(58.dp), shape = RoundedCornerShape(18.dp),
            ) { Text("Connect", fontSize = 17.sp, fontWeight = FontWeight.SemiBold) }
            val cast = castStarter()
            Row(Modifier.fillMaxWidth().padding(top = 10.dp).height(IntrinsicSize.Min), Arrangement.spacedBy(10.dp)) {
                val m = Modifier.weight(1f).fillMaxHeight()
                Tile(R.drawable.ic_power, "Turn on\nthe PC", m) { r.wake() }
                Tile(R.drawable.ic_folder, "Files on\nthe PC", m) { r.showFiles(true) }
                Tile(R.drawable.ic_screen, "Show phone\non the PC", m, Casting.state != Casting.State.Off) { cast() }
            }
            CastPart(pc.name)
            Notice(r)
            Column(Modifier.fillMaxWidth().padding(top = 24.dp).clip(RoundedCornerShape(20.dp)).background(Card).padding(18.dp, 16.dp)) {
                Text("Pointer speed", color = Soft, fontSize = 14.sp)
                Slider(r.speed, r::changeSpeed, valueRange = 0.4f..2.5f, modifier = Modifier.semantics { contentDescription = "Pointer speed" })
                Text("Picture quality", Modifier.padding(top = 8.dp, bottom = 8.dp), color = Soft, fontSize = 14.sp)
                Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(Ink).padding(4.dp), Arrangement.spacedBy(4.dp)) {
                    Quality.entries.forEach { q ->
                        val on = q == r.quality
                        Surface(
                            { r.changeQuality(q) }, Modifier.weight(1f).height(44.dp).semantics { selected = on },
                            shape = RoundedCornerShape(10.dp), color = if (on) Raised else Color.Transparent, contentColor = if (on) Go else Soft,
                        ) { Box(contentAlignment = Alignment.Center) { Text(q.label, fontFamily = Brand, fontWeight = FontWeight.Medium, fontSize = 13.sp, maxLines = 1) } }
                    }
                }
            }
            TextButton({ forget = true }, Modifier.align(Alignment.CenterHorizontally).padding(top = 10.dp)) { Text("Forget this PC", color = Soft) }
        }
    }
    if (forget) Confirm("Forget ${pc.name}?", "To use it again you will need to scan a new code.", "Forget", { forget = false }) { r.forget() }
}

@Composable
private fun Tile(@DrawableRes icon: Int, label: String, modifier: Modifier, on: Boolean = false, onClick: () -> Unit) = Surface(
    onClick, modifier, shape = RoundedCornerShape(18.dp), color = if (on) Lit else Card, contentColor = if (on) Go else Paper,
) {
    Column(Modifier.padding(14.dp, 14.dp, 6.dp, 12.dp), Arrangement.spacedBy(10.dp)) {
        androidx.compose.material3.Icon(painterResource(icon), null, tint = Go)
        Text(label, fontFamily = Brand, fontWeight = FontWeight.Medium, fontSize = 13.sp, lineHeight = 19.sp)
    }
}

/** Appears when a newer version is on GitHub. */
@Composable
private fun NewVersion() {
    val v = News.version ?: return
    val context = LocalContext.current
    Row(
        Modifier.fillMaxWidth().padding(bottom = 20.dp).clip(RoundedCornerShape(18.dp)).background(Card)
            .border(1.dp, Go, RoundedCornerShape(18.dp)).padding(16.dp, 12.dp, 12.dp, 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f).padding(end = 10.dp)) {
            Text("Reach $v is out", fontFamily = Brand, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
            Text("Open the download to install it.", color = Soft, fontSize = 13.sp, lineHeight = 18.sp)
        }
        Button({ News.open(context) }, shape = RoundedCornerShape(12.dp)) { Text("Update") }
    }
}

/** Starts showing this phone on the PC, or stops it. */
@Composable
private fun castStarter(): () -> Unit {
    val context = LocalContext.current
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { Casting.start(context, it.resultCode, it.data) }
    return {
        Casting.notice = null
        when {
            Casting.state != Casting.State.Off -> Casting.stop(context)
            !Far.onLocalNetwork() -> Casting.notice = "Showing this phone on the PC works only at home."
            else -> ask.launch(Casting.question(context))
        }
    }
}

/** What the phone is showing on the PC right now. */
@Composable
private fun CastPart(pcName: String) {
    val cast = castStarter()
    val context = LocalContext.current
    var how by remember { mutableStateOf(false) }
    val state = Casting.state
    if (state != Casting.State.Off) Column(Modifier.padding(top = 10.dp).fillMaxWidth().clip(RoundedCornerShape(18.dp)).background(Card).padding(16.dp)) {
        Text(if (state == Casting.State.On) "Showing this phone on $pcName" else "Connecting to $pcName…", color = Go, fontSize = 16.sp)
        Text(
            if (Hands.live != null) "The PC's mouse and keyboard work here. You can leave this app."
            else "The PC can only watch. You can leave this app.",
            Modifier.padding(top = 4.dp, bottom = 12.dp), color = Soft, fontSize = 14.sp, lineHeight = 20.sp,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Choice("Stop", false) { cast() }
            if (Hands.AVAILABLE && Hands.live == null) Choice("Allow control", false) { how = true }
        }
    }
    Casting.notice?.let { Text(it, Modifier.fillMaxWidth().padding(top = 20.dp), color = Amber, fontSize = 15.sp) }
    if (how) AlertDialog(
        onDismissRequest = { how = false },
        title = { Text("Use this phone from the PC") },
        text = {
            Text(
                "In the next screen open Installed apps, choose “Reach: control from the PC” and turn it on.\n\n" +
                    "If Android calls it a restricted setting: open App info, tap ⋮ at the top, choose Allow restricted settings, then come back here.\n\n" +
                    "Android warns that this gives full control. Reach uses it only while this phone is showing on the PC. Some banking apps do not open while it is on; you can turn it off in the same place.",
                Modifier.verticalScroll(rememberScrollState()),
            )
        },
        confirmButton = { TextButton({ how = false; context.open(Settings.ACTION_ACCESSIBILITY_SETTINGS) }) { Text("Open settings") } },
        dismissButton = {
            TextButton({ context.open(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)) }) { Text("App info") }
        },
    )
}

private fun Context.open(what: String, data: Uri? = null) {
    runCatching { startActivity(Intent(what, data)) }
}

@Composable
private fun Wide(text: String, modifier: Modifier = Modifier, onClick: () -> Unit) = OutlinedButton(
    onClick, modifier.fillMaxWidth().height(58.dp), shape = RoundedCornerShape(18.dp),
    border = androidx.compose.foundation.BorderStroke(1.dp, Line),
) { Text(text, color = Paper, fontSize = 17.sp) }

@Composable
private fun Confirm(title: String, text: String, yes: String, close: () -> Unit, act: () -> Unit) = AlertDialog(
    onDismissRequest = close,
    title = { Text(title) },
    text = { Text(text) },
    confirmButton = { TextButton({ close(); act() }) { Text(yes) } },
    dismissButton = { TextButton(close) { Text("Cancel") } },
)

private class Power(val action: String, val label: String, val ask: String?)

private val powers = listOf(
    Power("lock", "Lock", null),
    Power("sleep", "Sleep", "Programs stay open. You can wake it from this phone at home."),
    Power("restart", "Restart", "Open programs will close. If one has unsaved work, Windows waits and asks on the PC."),
    Power("shutdown", "Shut down", "Open programs will close. If one has unsaved work, Windows waits and asks on the PC."),
)

@Composable
private fun RemoteScreen(r: Remote) {
    var keyboard by remember { mutableStateOf(false) }
    var hidden by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    var asking by remember { mutableStateOf<Power?>(null) }
    var box by remember { mutableStateOf<KeyBox?>(null) }
    var media by remember { mutableStateOf(false) }
    var timing by remember { mutableStateOf(false) }
    BackHandler { if (media) media = false else if (keyboard) keyboard = false else r.disconnect() }
    val wide = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
    val full = wide && r.watch
    FullScreen(full)

    val screenIcon = @Composable { Icon(R.drawable.ic_screen, "PC screen", r.watch) { r.toggleWatch() } }
    val keyboardIcon = @Composable { Icon(R.drawable.ic_keyboard, "Keyboard", keyboard) { keyboard = !keyboard } }
    val soundIcon = @Composable { Icon(R.drawable.ic_more, "Sound, files and shortcuts", r.listen) { media = !media } }
    val powerIcon = @Composable {
        Box {
            Icon(R.drawable.ic_power, "Power") { menu = true }
            DropdownMenu(menu, { menu = false }) {
                powers.forEach { p ->
                    DropdownMenuItem({ Text(p.label, fontSize = 16.sp) }, {
                        menu = false
                        r.notice = null
                        if (p.ask == null) r.power(p.action) else asking = p
                    })
                }
                DropdownMenuItem({ Text(if (r.planned == null) "Timer…" else "Cancel the timer", fontSize = 16.sp) }, {
                    menu = false
                    r.notice = null
                    if (r.planned == null) timing = true else r.cancelTimer()
                })
            }
        }
    }

    Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            if (full) {
                // Held sideways the picture gets everything except one strip of buttons.
                Row(Modifier.fillMaxWidth().weight(1f)) {
                    Box(Modifier.weight(1f).fillMaxHeight(), Alignment.Center) {
                        PcScreen(r, Modifier.aspectRatio(r.aspect)) { box?.reset() }
                        r.notice?.let {
                            LaunchedEffect(it) { delay(6000); r.notice = null }
                            Text(
                                it, Modifier.align(Alignment.TopCenter).padding(12.dp).clip(RoundedCornerShape(10.dp)).background(Card).padding(14.dp, 10.dp),
                                color = Amber, fontSize = 14.sp,
                            )
                        }
                    }
                    Column(Modifier.fillMaxHeight().padding(horizontal = 2.dp), Arrangement.SpaceEvenly) {
                        // Above an open keyboard there is only room for two.
                        if (!keyboard) Icon(R.drawable.ic_back, "Disconnect") { r.disconnect() }
                        keyboardIcon()
                        soundIcon()
                        if (!keyboard) {
                            screenIcon()
                            powerIcon()
                        }
                    }
                }
            } else {
                Row(Modifier.fillMaxWidth().padding(horizontal = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(R.drawable.ic_back, "Disconnect") { r.disconnect() }
                    Column(Modifier.weight(1f).padding(horizontal = 6.dp)) {
                        Text(r.pc?.name.orEmpty(), fontFamily = Brand, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(r.notice ?: r.planned?.let { plannedText(it) } ?: when (r.away) {
                            null -> "Connected"
                            Way.Direct -> "From outside home"
                            Way.Relay -> "From outside, slow line"
                        }, color = if (r.notice == null) Go else Amber, fontSize = 13.sp, lineHeight = 17.sp)
                    }
                    soundIcon()
                    screenIcon()
                    keyboardIcon()
                    powerIcon()
                }
                if (r.watch) PcScreen(r, Modifier.fillMaxWidth().padding(bottom = 10.dp).aspectRatio(r.aspect)) { box?.reset() }
                Pad(r, Modifier.fillMaxWidth().weight(1f)) { box?.reset() }
                Row(Modifier.fillMaxWidth().padding(12.dp, 8.dp), Arrangement.spacedBy(4.dp)) {
                    MouseButton("Left click", RoundedCornerShape(18.dp, 6.dp, 6.dp, 18.dp), Modifier.weight(1f)) { if (it) box?.reset(); r.button("left", it) }
                    MouseButton("Right click", RoundedCornerShape(6.dp, 18.dp, 18.dp, 6.dp), Modifier.weight(1f)) { if (it) box?.reset(); r.button("right", it) }
                }
            }

            if (!full || keyboard) Keys(r) { box?.reset() }

            if (keyboard) {
                Row(
                    Modifier.fillMaxWidth().padding(12.dp, 0.dp, 12.dp, 8.dp).clip(RoundedCornerShape(12.dp)).background(Card),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    AndroidView(
                        factory = { c -> KeyBox(c, r::type) { r.key(it) }.also { box = it } },
                        modifier = Modifier.weight(1f).padding(horizontal = 10.dp),
                    )
                    TextButton({ hidden = !hidden; box?.secret(hidden) }) { Text(if (hidden) "Show" else "Hide") }
                }
                DisposableEffect(box) {
                    val b = box
                    b?.requestFocus()
                    b?.post { b.context.getSystemService(InputMethodManager::class.java)?.showSoftInput(b, 0) }
                    onDispose {
                        b?.let { it.context.getSystemService(InputMethodManager::class.java)?.hideSoftInputFromWindow(it.windowToken, 0) }
                    }
                }
            } else {
                LaunchedEffect(Unit) { box = null; hidden = false }
            }
        }
        if (media) MediaPanel(r) { media = false }
    }
    if (timing) TimerDialog({ timing = false }, r::startTimer)
    r.force?.let { a ->
        val label = if (a == "restart") "Restart" else "Shut down"
        Confirm(
            "The PC is locked", "Someone is still signed in. If you go on, their open programs close and unsaved work is lost.",
            "$label anyway", { r.force = null },
        ) { r.power(a, forced = true) }
    }
    asking?.let { p ->
        // Nothing on the internet can wake a PC at home.
        val stuck = if (r.away != null && p.action != "restart") " You are away from home: you cannot turn it on again from here." else ""
        val ask = if (stuck.isEmpty()) p.ask.orEmpty() else p.ask.orEmpty().removeSuffix(" You can wake it from this phone at home.") + stuck
        Confirm("${p.label} ${r.pc?.name.orEmpty()}?", ask, p.label, { asking = null }) { r.power(p.action) }
    }
}

@Composable
private fun plannedText(p: Planned): String {
    var now by remember { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    LaunchedEffect(p) {
        while (true) {
            now = SystemClock.elapsedRealtime()
            delay(2000)
        }
    }
    val m = p.minutes(now)
    val what = if (p.action == "sleep") "Sleeps" else "Shuts down"
    return if (m <= 1) "$what in less than a minute" else "$what in " + (if (m >= 60) "${m / 60} h " else "") + "${m % 60} min"
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TimerDialog(close: () -> Unit, start: (String, Int, Boolean) -> Unit) {
    var action by remember { mutableStateOf("shutdown") }
    var minutes by remember { mutableIntStateOf(60) }
    var force by remember { mutableStateOf(false) }
    val sleep = action == "sleep"
    AlertDialog(
        onDismissRequest = close,
        title = { Text("Timer") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Choice("Shut down", !sleep) { action = "shutdown" }
                    Choice("Sleep", sleep) { action = "sleep" }
                }
                FlowRow(Modifier.padding(top = 16.dp), Arrangement.spacedBy(6.dp), Arrangement.spacedBy(6.dp)) {
                    listOf(5, 15, 30, 45, 60, 90, 120, 180).forEach { m ->
                        Choice(if (m < 60 || m % 60 != 0) "$m min" else "${m / 60} h", m == minutes) { minutes = m }
                    }
                }
                if (!sleep) Row(Modifier.padding(top = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text("Even if the PC is locked or has unsaved work", Modifier.weight(1f).padding(end = 12.dp), color = Paper)
                    Toggle(force, "Shut down anyway") { force = it }
                }
                Text(
                    when {
                        sleep -> "Programs stay open."
                        force -> "Unsaved work in open programs is lost."
                        else -> "If the PC is locked or a program has unsaved work, it stays on."
                    } + " The timer runs on the PC, so this phone can disconnect.",
                    Modifier.padding(top = 12.dp), color = Soft, fontSize = 14.sp, lineHeight = 20.sp,
                )
            }
        },
        confirmButton = { TextButton({ close(); start(action, minutes, force && !sleep) }) { Text("Start") } },
        dismissButton = { TextButton(close) { Text("Cancel") } },
    )
}

private class Shortcut(val label: String, val key: String, vararg val mods: String)

private val shortcuts = listOf(
    Shortcut("Show desktop", "d", "win"), Shortcut("Switch window", "tab", "alt"),
    Shortcut("All windows", "tab", "win"), Shortcut("File Explorer", "e", "win"),
    Shortcut("Save screenshot", "printscreen", "win"), Shortcut("Task Manager", "esc", "ctrl", "shift"),
    Shortcut("Close window", "f4", "alt"),
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MediaPanel(r: Remote, close: () -> Unit) {
    LaunchedEffect(Unit) { r.askVolume() }
    val none = remember { MutableInteractionSource() }
    Box(Modifier.fillMaxSize().clickable(none, null, onClickLabel = "Close", onClick = close), Alignment.BottomCenter) {
        Column(
            Modifier.padding(12.dp).widthIn(max = 520.dp).fillMaxWidth().clip(RoundedCornerShape(26.dp))
                .background(Color(0xFF1E2849)).clickable(remember { MutableInteractionSource() }, null) {}
                .verticalScroll(rememberScrollState()).padding(16.dp),
        ) {
            Row(Modifier.fillMaxWidth(), Arrangement.SpaceEvenly) {
                Icon(R.drawable.ic_prev, "Previous") { r.shortcut("prev") }
                Icon(R.drawable.ic_rewind, "Back") { r.shortcut("left") }
                Icon(R.drawable.ic_play, "Play or pause") { r.shortcut("play") }
                Icon(R.drawable.ic_forward, "Forward") { r.shortcut("right") }
                Icon(R.drawable.ic_next, "Next") { r.shortcut("next") }
            }
            Row(Modifier.fillMaxWidth().padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(if (r.muted) R.drawable.ic_mute else R.drawable.ic_sound, if (r.muted) "Unmute the PC" else "Mute the PC", r.muted) { r.toggleMute() }
                Slider(
                    r.volume ?: 0f, r::changeVolume, Modifier.weight(1f).padding(horizontal = 8.dp).semantics { contentDescription = "PC volume" },
                    enabled = r.volume != null,
                )
                Text(r.volume?.let { "${(it * 100).roundToInt()}%" } ?: "–", Modifier.width(44.dp), color = Soft, fontSize = 14.sp)
            }
            Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f).padding(end = 12.dp)) {
                    Text("Play the PC's sound on this phone")
                    Text("The PC keeps playing too. Mute it here if you only want the phone.", color = Soft, fontSize = 13.sp, lineHeight = 18.sp)
                }
                Toggle(r.listen, "Sound on this phone") { r.toggleListen() }
            }
            FlowRow(Modifier.fillMaxWidth().padding(top = 16.dp), Arrangement.spacedBy(6.dp), Arrangement.spacedBy(6.dp)) {
                Choice("Files", false) { r.showFiles(true) }
                val cast = castStarter()
                val on = Casting.state != Casting.State.Off
                Choice(if (on) "Stop showing this phone" else "Show this phone on the PC", on) { close(); cast() }
                Choice("Copy PC's clipboard here", false) { r.clip.toPhone() }
                Choice("Send my clipboard to the PC", false) { r.clip.toPc() }
            }
            Text("Shortcuts", Modifier.padding(top = 16.dp), color = Soft, fontSize = 13.sp)
            FlowRow(Modifier.fillMaxWidth().padding(top = 8.dp), Arrangement.spacedBy(6.dp), Arrangement.spacedBy(6.dp)) {
                shortcuts.forEach { s -> Choice(s.label, false) { r.shortcut(s.key, *s.mods) } }
            }
        }
    }
}

@Composable
private fun Toggle(on: Boolean, label: String, change: (Boolean) -> Unit) = Switch(
    on, change, Modifier.semantics { contentDescription = label },
    colors = SwitchDefaults.colors(uncheckedThumbColor = Paper, uncheckedTrackColor = Line, uncheckedBorderColor = Soft),
)

@Composable
private fun Choice(label: String, on: Boolean, onClick: () -> Unit) = Surface(
    onClick, Modifier.height(44.dp).semantics { selected = on }, shape = RoundedCornerShape(14.dp),
    color = if (on) Lit else Raised, contentColor = if (on) Go else Paper,
) { Box(Modifier.padding(horizontal = 14.dp), Alignment.Center) { Text(label, fontFamily = Brand, fontWeight = FontWeight.Medium, fontSize = 13.sp, maxLines = 1) } }

/** Hides the clock and navigation bars while [on]. */
@Composable
private fun FullScreen(on: Boolean) {
    val view = LocalView.current
    DisposableEffect(on) {
        val window = (view.context as? Activity)?.window
        val bars = window?.let { WindowCompat.getInsetsController(it, view) }
        if (on) {
            bars?.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            bars?.hide(WindowInsetsCompat.Type.systemBars())
        }
        onDispose { if (on) bars?.show(WindowInsetsCompat.Type.systemBars()) }
    }
}

/**
 * Gives every finger that landed here to [touch]. Read here and not in the views: a view gets
 * nothing while the first finger is somewhere else, such as holding Left click.
 */
private fun Modifier.fingers(key: Any?, touch: (List<Touchpad.Finger>, Long) -> Unit, cancel: () -> Unit) = pointerInput(key) {
    try {
        awaitPointerEventScope {
            while (true) {
                val e = awaitPointerEvent()
                touch(
                    e.changes.filter { it.pressed }.map { Touchpad.Finger(it.id.value.toInt(), it.position.x, it.position.y) },
                    e.changes.maxOf { it.uptimeMillis },
                )
                e.changes.forEach { it.consume() }
            }
        }
    } finally {
        cancel()
    }
}

@Composable
private fun Pad(r: Remote, modifier: Modifier, before: () -> Unit) {
    var view by remember { mutableStateOf<TouchpadView?>(null) }
    val first by rememberUpdatedState(before)
    Box(modifier.padding(horizontal = 12.dp).clip(RoundedCornerShape(24.dp)).background(Card)) {
        AndroidView(
            factory = { c ->
                TouchpadView(c, object : Touchpad.Out {
                    override fun move(dx: Int, dy: Int) = r.move(dx, dy)
                    override fun scroll(v: Int, h: Int) = r.scroll(v, h)
                    override fun click(button: String) { first(); r.click(button) }
                    override fun hold(down: Boolean) { if (down) first(); r.button("left", down) }
                }).also { view = it }
            },
            update = { it.pad.speed = r.speed },
            modifier = Modifier.fillMaxSize(),
        )
        Box(Modifier.fillMaxSize().fingers(view, { f, t -> view?.touch(f, t) }, { view?.cancel() }))
    }
}

@Composable
private fun PcScreen(r: Remote, modifier: Modifier, before: () -> Unit) {
    var view by remember { mutableStateOf<ScreenView?>(null) }
    val first by rememberUpdatedState(before)
    DisposableEffect(Unit) { onDispose { r.closeScreen() } }
    Box(modifier.clipToBounds().background(Color.Black), Alignment.Center) {
        AndroidView(
            factory = { c ->
                lateinit var v: ScreenView
                v = ScreenView(c, object : Glass.Out {
                    override fun place(x: Int, y: Int) = r.place(x, y)
                    override fun scroll(v: Int, h: Int) = r.scroll(v, h)
                    override fun click(button: String) { first(); r.click(button) }
                    override fun hold(down: Boolean) { if (down) first(); r.button("left", down) }
                }, object : ScreenView.Events {
                    override fun surface(s: Surface?) { if (s != null) r.openScreen(s, v) else r.closeScreen() }
                })
                v.also { view = it }
            },
            modifier = Modifier.fillMaxSize(),
        )
        Box(Modifier.fillMaxSize().fingers(view, { f, t -> view?.touch(f, t) }, { view?.cancel() }))
        r.screenNote?.let { Text(it, Modifier.padding(16.dp), color = Soft, fontSize = 14.sp) }
    }
}

@Composable
fun Icon(@DrawableRes id: Int, label: String, on: Boolean = false, onClick: () -> Unit) = IconButton(
    onClick, Modifier.size(48.dp).clip(CircleShape).background(if (on) Lit else Color.Transparent),
) { androidx.compose.material3.Icon(painterResource(id), label, tint = if (on) Go else Paper) }

/** A real button: down when touched, up when released, so it can hold while the other hand moves. */
@Composable
private fun MouseButton(label: String, shape: RoundedCornerShape, modifier: Modifier, press: (Boolean) -> Unit) {
    var down by remember { mutableStateOf(false) }
    val now by rememberUpdatedState(press)
    Box(
        modifier.height(56.dp).clip(shape).background(if (down) Go else Card)
            .semantics { role = Role.Button; onClick(label) { now(true); now(false); true } }
            .pointerInput(Unit) {
                awaitEachGesture {
                    awaitFirstDown()
                    down = true
                    now(true)
                    try { waitForUpOrCancellation() } finally { down = false; now(false) }
                }
            },
        Alignment.Center,
    ) { Text(label, color = if (down) OnGo else Soft, fontFamily = Brand, fontWeight = FontWeight.Medium, fontSize = 13.sp) }
}

private val modKeys = listOf("ctrl" to "Ctrl", "alt" to "Alt", "shift" to "Shift", "win" to "Win")
private val plainKeys = listOf(
    "win" to "Start", "enter" to "Enter", "backspace" to "⌫", "esc" to "Esc", "tab" to "Tab",
    "left" to "←", "down" to "↓", "up" to "↑", "right" to "→", "delete" to "Del",
    "home" to "Home", "end" to "End", "pageup" to "PgUp", "pagedown" to "PgDn",
) + (1..12).map { "f$it" to "F$it" }

@Composable
private fun Keys(r: Remote, before: () -> Unit) = Row(
    Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(12.dp, 0.dp, 12.dp, 10.dp),
    Arrangement.spacedBy(6.dp),
) {
    modKeys.forEach { (k, label) -> Cap(label, k in r.mods) { r.toggle(k) } }
    plainKeys.forEach { (k, label) -> Cap(label, false) { before(); r.key(k) } }
}

@Composable
private fun Cap(label: String, on: Boolean, onClick: () -> Unit) = Surface(
    onClick, Modifier.height(44.dp).widthIn(min = 48.dp), shape = RoundedCornerShape(14.dp),
    color = if (on) Go else Card, contentColor = if (on) OnGo else Paper,
) { Box(Modifier.padding(horizontal = 12.dp), Alignment.Center) { Text(label, fontSize = 15.sp) } }
