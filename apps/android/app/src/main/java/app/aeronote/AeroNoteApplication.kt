package app.aeronote

import android.app.Application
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

    private val network = Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build()
    fun schedulePeriodicSync(enabled: Boolean) {
        val manager = WorkManager.getInstance(this)
        if (!enabled) {
            manager.cancelUniqueWork("sync")
            manager.cancelUniqueWork("reconcile")
            return
        }
        val request = PeriodicWorkRequestBuilder<SyncWorker>(15, TimeUnit.MINUTES).setConstraints(network).build()
        manager.enqueueUniquePeriodicWork("reconcile", ExistingPeriodicWorkPolicy.KEEP, request)
    }

    fun aeronoteSyncLater(delaySeconds: Long = 5) {
        val request = OneTimeWorkRequestBuilder<SyncWorker>().setConstraints(network)
            .setInitialDelay(delaySeconds, TimeUnit.SECONDS).build()
        WorkManager.getInstance(this).enqueueUniqueWork("sync", ExistingWorkPolicy.KEEP, request)
    }
}
