import AppKit
import WebKit

enum Composition {
  case nativeGlass
  case nativeWindow(NativeWindow)
}

struct NativeWindow: Decodable {
  let title: String
  let background: String
  let trafficLights: [Double]
}

struct Options {
  let composition: Composition
  let url: URL
  let page: String
  let state: String
  let out: URL
  let backdrop: NSImage
  let storage: String
}

enum HarnessExit: Int32 {
  case captured = 0
  case failed = 1
  case timedOut = 2
  case usage = 64
}

func finish(_ code: HarnessExit, _ message: String) -> Never {
  FileHandle.standardError.write(Data("glass-capture: \(message)\n".utf8))
  exit(code.rawValue)
}

func readOptions() -> Options {
  var values: [String: String] = [:]
  var arguments = CommandLine.arguments.dropFirst().makeIterator()
  while let name = arguments.next() {
    guard name.hasPrefix("--"), let value = arguments.next() else { finish(.usage, "expected --name value pairs, got \(name)") }
    values[String(name.dropFirst(2))] = value
  }
  func value(_ name: String) -> String {
    guard let value = values[name] else { finish(.usage, "missing --\(name); usage: glass-capture --composition <native-glass|native-window> [--window <json>] --url <page url> --page <page.js> --state <state json> --out <png> --backdrop <png> --storage <json object>") }
    return value
  }
  let composition: Composition
  switch value("composition") {
  case "native-glass": composition = .nativeGlass
  case "native-window":
    let text = value("window")
    guard let shape = try? JSONDecoder().decode(NativeWindow.self, from: Data(text.utf8)), shape.trafficLights.count == 2, srgbColor(shape.background) != nil else { finish(.usage, "--window must be {title, background: \"#RRGGBB\", trafficLights: [x, y]}, got \(text)") }
    composition = .nativeWindow(shape)
  case let other: finish(.usage, "--composition must be native-glass or native-window, got \(other)")
  }
  let address = value("url"), pagePath = value("page"), backdropPath = value("backdrop")
  guard let url = URL(string: address) else { finish(.usage, "--url is not a URL: \(address)") }
  guard let page = try? String(contentsOfFile: pagePath, encoding: .utf8) else { finish(.usage, "cannot read --page \(pagePath)") }
  guard let backdrop = NSImage(contentsOfFile: backdropPath) else { finish(.usage, "cannot read --backdrop \(backdropPath)") }
  return Options(composition: composition, url: url, page: page, state: value("state"), out: URL(fileURLWithPath: value("out")), backdrop: backdrop, storage: value("storage"))
}

func srgbColor(_ hex: String) -> NSColor? {
  guard hex.count == 7, hex.hasPrefix("#"), let value = UInt32(hex.dropFirst(), radix: 16) else { return nil }
  let channel = { (shift: UInt32) in CGFloat((value >> shift) & 0xFF) / 255 }
  return NSColor(srgbRed: channel(16), green: channel(8), blue: channel(0), alpha: 1)
}

func writeSRGBPNG(_ image: CGImage, to out: URL) {
  guard let srgb = NSBitmapImageRep(cgImage: image).converting(to: .sRGB, renderingIntent: .default) else { finish(.failed, "cannot convert the capture from the display's colour space to sRGB") }
  guard let png = srgb.representation(using: .png, properties: [:]) else { finish(.failed, "cannot encode the capture as PNG") }
  do {
    try png.write(to: out)
  } catch {
    finish(.failed, "cannot write \(out.path): \(error.localizedDescription)")
  }
}

func convertToSRGB(_ arguments: [String]) -> Never {
  guard arguments.count == 4, arguments[2] == "--out" else { finish(.usage, "usage: glass-capture --to-srgb <png> --out <png>") }
  guard let data = FileManager.default.contents(atPath: arguments[1]), let image = NSBitmapImageRep(data: data)?.cgImage else { finish(.usage, "cannot read the image \(arguments[1])") }
  writeSRGBPNG(image, to: URL(fileURLWithPath: arguments[3]))
  exit(HarnessExit.captured.rawValue)
}

