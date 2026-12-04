package com.xdmmanager.xdm

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.activity.enableEdgeToEdge
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    seedBundledTools()
    captureShare(intent)
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    setIntent(intent)
    captureShare(intent)
  }

  /**
   * Copies the yt-dlp Python program out of the APK into the app's private storage,
   * where the Rust engine expects it (tools/yt-dlp/yt-dlp). Python and FFmpeg stay as
   * native libraries and are unpacked by Rust on first use.
   */
  private fun seedBundledTools() {
    try {
      val dest = File(filesDir, "tools/yt-dlp/yt-dlp")
      val stamp = File(filesDir, "tools/yt-dlp/yt-dlp.stamp")
      val version = packageManager.getPackageInfo(packageName, 0).versionName ?: "1"
      if (stamp.takeIf { it.isFile }?.readText() == version && dest.isFile) return
      dest.parentFile?.mkdirs()
      assets.open("tools/yt-dlp").use { input ->
        dest.outputStream().use { output -> input.copyTo(output) }
      }
      dest.setExecutable(true, false)
      stamp.writeText(version)
    } catch (e: Exception) {
      // The install button in Settings still downloads the same official file.
      android.util.Log.w("XDM", "couldn't copy bundled yt-dlp: $e")
    }
  }

  /** Accepts Share → XDM and Open with → XDM for a link or a piece of text. */
  private fun captureShare(intent: Intent?) {
    if (intent == null) return
    when (intent.action) {
      Intent.ACTION_SEND -> {
        val text = intent.getStringExtra(Intent.EXTRA_TEXT)
          ?: intent.getStringExtra(Intent.EXTRA_SUBJECT)
          ?: readUri(intent.getParcelableExtra(Intent.EXTRA_STREAM))
        if (!text.isNullOrBlank()) XdmPlugin.enqueue(text)
      }
      Intent.ACTION_VIEW, Intent.ACTION_SENDTO -> {
        intent.dataString?.let { XdmPlugin.enqueue(it) }
      }
    }
  }

  private fun readUri(uri: Uri?): String? {
    if (uri == null) return null
    return try {
      contentResolver.openInputStream(uri)?.use { stream ->
        BufferedReader(InputStreamReader(stream)).readText().take(8_000)
      }
    } catch (_: Exception) {
      uri.toString()
    }
  }
}
