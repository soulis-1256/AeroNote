package app.aeronote

import android.os.Bundle
import android.content.Intent
import android.view.ActionMode
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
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
    private var activeFloatingActionModes by mutableIntStateOf(0)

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
                selectionToolbarVisible = activeFloatingActionModes > 0,
            )
        }
    }

    override fun onActionModeStarted(mode: ActionMode?) {
        super.onActionModeStarted(mode)
        if (mode?.type == ActionMode.TYPE_FLOATING) {
            activeFloatingActionModes += 1
        }
    }

    override fun onActionModeFinished(mode: ActionMode?) {
        super.onActionModeFinished(mode)
        if (mode?.type == ActionMode.TYPE_FLOATING) {
            activeFloatingActionModes = (activeFloatingActionModes - 1).coerceAtLeast(0)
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
        activeFloatingActionModes = 0
        viewModel.onForegroundChanged(false)
    }
}
