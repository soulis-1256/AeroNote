package app.aeronote

import android.content.Context
import android.util.Log
import androidx.work.CoroutineWorker
import androidx.work.WorkerParameters
import app.aeronote.data.LanMulticastController
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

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
        var syncedAny = false
        return try {
            if (startedHere) bridge.startBackgroundListener()
            // Brief discovery window for mDNS; syncAllPairedPeersBackground() also falls back
            // to each paired device's last known LAN IP / remote route if multicast was dropped
            // by Wi-Fi power-save.
            for (attempt in 0 until 5) {
                if (app.foreground || app.syncPaused) return Result.success()
                if (bridge.listPeers().any { it.paired && (it.online || settings.remoteAddresses.containsKey(it.id)) }) break
                delay(400)
            }
            if (!app.syncPaused && !app.foreground && bridge.getSettings().autoSyncWifi) {
                val reports = bridge.syncAllPairedPeersBackground()
                syncedAny = reports.isNotEmpty()
            }
            app.refreshWidgets().join()
            Result.success()
        } catch (e: app.aeronote.ffi.FfiException) {
            Log.w("AeroNoteSync", "Background sync worker error: ${e.message}")
            if (runAttemptCount < 2) Result.retry() else Result.success()
        } finally {
            multicast.release()
            if (syncedAny && !app.foreground) {
                // Brief grace window so any final QUIC ack drains cleanly before closing the socket.
                delay(150)
            }
            if (!app.foreground) {
                withContext(NonCancellable) { bridge.stopLanSync() }
            }
        }
    }
}
