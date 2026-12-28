package app.aeronote.ui.state

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import androidx.core.content.pm.PackageInfoCompat
import app.aeronote.BuildConfig
import app.aeronote.ffi.AndroidUpdate
import java.io.File

sealed class AppUpdate(val message: String, val action: String? = null) {
    data object Idle : AppUpdate("Check GitHub for new releases.", "Check")
    data object Checking : AppUpdate("Checking for updates…")
    data object Current : AppUpdate("You’re up to date.", "Check")
    class Available(val release: AndroidUpdate) : AppUpdate("${release.tag()} is available.", "Download")
    data object Downloading : AppUpdate("Downloading and verifying…")
    class Ready(val apk: File) : AppUpdate("Update ready to install.", "Install")
    class Failed(message: String) : AppUpdate(message, "Retry")
    data object Unsupported : AppUpdate("In-app updates require the official ARM64 release build.")

    val available get() = this is Available || this is Ready
}

internal fun downloadUpdate(context: Context, release: AndroidUpdate): File {
    val apk = File(release.download(context.cacheDir.absolutePath))
    try {
        @Suppress("DEPRECATION")
        val info = checkNotNull(context.packageManager.getPackageArchiveInfo(apk.absolutePath, 0))
        check(matchesRelease(info.packageName, info.versionName, PackageInfoCompat.getLongVersionCode(info), release.tag()))
        return apk
    } catch (error: Throwable) {
        apk.delete()
        throw error
    }
}

internal fun matchesRelease(packageName: String, version: String?, code: Long, tag: String): Boolean =
    packageName == BuildConfig.APPLICATION_ID && version != null && "v$version" == tag && code > BuildConfig.VERSION_CODE

internal fun canInstallUpdate() = !BuildConfig.DEBUG && "arm64-v8a" in Build.SUPPORTED_ABIS

internal fun installerIntent(context: Context, apk: File): Intent {
    if (!context.packageManager.canRequestPackageInstalls()) {
        return Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.fromParts("package", context.packageName, null))
    }
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", apk)
    return Intent(Intent.ACTION_VIEW)
        .setDataAndType(uri, "application/vnd.android.package-archive")
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
}
