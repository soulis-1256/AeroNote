package app.aeronote

import android.content.Context
import androidx.work.CoroutineWorker
import androidx.work.WorkerParameters
import app.aeronote.data.LanMulticastController
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.withLock

class SyncWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result = withContext(Dispatchers.IO) {
        val app = applicationContext as AeroNoteApplication
        app.syncMutex.withLock { sync(app) }
    }

    private suspend fun sync(app: AeroNoteApplication): Result {
        if (app.foreground || app.syncPaused) return Result.success()
        val bridge = app.getOrOpenBridge()
        val settings = bridge.getSettings()
        if (!settings.autoSyncWifi || bridge.listPeers().none { it.paired }) return Result.success()
        // The worker owns its multicast lease independently of the visible activity.
        val multicast = LanMulticastController(app)
        multicast.acquire()
        val startedHere = !bridge.isLanSyncRunning()
        return try {
            if (startedHere) bridge.startBackgroundListener()
            for (attempt in 0 until 10) {
                if (bridge.listPeers().any { it.paired && (it.online || settings.remoteAddresses.containsKey(it.id)) }) break
                delay(400)
            }
            if (!app.syncPaused && !app.foreground && bridge.getSettings().autoSyncWifi) bridge.syncAllPairedPeers()
            app.refreshWidgets().join()
            Result.success()
        } catch (e: app.aeronote.ffi.FfiException) {
            if (runAttemptCount < 3) Result.retry() else Result.failure()
        } finally {
            multicast.release()
            if (!app.foreground) kotlinx.coroutines.withContext(kotlinx.coroutines.NonCancellable) { bridge.stopLanSync() }
        }
    }
}