let windowSize = NSSize(width: 1440, height: 900)
let requiredScale: CGFloat = 2
let tabBarHeight: CGFloat = 40
let buttonSize: CGFloat = 14
let buttonLeftMargin: CGFloat = 12
let buttonSpacing: CGFloat = 6
let blurRange = 1...64
let launchBackground = NSColor(srgbRed: 0x17 / 255, green: 0x17 / 255, blue: 0x17 / 255, alpha: 1)
let effectViewAlpha: CGFloat = 0.01
let fillPaintDelay = Duration.milliseconds(150)
let commitDelay = Duration.milliseconds(400)
let deadline = Duration.seconds(90)
let windowListOnScreenBelowWindow: UInt32 = 1 << 2
let windowListIncludingWindow: UInt32 = 1 << 3
let windowImageBestResolution: UInt32 = 1 << 3

typealias CreateWindowImage = @convention(c) (CGRect, UInt32, UInt32, UInt32) -> Unmanaged<CGImage>?
typealias DefaultConnection = @convention(c) () -> Int
typealias SetBlurRadius = @convention(c) (Int, Int32, Int32) -> Int32

func privateSymbol<T>(_ name: String, as type: T.Type) -> T {
  guard let pointer = dlsym(UnsafeMutableRawPointer(bitPattern: -2), name) else { finish(.failed, "symbol \(name) is unavailable on this macOS") }
  return unsafeBitCast(pointer, to: type)
}

final class FixedFrameWindow: NSWindow {
  override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect { frameRect }
}

struct Fill: Decodable {
  let red: Double
  let green: Double
  let blue: Double
  let alpha: Double
}

struct GlassInputs: Decodable {
  let fill: Fill
  let blur: Int
}

@MainActor
final class Harness: NSObject, WKNavigationDelegate {
  let options: Options
  let screen: NSScreen
  let backdropWindow: NSWindow
  let window: NSWindow
  let webView: WKWebView
  var navigation: CheckedContinuation<Void, Never>?

  init(options: Options) {
    self.options = options
    guard let screen = NSScreen.screens.first else { finish(.failed, "no screen is attached") }
    guard screen.backingScaleFactor == requiredScale else { finish(.failed, "the main screen's scale is \(screen.backingScaleFactor), the baseline needs \(requiredScale)") }
    guard screen.frame.width >= windowSize.width, screen.frame.height >= windowSize.height else { finish(.failed, "the main screen (\(screen.frame.size)) is smaller than the \(windowSize) window") }
    self.screen = screen

    backdropWindow = NSWindow(contentRect: screen.frame, styleMask: [.borderless], backing: .buffered, defer: false)
    let backdropView = NSImageView(frame: NSRect(origin: .zero, size: screen.frame.size))
    backdropView.image = options.backdrop
    backdropView.imageScaling = .scaleAxesIndependently
    backdropWindow.contentView = backdropView
    backdropWindow.isOpaque = true
    backdropWindow.ignoresMouseEvents = true

    let origin = NSPoint(x: screen.frame.midX - windowSize.width / 2, y: screen.frame.midY - windowSize.height / 2)
    window = FixedFrameWindow(
      contentRect: NSRect(origin: origin, size: windowSize),
      styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
      backing: .buffered, defer: false)
    switch options.composition {
    case .nativeGlass: window.title = "Minicode"
    case .nativeWindow(let shape):
      window.title = shape.title
      window.appearance = NSAppearance(named: .darkAqua)
    }
    window.titleVisibility = .hidden
    window.titlebarAppearsTransparent = true
    window.isOpaque = true
    if case .nativeWindow(let shape) = options.composition, let background = srgbColor(shape.background) {
      window.backgroundColor = background
    } else {
      window.backgroundColor = launchBackground
    }
    window.ignoresMouseEvents = true
    window.isReleasedWhenClosed = false

    let configuration = WKWebViewConfiguration()
    configuration.websiteDataStore = .nonPersistent()
    configuration.userContentController.addUserScript(WKUserScript(
      source: "for (const [key, value] of Object.entries(\(options.storage))) localStorage.setItem(key, value); localStorage.setItem('monocode.sounds', '0'); for (const name of ['AudioContext', 'webkitAudioContext']) { const Original = window[name]; if (Original) window[name] = class extends Original { constructor(...args) { super(...args); this.suspend(); } resume() { return Promise.resolve(); } }; }",
      injectionTime: .atDocumentStart, forMainFrameOnly: true))
    webView = WKWebView(frame: NSRect(origin: .zero, size: windowSize), configuration: configuration)
    webView.setValue(false, forKey: "drawsBackground")
    webView.autoresizingMask = [.width, .height]
    super.init()

    let content = NSView(frame: NSRect(origin: .zero, size: windowSize))
    content.autoresizingMask = [.width, .height]
    content.addSubview(webView)
    window.contentView = content
    webView.navigationDelegate = self
  }

