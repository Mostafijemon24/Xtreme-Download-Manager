package com.xdmmanager.xdm

import android.app.Activity
import android.content.Intent
import android.os.Build
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONArray
import java.util.ArrayDeque

/**
 * Small bridge used by the Rust side: collects text shared to XDM, and starts or
 * stops the keep-alive notification while downloads are running.
 */
@TauriPlugin
class XdmPlugin(private val activity: Activity) : Plugin(activity) {
    companion object {
        private val shared = ArrayDeque<String>()
        private val lock = Any()

        /** Called from MainActivity when a Share / Open-with intent arrives. */
        fun enqueue(text: String) {
            val t = text.trim()
            if (t.isEmpty()) return
            synchronized(lock) { shared.addLast(t) }
        }

        fun takeAll(): List<String> {
            synchronized(lock) {
                val out = shared.toList()
                shared.clear()
                return out
            }
        }
    }

    @Command
    fun sync(invoke: Invoke) {
        val args = invoke.parseArgs(SyncArgs::class.java)
        val active = args.active ?: 0
        val text = args.text ?: ""
        if (active > 0) {
            KeepAliveService.start(activity, text.ifBlank { "$active download${if (active == 1) "" else "s"}" })
        } else {
            KeepAliveService.stop(activity)
        }
        val taken = takeAll()
        val reply = JSObject()
        reply.put("shared", JSONArray(taken))
        invoke.resolve(reply)
    }
}

@app.tauri.annotation.InvokeArg
class SyncArgs {
    var active: Int? = null
    var text: String? = null
}
