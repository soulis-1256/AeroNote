package app.aeronote

import android.os.Bundle
import android.content.Intent
import androidx.core.splashscreen.SplashScreen.Companion.installSplashScreen
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.fragment.app.FragmentActivity
import app.aeronote.ui.AeroNoteApp
import app.aeronote.ui.state.AeroNoteViewModel

class MainActivity : FragmentActivity() {
    private val viewModel: AeroNoteViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        val splash = installSplashScreen()
        super.onCreate(savedInstanceState)
        splash.setKeepOnScreenCondition { viewModel.state.value.loading }
        splash.setOnExitAnimationListener { screen ->
            screen.view.animate().alpha(0f).setDuration(140).withEndAction { screen.remove() }.start()
        }
        if (savedInstanceState == null) openShortcut(intent)
        enableEdgeToEdge()

        setContent {
            AeroNoteApp(
                viewModel = viewModel,
                activity = this,
            )
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        openShortcut(intent)
    }

    private fun openShortcut(intent: Intent) {
        if (intent.component?.className != "$packageName.WidgetAction") return
        val action = intent.getStringExtra("widget") ?: return
        lifecycleScope.launch {
            viewModel.state.first { !it.loading }
            viewModel.prepareForWidget()
            when (action) {
                "notes" -> viewModel.navigateTo(app.aeronote.ui.state.ScreenRoute.Notes)
                "new", "check" -> viewModel.createNote(false, action == "check")
                else -> viewModel.openNote(action)
            }
        }
    }

    override fun onStart() {
        super.onStart()
        viewModel.onForegroundChanged(true)
    }

    override fun onStop() {
        super.onStop()
        viewModel.onForegroundChanged(false)
    }
}