  func run() async {
    backdropWindow.orderFrontRegardless()
    window.orderFrontRegardless()
    if case .nativeGlass = options.composition {
      pinTrafficLights()
      stretchTitlebar()
    }
    await withCheckedContinuation { continuation in
      navigation = continuation
      webView.load(URLRequest(url: options.url))
    }
    switch options.composition {
    case .nativeGlass: await runGlass()
    case .nativeWindow(let shape): await runWindow(shape)
    }
  }

  func runWindow(_ shape: NativeWindow) async {
    insetTrafficLights(x: shape.trafficLights[0], y: shape.trafficLights[1])
    _ = await evaluate("return await runState(\(options.state));")
    insetTrafficLights(x: shape.trafficLights[0], y: shape.trafficLights[1])
    try? await Task.sleep(for: commitDelay)
    capture()
  }

  func insetTrafficLights(x: CGFloat, y: CGFloat) {
    guard let close = window.standardWindowButton(.closeButton), let miniaturize = window.standardWindowButton(.miniaturizeButton), let zoom = window.standardWindowButton(.zoomButton), let container = close.superview?.superview else { finish(.failed, "the window has no traffic lights") }
    let barHeight = close.frame.height + y
    var bar = container.frame
    bar.size.height = barHeight
    bar.origin.y = window.frame.height - barHeight
    container.frame = bar
    let spacing = miniaturize.frame.origin.x - close.frame.origin.x
    for (index, button) in [close, miniaturize, zoom].enumerated() {
      button.setFrameOrigin(NSPoint(x: x + CGFloat(index) * spacing, y: button.frame.origin.y))
    }
  }

  func runGlass() async {
    let inputs = await glassInputs()
    paintGlass(inputs)
    try? await Task.sleep(for: fillPaintDelay)
    _ = await evaluate("document.documentElement.classList.add('has-native-glass-tint'); return await runState(\(options.state));")
    try? await Task.sleep(for: commitDelay)
    capture()
  }

  func glassInputs() async -> GlassInputs {
    let result = await evaluate("const inputs = await readGlassInputs(); return JSON.stringify({ fill: shellFill(nativeTint(inputs)), blur: inputs.blur });")
    guard let data = result.data(using: .utf8), let inputs = try? JSONDecoder().decode(GlassInputs.self, from: data) else { finish(.failed, "unreadable glass inputs: \(result)") }
    return inputs
  }

  func pinTrafficLights() {
    let kinds: [NSWindow.ButtonType] = [.closeButton, .miniaturizeButton, .zoomButton]
    guard let titlebar = window.standardWindowButton(.closeButton)?.superview else { return }
    titlebar.clipsToBounds = false
    titlebar.superview?.clipsToBounds = false
    for (index, kind) in kinds.enumerated() {
      guard let button = window.standardWindowButton(kind) else { continue }
      button.translatesAutoresizingMaskIntoConstraints = false
      NSLayoutConstraint.activate([
        button.widthAnchor.constraint(equalToConstant: buttonSize),
        button.heightAnchor.constraint(equalToConstant: buttonSize),
        button.leadingAnchor.constraint(equalTo: titlebar.leadingAnchor, constant: buttonLeftMargin + CGFloat(index) * (buttonSize + buttonSpacing)),
        button.topAnchor.constraint(equalTo: titlebar.topAnchor, constant: (tabBarHeight - buttonSize) / 2),
      ])
    }
  }

