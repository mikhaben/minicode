import CryptoKit
import Foundation
import Network
import Security

enum PinnedWebSocketEvent: Equatable {
  case opened
  case text(String)
  case binary(Data)
  case closed(code: Int, reason: String)
}

final class PinnedWebSocket: @unchecked Sendable {
  static let maximumFrameBytes = 4 * 1024 * 1024 + 1024
  static let maximumQueuedSendBytes = 64 * 1024 * 1024
  static let messageOverheadBytes = 256
  private static let abnormalClosure = 1006
  private static let closeGrace: TimeInterval = 1

  private let queue = DispatchQueue(label: "minicode.lansocket")
  private let connection: NWConnection
  private let isSecure: Bool
  private let subprotocol: String
  private let onEvent: @Sendable (PinnedWebSocketEvent) -> Void
  private var ready = false
  private var finished = false
  private var receiving = false
  private var undelivered: [Int] = []
  private var undeliveredBytes = 0
  private var queuedSendBytes = 0

  init(
    url: URL,
    certSha256: String,
    subprotocol: String,
    token: String,
    onEvent: @escaping @Sendable (PinnedWebSocketEvent) -> Void
  ) {
    self.onEvent = onEvent
    self.subprotocol = subprotocol
    isSecure = url.scheme == "wss"
    connection = NWConnection(
      to: .url(url),
      using: Self.parameters(certSha256: certSha256, subprotocol: subprotocol, token: token, queue: queue)
    )
  }

  private static func parameters(
    certSha256: String,
    subprotocol: String,
    token: String,
    queue: DispatchQueue
  ) -> NWParameters {
    let tls = NWProtocolTLS.Options()
    let security = tls.securityProtocolOptions
    sec_protocol_options_set_min_tls_protocol_version(security, .TLSv12)
    sec_protocol_options_set_tls_resumption_enabled(security, false)
    sec_protocol_options_set_tls_tickets_enabled(security, false)
    sec_protocol_options_set_verify_block(security, { _, trust, complete in
      complete(accepts(sec_trust_copy_ref(trust).takeRetainedValue(), certSha256: certSha256))
    }, queue)

    let tcp = NWProtocolTCP.Options()
    tcp.noDelay = true

    let webSocket = NWProtocolWebSocket.Options()
    webSocket.autoReplyPing = true
    webSocket.maximumMessageSize = maximumFrameBytes
    webSocket.setSubprotocols([subprotocol])
    webSocket.setAdditionalHeaders([(name: "Authorization", value: "Bearer \(token)")])

    let parameters = NWParameters(tls: tls, tcp: tcp)
    parameters.preferNoProxies = true
    parameters.prohibitedInterfaceTypes = [.cellular]
    parameters.defaultProtocolStack.applicationProtocols.insert(webSocket, at: 0)
    if let address = parameters.defaultProtocolStack.internetProtocol as? NWProtocolIP.Options {
      address.version = .v4
    }
    return parameters
  }

  private static func accepts(_ presented: SecTrust, certSha256: String) -> Bool {
    guard let chain = SecTrustCopyCertificateChain(presented) as? [SecCertificate], let leaf = chain.first else {
      return false
    }
    let digest = SHA256.hash(data: SecCertificateCopyData(leaf) as Data)
      .map { String(format: "%02x", $0) }
      .joined()
    return digest == certSha256 && isCurrent(leaf)
  }

  private static func isCurrent(_ leaf: SecCertificate) -> Bool {
    var trust: SecTrust?
    guard SecTrustCreateWithCertificates(leaf, SecPolicyCreateBasicX509(), &trust) == errSecSuccess,
      let trust,
      SecTrustSetNetworkFetchAllowed(trust, false) == errSecSuccess,
      SecTrustSetAnchorCertificates(trust, [leaf] as CFArray) == errSecSuccess,
      SecTrustSetAnchorCertificatesOnly(trust, true) == errSecSuccess else {
      return false
    }
    return SecTrustEvaluateWithError(trust, nil)
  }

  func connect() {
    guard isSecure else {
      queue.async { [self] in finish(code: Self.abnormalClosure, reason: "A local connection requires TLS") }
      return
    }
    connection.stateUpdateHandler = { [self] state in
      switch state {
      case .ready:
        guard !finished else { return }
        let handshake = connection.metadata(definition: NWProtocolWebSocket.definition) as? NWProtocolWebSocket.Metadata
        guard handshake?.selectedSubprotocol == subprotocol else {
          finish(code: Self.abnormalClosure, reason: "The machine did not accept \(subprotocol)")
          return
        }
        ready = true
        onEvent(.opened)
        receive()
      case .waiting(let error), .failed(let error):
        finish(code: Self.abnormalClosure, reason: error.localizedDescription)
      case .cancelled:
        finish(code: Self.abnormalClosure, reason: "Connection closed")
      default:
        break
      }
    }
    connection.start(queue: queue)
  }

