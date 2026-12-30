package app.reach.phone

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

private val day = DateTimeFormatter.ofPattern("d MMM yyyy", Locale.ENGLISH)

@Composable
fun FilesScreen(r: Remote) {
    val b = r.browser
    val context = LocalContext.current
    val spots = remember { mutableMapOf<String, LazyListState>() }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { Transfers.send(context, it) }
    val back = { if (b.way.isEmpty()) r.showFiles(false) else b.up() }
    BackHandler(onBack = back)
    LaunchedEffect(Unit) { if (b.items == null) b.load() }
    AskToNotify()

    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(R.drawable.ic_back, "Back", onClick = back)
            Column(Modifier.weight(1f).padding(horizontal = 6.dp)) {
                Text(b.way.lastOrNull()?.name ?: "Files", fontFamily = Brand, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text("On ${r.pc?.name.orEmpty()}", color = Soft, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Button({ pick.launch(arrayOf("*/*")) }, Modifier.padding(end = 6.dp), shape = RoundedCornerShape(12.dp)) { Text("Send files") }
        }
        Box(Modifier.fillMaxWidth().weight(1f)) {
            val items = b.items
            when {
                b.trouble != null -> Column(Modifier.align(Alignment.Center).padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(b.trouble.orEmpty(), color = Amber, textAlign = TextAlign.Center)
                    TextButton({ b.load() }, Modifier.padding(top = 8.dp)) { Text("Try again") }
                }
                items == null -> LinearProgressIndicator(Modifier.fillMaxWidth(), trackColor = Card)
                items.isEmpty() -> Text("This folder is empty.", Modifier.align(Alignment.Center), color = Soft)
                else -> LazyColumn(Modifier.fillMaxSize(), spots.getOrPut(b.path) { LazyListState() }) {
                    items(items, { it.path }) { i ->
                        Entry(i) { if (i.folder) b.enter(i) else Transfers.fetch(context, i) }
                    }
                    if (b.more > 0) item { Text("${b.more} more are not shown.", Modifier.padding(20.dp), color = Soft, fontSize = 14.sp) }
                }
            }
        }
        if (Transfers.all.isEmpty()) {
            Text(
                "Tap a file to copy it to this phone. Files you send arrive in Downloads on the PC.",
                Modifier.fillMaxWidth().background(Card).padding(20.dp, 14.dp), color = Soft, fontSize = 13.sp, lineHeight = 18.sp,
            )
        } else TransferList()
    }
}

@Composable
private fun Entry(i: Item, open: () -> Unit) = Row(
    Modifier.fillMaxWidth().clickable(onClickLabel = if (i.folder) "Open" else "Copy to this phone", onClick = open)
        .heightIn(min = 60.dp).padding(20.dp, 8.dp),
    verticalAlignment = Alignment.CenterVertically,
) {
    Icon(painterResource(if (i.folder) R.drawable.ic_folder else R.drawable.ic_file), null, tint = if (i.folder) Go else Soft)
    Column(Modifier.weight(1f).padding(start = 16.dp)) {
        Text(i.name, Modifier.fillMaxWidth(), maxLines = 2, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Left)
        if (!i.folder) Text(
            sizeText(i.size) + "  ·  " + day.format(Instant.ofEpochSecond(i.time).atZone(ZoneId.systemDefault())), color = Soft, fontSize = 13.sp,
        )
    }
}

@Composable
private fun TransferList() = Column(Modifier.fillMaxWidth().background(Card)) {
    val context = LocalContext.current
    Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        val left = Transfers.all.count { it.step == Step.Waiting || it.step == Step.Running }
        Text(if (left == 0) "Finished" else "Copying, $left left", Modifier.weight(1f), fontFamily = Brand, fontWeight = FontWeight.SemiBold)
        if (left == 0) TextButton({ Transfers.clear() }) { Text("Clear") } else TextButton({ Transfers.dropAll() }) { Text("Cancel all") }
    }
    LazyColumn(Modifier.fillMaxWidth().heightIn(max = 230.dp)) {
        // The newest is what you just did, so it is on top.
        items(Transfers.all.asReversed(), { it.id }) { t ->
            Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp, bottom = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(t.name ?: "File", Modifier.fillMaxWidth(), fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Left)
                    Text(
                        when (t.step) {
                            Step.Waiting -> "Waiting"
                            Step.Running -> sizeText(t.done) + if (t.size > 0) " of ${sizeText(t.size)}" else ""
                            Step.Done -> if (t.toPc) "Sent to Downloads on the PC" else "Saved in Downloads, folder Reach"
                            Step.Failed -> t.trouble.orEmpty()
                        },
                        color = if (t.step == Step.Failed) Amber else Soft, fontSize = 13.sp, lineHeight = 17.sp,
                    )
                    if (t.step == Step.Running) {
                        val m = Modifier.fillMaxWidth().padding(top = 6.dp).clip(RoundedCornerShape(2.dp))
                        if (t.size > 0) LinearProgressIndicator({ (t.done.toFloat() / t.size).coerceIn(0f, 1f) }, m, trackColor = Line)
                        else LinearProgressIndicator(m, trackColor = Line)
                    }
                }
                when (t.step) {
                    Step.Waiting, Step.Running -> TextButton({ Transfers.drop(t) }) { Text("Cancel") }
                    Step.Failed -> TextButton({ Transfers.retry(context, t) }) { Text("Try again") }
                    Step.Done -> t.result?.let { u -> TextButton({ show(context, u, t.name.orEmpty()) }) { Text("Open") } }
                }
            }
        }
    }
}

private fun show(context: Context, uri: Uri, name: String) {
    val i = Intent(Intent.ACTION_VIEW).setDataAndType(uri, TransferService.mime(name)).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    try {
        context.startActivity(i)
    } catch (_: ActivityNotFoundException) {
        Toast.makeText(context, "No app on this phone opens this kind of file.", Toast.LENGTH_LONG).show()
    }
}

/** Only for the progress of a copy, so it asks when the first one starts. */
@Composable
private fun AskToNotify() {
    if (Build.VERSION.SDK_INT < 33) return
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
    val busy = Transfers.all.isNotEmpty()
    LaunchedEffect(busy) { if (busy) ask.launch(Manifest.permission.POST_NOTIFICATIONS) }
}
