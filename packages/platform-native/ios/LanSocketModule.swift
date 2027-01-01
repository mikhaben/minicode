import ExpoModulesCore

public final class LanSocketModule: Module {
  public func definition() -> ModuleDefinition {
    Name("LanSocket")

    Class(LanSocket.self) {
      Constructor {
        LanSocket()
      }

      Function("connect") { (socket: LanSocket, url: URL, certSha256: String, subprotocol: String, token: String) in
        socket.connect(url: url, certSha256: certSha256, subprotocol: subprotocol, token: token)
      }

      Function("sendText") { (socket: LanSocket, text: String) in
        socket.connection?.send(text: text)
      }

      Function("sendBinary") { (socket: LanSocket, data: Data) in
        socket.connection?.send(binary: data)
      }

      Function("delivered") { (socket: LanSocket) in
        socket.connection?.delivered()
      }

      Function("close") { (socket: LanSocket, code: Int, reason: String) in
        socket.connection?.close(code: code, reason: reason)
      }
    }
  }
}

final class LanSocket: SharedObject, @unchecked Sendable {
  private(set) var connection: PinnedWebSocket?

  func connect(url: URL, certSha256: String, subprotocol: String, token: String) {
    guard connection == nil else { return }
    let opened = PinnedWebSocket(url: url, certSha256: certSha256, subprotocol: subprotocol, token: token) { [weak self] event in
      self?.forward(event)
    }
    connection = opened
    opened.connect()
  }

  override func sharedObjectDidRelease() {
    connection?.close(code: 1000, reason: "")
  }

  private func forward(_ event: PinnedWebSocketEvent) {
    switch event {
    case .opened: emit(event: "open")
    case .text(let text): emit(event: "text", payload: text)
    case .binary(let data): emit(event: "binary", payload: data)
    case .closed(let code, let reason): emit(event: "close", payload: LanSocketClose(code: code, reason: reason))
    }
  }
}

struct LanSocketClose: Record {
  @Field var code = 0
  @Field var reason = ""

  init() {}

  init(code: Int, reason: String) {
    self.code = code
    self.reason = reason
  }
}
