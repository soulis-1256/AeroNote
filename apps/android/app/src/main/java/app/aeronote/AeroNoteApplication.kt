package app.aeronote

import android.app.Application
import android.content.Context
import android.os.PowerManager
import androidx.work.*
import kotlinx.coroutines.*
import java.util.concurrent.TimeUnit
import app.aeronote.data.LanMulticastController
import app.aeronote.data.PreferencesStore
import app.aeronote.ffi.AeroNoteBridge
import app.aeronote.ffi.openBridge
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.io.File

class AeroNoteApplication : Application() {
    lateinit var preferencesStore: PreferencesStore
        private set
    lateinit var multicastController: LanMulticastController
        private set

    private val bridgeMutex = Mutex()
    @Volatile
    private var bridgeInstance: AeroNoteBridge? = null

    override fun onCreate() {
        super.onCreate()
        preferencesStore = PreferencesStore(this)
        multicastController = LanMulticastController(this)
        // Ensure periodic background sync remains scheduled with current network constraints
        // even when the process is restarted silently by WorkManager or the system.
        appScope.launch {
            val peersFile = File(vaultDirectory(), ".aeronote/peers.toml")
            if (!peersFile.exists()) return@launch
            runCatching {
                val bridge = getOrOpenBridge()
                val settings = bridge.getSettings()
                val hasPaired = bridge.listPeers().any { it.paired }
                schedulePeriodicSync(
                    enabled = settings.autoSyncWifi && hasPaired && !syncPaused,
                    hasRemoteAddresses = settings.remoteAddresses.isNotEmpty(),
                )
            }
        }
    }

    fun vaultDirectory(): File {
        val dir = File(filesDir, "AeroNote")
        if (!dir.exists()) {
            dir.mkdirs()
        }
        return dir
    }

    suspend fun getOrOpenBridge(): AeroNoteBridge {
        bridgeInstance?.let { return it }
        return bridgeMutex.withLock {
            bridgeInstance?.let { return it }
            val opened = openBridge(vaultDirectory().absolutePath)
            bridgeInstance = opened
            opened
        }
    }

    fun isIgnoringBatteryOptimizations(): Boolean {
        val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return false
        return runCatching { pm.isIgnoringBatteryOptimizations(packageName) }.getOrDefault(false)
    }

    @Volatile var foreground = false
    @Volatile var syncPaused = false
    val syncMutex = Mutex()
    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val widgetMutex = Mutex()
    fun refreshWidgets(task: android.content.Intent? = null) = appScope.launch {
        widgetMutex.withLock {
            try {
                NotesWidget.refresh(this@AeroNoteApplication, task)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                android.util.Log.w("AeroNote", "Widget refresh failed (${error.javaClass.simpleName})")
            }
        }
    }

    private fun networkConstraints(hasRemoteAddresses: Boolean): Constraints =
        Constraints.Builder()
            .setRequiredNetworkType(
                if (hasRemoteAddresses) NetworkType.CONNECTED else NetworkType.UNMETERED
            )
            .build()

    fun schedulePeriodicSync(enabled: Boolean, hasRemoteAddresses: Boolean = false) {
        val manager = WorkManager.getInstance(this)
        if (!enabled) {
            manager.cancelUniqueWork("sync")
            manager.cancelUniqueWork("reconcile")
            return
        }
        val request = PeriodicWorkRequestBuilder<SyncWorker>(15, TimeUnit.MINUTES)
            .setConstraints(networkConstraints(hasRemoteAddresses))
            .build()
        manager.enqueueUniquePeriodicWork("reconcile", ExistingPeriodicWorkPolicy.UPDATE, request)
    }

    fun aeronoteSyncLater(delaySeconds: Long = 5, hasRemoteAddresses: Boolean = false) {
        val request = OneTimeWorkRequestBuilder<SyncWorker>()
            .setConstraints(networkConstraints(hasRemoteAddresses))
            .setInitialDelay(delaySeconds, TimeUnit.SECONDS)
            .build()
        WorkManager.getInstance(this).enqueueUniqueWork("sync", ExistingWorkPolicy.REPLACE, request)
    }
}
