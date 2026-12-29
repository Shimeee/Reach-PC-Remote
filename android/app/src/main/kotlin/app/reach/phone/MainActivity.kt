package app.reach.phone

import android.app.Application
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.SystemBarStyle
import androidx.activity.viewModels
import androidx.compose.runtime.LaunchedEffect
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

    // In the background the connection closes; coming back opens it again.
    override fun onStop() {
        super.onStop()
        if (isChangingConfigurations) return
        resume = holder.remote.link == Link.On || holder.remote.link == Link.Trying
        if (resume) holder.remote.disconnect()
    }

    override fun onStart() {
        super.onStart()
        if (resume) holder.remote.connect()
        resume = false
    }
}