  func send(text: String) {
    send(Data(text.utf8), opcode: .text)
  }

  func send(binary: Data) {
    send(binary, opcode: .binary)
  }

  func delivered() {
    queue.async { [self] in
      guard !undelivered.isEmpty else { return }
      undeliveredBytes -= undelivered.removeFirst()
      receive()
    }
  }

  func close(code: Int, reason: String) {
    queue.async { [self] in
      guard !finished else { return }
      finished = true
      guard ready, let closeCode = UInt16(exactly: code).flatMap(Self.closeCode) else {
        retire()
        return
      }
      let metadata = NWProtocolWebSocket.Metadata(opcode: .close)
      metadata.closeCode = closeCode
      connection.send(
        content: Data(reason.utf8),
        contentContext: NWConnection.ContentContext(identifier: "close", metadata: [metadata]),
        completion: .contentProcessed { [self] _ in retire() }
      )
      queue.asyncAfter(deadline: .now() + Self.closeGrace) { [self] in retire() }
    }
  }

  private func send(_ content: Data, opcode: NWProtocolWebSocket.Opcode) {
    queue.async { [self] in
      guard ready, !finished else { return }
      let queued = queuedSendBytes + content.count
      guard queued <= Self.maximumQueuedSendBytes else {
        finish(
          code: Self.abnormalClosure,
          reason: "lan_send_queue_bytes=\(Self.maximumQueuedSendBytes), asked for \(queued)"
        )
        return
      }
      queuedSendBytes = queued
      connection.send(
        content: content,
        contentContext: NWConnection.ContentContext(
          identifier: "message",
          metadata: [NWProtocolWebSocket.Metadata(opcode: opcode)]
        ),
        completion: .contentProcessed { [self] error in
          queuedSendBytes -= content.count
          if let error {
            finish(code: Self.abnormalClosure, reason: error.localizedDescription)
          }
        }
      )
    }
  }

  private func receive() {
    guard ready, !finished, !receiving, undeliveredBytes < Self.maximumFrameBytes else { return }
    receiving = true
    connection.receiveMessage { [self] content, context, _, error in
      receiving = false
      guard !finished else { return }
      if let error {
        let oversized = error == .posix(.EMSGSIZE)
        finish(
          code: Self.abnormalClosure,
          reason: oversized ? "A message passed lan_frame_bytes=\(Self.maximumFrameBytes)" : error.localizedDescription
        )
        return
      }
      guard let message = context?.protocolMetadata(definition: NWProtocolWebSocket.definition)
        as? NWProtocolWebSocket.Metadata else {
        finish(code: Self.abnormalClosure, reason: "Connection closed")
        return
      }
      handle(content ?? Data(), message)
      receive()
    }
  }

  private func handle(_ content: Data, _ message: NWProtocolWebSocket.Metadata) {
    switch message.opcode {
    case .text:
      guard let text = String(data: content, encoding: .utf8) else {
        finish(code: Self.abnormalClosure, reason: "Invalid UTF-8 in a text message")
        return
      }
      charge(content.count)
      onEvent(.text(text))
    case .binary:
      if let text = DeflateText.inflate(content) {
        charge(text.utf8.count)
        onEvent(.text(text))
      } else {
        charge(content.count)
        onEvent(.binary(content))
      }
    case .close:
      finish(code: Self.number(message.closeCode), reason: String(data: content, encoding: .utf8) ?? "")
    default:
      break
    }
  }

  private func charge(_ size: Int) {
    let cost = size + Self.messageOverheadBytes
    undelivered.append(cost)
    undeliveredBytes += cost
  }

  private func finish(code: Int, reason: String) {
    guard !finished else { return }
    finished = true
    onEvent(.closed(code: code, reason: reason))
    retire()
  }

  private func retire() {
    connection.stateUpdateHandler = nil
    connection.cancel()
  }

  private static func number(_ code: NWProtocolWebSocket.CloseCode) -> Int {
    switch code {
    case .protocolCode(let value): return Int(value.rawValue)
    case .applicationCode(let value), .privateCode(let value): return Int(value)
    @unknown default: return abnormalClosure
    }
  }

  private static func closeCode(_ code: UInt16) -> NWProtocolWebSocket.CloseCode? {
    switch code {
    case 3000...3999: return .applicationCode(code)
    case 4000...4999: return .privateCode(code)
    default: return NWProtocolWebSocket.CloseCode.Defined(rawValue: code).map { .protocolCode($0) }
    }
  }
}
