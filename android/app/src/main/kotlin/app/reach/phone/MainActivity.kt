package app.reach.phone

import android.app.Application
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.SystemBarStyle
import androidx.activity.viewModels
import androidx.compose.runtime.LaunchedEffect
import androidx.core.content.IntentCompat
import androidx.lifecycle.AndroidViewModel

class Holder(app: Application) : AndroidViewModel(app) {
    val remote = Remote(app)
    override fun onCleared() = remote.disconnect()
}

class MainActivity : ComponentActivity() {
    private val holder by viewModels<Holder>()
    private var resume = false

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        // Android repeats the old request when the app comes back from the recent apps.
        if (saved == null && intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) take(intent)
        val dark = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
        enableEdgeToEdge(dark, dark)
        // The volume keys belong to the PC's sound, also while it is silent.
        volumeControlStream = android.media.AudioManager.STREAM_MUSIC
        setContent {
            val r = holder.remote
            LaunchedEffect(r.link) {
                // The screen stays on only while it is being used as a remote.
                val on = WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
                if (r.link == Link.Off) window.clearFlags(on) else window.addFlags(on)
            }
            ReachApp(r)
        }
    }

    override fun onNewIntent(i: Intent) {
        super.onNewIntent(i)
        take(i)
    }

    private fun take(i: Intent) {
        val r = holder.remote
        when (i.action) {
            FILES -> r.showFiles(true)
            Intent.ACTION_SEND, Intent.ACTION_SEND_MULTIPLE -> {
                // Only what another app offers; a file:// address could name our own files.
                val files = IntentCompat.getParcelableArrayListExtra(i, Intent.EXTRA_STREAM, Uri::class.java)
                    ?: listOfNotNull(IntentCompat.getParcelableExtra(i, Intent.EXTRA_STREAM, Uri::class.java))
                val good = files.filter { it.scheme == "content" }
                val text = i.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()?.takeIf { good.isEmpty() && it.isNotEmpty() }
                if (good.isNotEmpty() || text != null) r.shared = Shared(good, text)
            }
        }
    }

    // In the background the connection closes; coming back opens it again.
    override fun onStop() {
        super.onStop()
        Transfers.visible = false
        if (isChangingConfigurations) return
        resume = holder.remote.link == Link.On || holder.remote.link == Link.Trying
        if (resume) holder.remote.disconnect()
    }

    override fun onStart() {
        super.onStart()
        Transfers.visible = true
        News.look()
        if (resume) holder.remote.connect()
        resume = false
    }

    companion object {
        const val FILES = "app.reach.phone.FILES"
    }
}