  func stretchTitlebar() {
    guard let titlebar = window.standardWindowButton(.closeButton)?.superview, let container = titlebar.superview else { return }
    let parentHeight = container.superview?.frame.height ?? window.frame.height
    var frame = container.frame
    frame.size.height = tabBarHeight
    frame.origin.y = parentHeight - tabBarHeight
    container.frame = frame
    var inner = titlebar.frame
    inner.origin.y = 0
    inner.size.height = tabBarHeight
    inner.size.width = frame.size.width
    titlebar.frame = inner
  }

  nonisolated func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    MainActor.assumeIsolated {
      self.navigation?.resume()
      self.navigation = nil
    }
  }

  nonisolated func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
    finish(.failed, "navigation failed: \(error.localizedDescription)")
  }

  nonisolated func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
    finish(.failed, "cannot load the page: \(error.localizedDescription)")
  }

  func paintGlass(_ inputs: GlassInputs) {
    guard let content = window.contentView else { finish(.failed, "the window has no content view") }
    let backing = NSVisualEffectView(frame: content.bounds)
    backing.material = .underWindowBackground
    backing.blendingMode = .behindWindow
    backing.state = .active
    backing.alphaValue = effectViewAlpha
    backing.autoresizingMask = [.width, .height]
    content.addSubview(backing, positioned: .below, relativeTo: nil)
    window.isOpaque = false
    window.hasShadow = true
    window.invalidateShadow()
    window.titlebarSeparatorStyle = .none
    window.backgroundColor = NSColor(srgbRed: inputs.fill.red, green: inputs.fill.green, blue: inputs.fill.blue, alpha: inputs.fill.alpha)
    let connection = privateSymbol("CGSDefaultConnectionForThread", as: DefaultConnection.self)()
    let setBlur = privateSymbol("CGSSetWindowBackgroundBlurRadius", as: SetBlurRadius.self)
    let radius = min(blurRange.upperBound, max(blurRange.lowerBound, inputs.blur))
    _ = setBlur(connection, Int32(window.windowNumber), Int32(radius))
    window.displayIfNeeded()
    CATransaction.flush()
  }

  func capture() {
    let create = privateSymbol("CGWindowListCreateImage", as: CreateWindowImage.self)
    let frame = window.frame
    let rect = CGRect(x: frame.minX, y: screen.frame.maxY - frame.maxY, width: frame.width, height: frame.height)
    guard let image = create(rect, windowListOnScreenBelowWindow | windowListIncludingWindow, UInt32(window.windowNumber), windowImageBestResolution)?.takeRetainedValue() else {
      finish(.failed, "CGWindowListCreateImage returned no image for window \(window.windowNumber)")
    }
    let expected = (Int(windowSize.width * requiredScale), Int(windowSize.height * requiredScale))
    guard (image.width, image.height) == expected else { finish(.failed, "captured \(image.width)x\(image.height), expected \(expected.0)x\(expected.1)") }
    writeSRGBPNG(image, to: options.out)
    window.close()
    backdropWindow.close()
    exit(HarnessExit.captured.rawValue)
  }

  func evaluate(_ body: String) async -> String {
    do {
      let value = try await webView.callAsyncJavaScript(options.page + "\n" + body, arguments: [:], in: nil, contentWorld: .page)
      return value.map { "\($0)" } ?? ""
    } catch {
      let message = (error as NSError).userInfo["WKJavaScriptExceptionMessage"] as? String ?? error.localizedDescription
      finish(.failed, message)
    }
  }
}

if CommandLine.arguments.dropFirst().first == "--to-srgb" { convertToSRGB(Array(CommandLine.arguments.dropFirst())) }
let options = readOptions()
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
MainActor.assumeIsolated {
  let harness = Harness(options: options)
  Task {
    try? await Task.sleep(for: deadline)
    finish(.timedOut, "no capture within \(deadline)")
  }
  Task { await harness.run() }
}
app.run()
