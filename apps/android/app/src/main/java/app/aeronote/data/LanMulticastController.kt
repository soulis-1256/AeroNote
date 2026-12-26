package app.aeronote.data

import android.content.Context
import android.net.wifi.WifiManager

/**
 * Manages Android's `WifiManager.MulticastLock` so mDNS LAN peer discovery (`_aeronote._udp`)
 * receives multicast packets strictly while the app is foregrounded or actively syncing,
 * conserving battery when backgrounded.
 */
class LanMulticastController(context: Context) {
    private val wifiManager: WifiManager? =
        context.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
    private var lock: WifiManager.MulticastLock? = null

    @Synchronized
    fun acquire() {
        runCatching {
            val current = lock ?: wifiManager?.createMulticastLock("AeroNoteLanMdns")?.apply {
                setReferenceCounted(false)
            }
            lock = current
            if (current != null && !current.isHeld) {
                current.acquire()
            }
        }
    }

    @Synchronized
    fun release() {
        runCatching {
            val current = lock
            if (current != null && current.isHeld) {
                current.release()
            }
        }
    }
}
