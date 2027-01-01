package minicode.lansocket

import java.net.Inet4Address
import java.net.Proxy
import java.net.UnknownHostException
import java.security.MessageDigest
import java.security.cert.Certificate
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.net.ssl.HostnameVerifier
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLPeerUnverifiedException
import javax.net.ssl.X509TrustManager
import okhttp3.ConnectionSpec
import okhttp3.Dns
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString
import okio.utf8Size

interface PinnedWebSocketEvents {
  fun opened()
  fun text(text: String)
  fun binary(data: ByteArray)
  fun closed(code: Int, reason: String)
}

object PrivateIpv4Dns : Dns {
  override fun lookup(hostname: String) =
    Dns.SYSTEM.lookup(hostname)
      .filter { it is Inet4Address && it.isSiteLocalAddress }
      .ifEmpty { throw UnknownHostException("$hostname has no private IPv4 address") }
}

class PinnedWebSocket(
  private val url: String,
  private val certSha256: String,
  private val subprotocol: String,
  private val token: String,
  private val events: PinnedWebSocketEvents,
  private val dns: Dns = PrivateIpv4Dns
) : WebSocketListener() {
  private val lock = Object()
  private val undelivered = ArrayDeque<Long>()
  private var undeliveredBytes = 0L
  private var client: OkHttpClient? = null
  private var socket: WebSocket? = null
  private var ready = false
  private var finished = false

  fun connect() {
    if (!url.startsWith("wss://")) {
      finish(ABNORMAL_CLOSURE, "A local connection requires TLS")
      return
    }
    synchronized(lock) { start() }
  }

  private fun start() {
    if (client != null || finished) return
    val trust = PinnedTrust(certSha256)
    val tls = SSLContext.getInstance("TLS").apply { init(null, arrayOf(trust), null) }
    val isolated = OkHttpClient.Builder()
      .sslSocketFactory(tls.socketFactory, trust)
      .hostnameVerifier(HostnameVerifier { _, session ->
        try {
          trust.accepts(session.peerCertificates.firstOrNull())
        } catch (_: SSLPeerUnverifiedException) {
          false
        }
      })
      .connectionSpecs(listOf(ConnectionSpec.MODERN_TLS))
      .proxy(Proxy.NO_PROXY)
      .followRedirects(false)
      .followSslRedirects(false)
      .dns(dns)
      .build()
    val request = Request.Builder()
      .url(url)
      .header("Sec-WebSocket-Protocol", subprotocol)
      .header("Authorization", "Bearer $token")
      .build()
    client = isolated
    socket = isolated.newWebSocket(request, this)
  }

  fun send(text: String) {
    val open = openSocket() ?: return
    if (!open.send(text)) refuseSend(open, text.encodeToByteArray().size)
  }

  fun send(data: ByteArray) {
    val open = openSocket() ?: return
    if (!open.send(data.toByteString())) refuseSend(open, data.size)
  }

  fun delivered() = synchronized(lock) {
    undeliveredBytes -= undelivered.removeFirstOrNull() ?: 0L
    lock.notifyAll()
  }

  fun close(code: Int, reason: String) {
    val handshaken = synchronized(lock) {
      if (finished) return
      finished = true
      lock.notifyAll()
      ready
    }
    if (!handshaken || socket?.close(code, reason) != true) socket?.cancel()
    release()
  }

  override fun onOpen(webSocket: WebSocket, response: Response) {
    if (response.header("Sec-WebSocket-Protocol") != subprotocol) {
      webSocket.cancel()
      finish(ABNORMAL_CLOSURE, "The machine did not accept $subprotocol")
      return
    }
    synchronized(lock) {
      if (finished) return
      ready = true
    }
    events.opened()
  }

  override fun onMessage(webSocket: WebSocket, text: String) = receive(webSocket, text.utf8Size()) { events.text(text) }

  override fun onMessage(webSocket: WebSocket, bytes: ByteString) = receive(webSocket, bytes.size.toLong()) { events.binary(bytes.toByteArray()) }

  override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
    webSocket.close(NORMAL_CLOSURE, null)
    finish(code, reason)
  }

  override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
    finish(ABNORMAL_CLOSURE, t.message ?: t.javaClass.simpleName)
  }

  private fun openSocket() = synchronized(lock) { socket.takeIf { ready && !finished } }

  private fun refuseSend(open: WebSocket, size: Int) {
    val queued = open.queueSize() + size
    open.cancel()
    finish(ABNORMAL_CLOSURE, "lan_send_queue_bytes=$MAXIMUM_QUEUED_SEND_BYTES, asked for $queued")
  }

  private inline fun receive(webSocket: WebSocket, size: Long, emit: () -> Unit) {
    if (size > MAXIMUM_FRAME_BYTES) {
      webSocket.cancel()
      finish(ABNORMAL_CLOSURE, "lan_frame_bytes=$MAXIMUM_FRAME_BYTES, asked for $size")
      return
    }
    synchronized(lock) {
      if (finished) return
      val cost = size + MESSAGE_OVERHEAD_BYTES
      undelivered.addLast(cost)
      undeliveredBytes += cost
    }
    emit()
    synchronized(lock) {
      while (!finished && undeliveredBytes >= MAXIMUM_FRAME_BYTES) lock.wait()
    }
  }

  private fun finish(code: Int, reason: String) {
    synchronized(lock) {
      if (finished) return
      finished = true
      lock.notifyAll()
    }
    events.closed(code, reason)
    release()
  }

  private fun release() {
    client?.dispatcher?.executorService?.shutdown()
  }

  private class PinnedTrust(private val certSha256: String) : X509TrustManager {
    fun accepts(certificate: Certificate?): Boolean {
      val digest = MessageDigest.getInstance("SHA-256").digest(certificate?.encoded ?: return false)
      return digest.joinToString("") { "%02x".format(it) } == certSha256
    }

    override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
      val leaf = chain?.firstOrNull()
      if (!accepts(leaf)) throw CertificateException("The machine's certificate does not match its pairing")
      leaf?.checkValidity()
    }

    override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) {
      throw CertificateException("Client certificates are not accepted")
    }

    override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
  }

  private companion object {
    const val NORMAL_CLOSURE = 1000
    const val ABNORMAL_CLOSURE = 1006
    const val MAXIMUM_FRAME_BYTES = 4 * 1024 * 1024 + 1024
    const val MESSAGE_OVERHEAD_BYTES = 256
    const val MAXIMUM_QUEUED_SEND_BYTES = 16 * 1024 * 1024
  }
}
