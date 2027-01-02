package minicode.lansocket

import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.sharedobjects.SharedObject

class LanSocketModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("LanSocket")

    Class(LanSocket::class) {
      Constructor {
        LanSocket(appContext)
      }

      Function("connect") { socket: LanSocket, url: String, certSha256: String, subprotocol: String, token: String ->
        socket.connect(url, certSha256, subprotocol, token)
      }

      Function("sendText") { socket: LanSocket, text: String ->
        socket.connection?.send(text)
      }

      Function("sendBinary") { socket: LanSocket, data: ByteArray ->
        socket.connection?.send(data)
      }

      Function("delivered") { socket: LanSocket ->
        socket.connection?.delivered()
      }

      Function("close") { socket: LanSocket, code: Int, reason: String ->
        socket.connection?.close(code, reason)
      }
    }
  }
}

class LanSocket(appContext: AppContext) : SharedObject(appContext), PinnedWebSocketEvents {
  var connection: PinnedWebSocket? = null
    private set

  fun connect(url: String, certSha256: String, subprotocol: String, token: String) {
    if (connection != null) return
    connection = PinnedWebSocket(url, certSha256, subprotocol, token, this).also { it.connect() }
  }

  override fun sharedObjectDidRelease() {
    connection?.close(1000, "")
  }

  override fun opened() = emit("open")

  override fun text(text: String) = emit("text", text)

  override fun binary(data: ByteArray) = emit("binary", data)

  override fun closed(code: Int, reason: String) = emit("close", mapOf("code" to code, "reason" to reason))
}
