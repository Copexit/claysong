// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.claysong.android.game

import android.net.LocalSocket
import android.net.LocalSocketAddress
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import org.json.JSONObject

/**
 * Lightweight asynchronous client for the native engine's `@claysong_ctl`
 * abstract Unix domain socket. Allows live updates (such as instant Cover <->
 * Inner FOV switching on fold/unfold) without restarting the game.
 *
 * Fails silently and gracefully whenever the socket is not open.
 */
object ControlBridgeClient {

    const val SOCKET_NAME: String = "claysong_ctl"
    private const val SOCKET_TIMEOUT_MS: Int = 500

    private val defaultScope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    fun optionSetJson(name: String, value: Any): String =
        JSONObject()
            .put("cmd", "option_set")
            .put("name", name)
            .put("value", value)
            .toString()

    fun vkFlagJson(name: String, value: Any): String =
        JSONObject()
            .put("cmd", "vk_flag")
            .put("name", name)
            .put("val", value)
            .toString()

    fun sendOptionSet(name: String, value: Any, scope: CoroutineScope? = null) {
        sendRawAsync(optionSetJson(name, value), scope)
    }

    fun sendVkFlag(name: String, value: Any, scope: CoroutineScope? = null) {
        sendRawAsync(vkFlagJson(name, value), scope)
    }

    fun sendRawAsync(jsonCommand: String, scope: CoroutineScope? = null) {
        val targetScope = scope ?: defaultScope
        targetScope.launch(Dispatchers.IO) {
            runCatching {
                LocalSocket().use { socket ->
                    socket.connect(LocalSocketAddress(SOCKET_NAME, LocalSocketAddress.Namespace.ABSTRACT))
                    socket.soTimeout = SOCKET_TIMEOUT_MS
                    val payload = (jsonCommand + "\n").toByteArray(Charsets.UTF_8)
                    socket.outputStream.write(payload)
                    socket.outputStream.flush()
                }
            }
        }
    }
}
