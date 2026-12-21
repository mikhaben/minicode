import AppKit
import SwiftUI

var failures = 0
var passes = 0

@MainActor
func check(_ condition: Bool, _ name: String, line: UInt = #line) {
    if condition {
        passes += 1
    } else {
        failures += 1
        FileHandle.standardError.write(Data("FAIL \(name) at line \(line)\n".utf8))
    }
}

func close(_ a: CGFloat, _ b: CGFloat, _ tolerance: CGFloat = 0.001) -> Bool { abs(a - b) <= tolerance }

func ringJSON(key: String, stale: Bool = false, meters: String = "[]") -> String {
    """
    {"key":"\(key)","provider":"claude","fraction":0.42,"level":"warn","spent":false,"stale":\(stale),
     "headline":"42%","letter":"W","active":true,"name":"Work","initial":"W","email":"w@example.test",
     "plan":"Max","state":null,"empty":null,"meters":\(meters),
     "resets":[{"id":"weekly","title":"Weekly reset","value":"until ","stamp":"Fri 09:00"}]}
    """
}

let meterJSON = """
    [{"id":"five_hour","label":"5-hour","used":42,"percent":"42%","level":"warn","caption":"5h","passed":false,
      "reset":{"lead":"resets in","countdown":"2h 10m","stamp":"14:30"}},
     {"id":"weekly","label":"Weekly","used":100,"percent":"Reset","level":"critical","caption":null,"passed":true,
      "reset":null}]
    """

func inputJSON(side: String = "right", rings: [String]) -> String {
    """
    {"side":"\(side)","display":null,"size":1.0,"cardTrigger":"click","layout":"spotlight",
     "showInFullScreen":false,"rings":[\(rings.joined(separator: ","))]}
    """
}

struct FakeScreen: ScreenDescribing {
    var frameValue: CGRect
    var visibleFrameValue: CGRect
    var displayIdentifier: String?
    var cameraCutout: CameraCutout?
}

do {
    let input = try NotchInput.decode(inputJSON(rings: [ringJSON(key: "claude:a", meters: meterJSON)]))
    check(input.side == .right, "side decodes")
    check(input.cardTrigger == .click, "card trigger decodes")
    check(input.layout == .spotlight, "layout decodes")
    check(input.showInFullScreen == false, "full screen flag decodes")
    check(input.rings.count == 1, "one ring")
    let ring = input.rings[0]
    check(ring.provider == .claude && ring.fraction == 0.42 && ring.level == .warn, "ring fields decode")
    check(ring.meters.count == 2 && ring.meters[1].reset == nil, "meters decode with a null reset")
    check(ring.meters[0].reset?.countdown == "2h 10m", "reset line decodes")
    check(ring.resets.first?.title == "Weekly reset", "limit resets decode")
} catch {
    check(false, "valid input decodes: \(error)")
}

for (name, json) in [
    ("unknown side", inputJSON(side: "bottom", rings: [])),
    ("missing rings", #"{"side":"left","display":null,"size":1,"cardTrigger":"hover","layout":"linear","showInFullScreen":true}"#),
    ("unknown layout", #"{"side":"left","display":null,"size":1,"cardTrigger":"hover","layout":"grid","showInFullScreen":true,"rings":[]}"#),
    ("unknown provider", inputJSON(rings: [ringJSON(key: "x").replacingOccurrences(of: "\"claude\"", with: "\"cursor\"")])),
] {
    check((try? NotchInput.decode(json)) == nil, "rejects \(name)")
}

let noopSend: @convention(c) (UnsafePointer<CChar>) -> Void = { _ in }
check(present("{not json", noopSend) != 0, "present refuses malformed input")
check(NSApplication.shared.windows.isEmpty, "a refused present opens no window")

check(NotchMessage.order(["claude:a", "codex:\"b\""]) == #"["claude:a","codex:\"b\""]"#, "order message is a JSON key array")
check(NotchMessage.settings == "settings" && NotchMessage.quit == "quit", "action messages")

let identities = NotchIdentityState.reconcile(
    previous: ["a", "b", "c"], current: ["b", "c"], cardIndex: 1, hoveredIndex: 0)
check(identities == NotchIdentityState(cardIndex: 0, hoveredIndex: nil), "card follows its ring, not its index")

let screen = FakeScreen(
    frameValue: CGRect(x: 0, y: 0, width: 1512, height: 982),
    visibleFrameValue: CGRect(x: 0, y: 60, width: 1500, height: 885),
    displayIdentifier: "A",
    cameraCutout: CameraCutout(minX: 660, width: 200, height: 32))
let size = CGSize(width: 300.4, height: 500.2)
let right = NotchGeometry.panelFrame(for: screen, panelSize: size, edge: .right)
check(right.maxX == 1500 && right.width == 301 && right.height == 501, "right panel hugs the visible edge, rounded out")
check(close(right.midY, 491, 1), "right panel centres on the full frame")
let left = NotchGeometry.panelFrame(for: screen, panelSize: size, edge: .left)
check(left.minX == 0, "left panel hugs the left edge")
let top = NotchGeometry.panelFrame(for: screen, panelSize: size, edge: .top)
check(top.maxY == 982 && close(top.midX, 760, 1), "top panel hangs from the bezel, centred on the cutout")
let other = FakeScreen(frameValue: .zero, visibleFrameValue: .zero, displayIdentifier: "B", cameraCutout: nil)
check(NotchGeometry.preferredScreen(from: [screen, other], displayID: "B")?.displayIdentifier == "B", "picked display wins")
check(NotchGeometry.preferredScreen(from: [screen, other], displayID: "gone")?.displayIdentifier == "A", "missing display falls back to the first")

for edge in [NotchEdge.right, .left, .top] {
    let place = NotchPlacement(edge: edge, panelSize: CGSize(width: 400, height: 600))
    let point = place.point(along: 120, across: 30)
    check(close(place.along(of: point), 120) && close(place.across(of: point), 30), "\(edge) placement round-trips")
    let rect = place.rect(along: 10, across: 0, length: 50, depth: 20)
    check(rect.contains(place.point(along: 35, across: 10)), "\(edge) rect spans inward from the bezel")
}

for edge in [NotchEdge.right, .left, .top] {
    let rect = CGRect(x: 5, y: 7, width: edge.isVertical ? 70 : 300, height: edge.isVertical ? 300 : 70)
    let bounds = SideNotchShape(edge: edge, curlRadius: 38, cornerRadius: 29).path(in: rect).boundingRect
    check(close(bounds.minX, rect.minX, 0.5) && close(bounds.maxX, rect.maxX, 0.5)
        && close(bounds.minY, rect.minY, 0.5) && close(bounds.maxY, rect.maxY, 0.5), "\(edge) notch fills its rect")
}
let rightNotch = SideNotchShape(edge: .right, curlRadius: 38, cornerRadius: 29).path(in: CGRect(x: 0, y: 0, width: 70, height: 300))
check(rightNotch.contains(CGPoint(x: 69.5, y: 10)) && !rightNotch.contains(CGPoint(x: 0.5, y: 10)), "right notch is welded to the right edge")
let leftNotch = SideNotchShape(edge: .left, curlRadius: 38, cornerRadius: 29).path(in: CGRect(x: 0, y: 0, width: 70, height: 300))
check(leftNotch.contains(CGPoint(x: 0.5, y: 10)) && !leftNotch.contains(CGPoint(x: 69.5, y: 10)), "left notch is welded to the left edge")
let topNotch = SideNotchShape(edge: .top, curlRadius: 38, cornerRadius: 29).path(in: CGRect(x: 0, y: 0, width: 300, height: 70))
check(topNotch.contains(CGPoint(x: 10, y: 0.5)) && !topNotch.contains(CGPoint(x: 10, y: 69.5)), "top notch is welded to the top edge")

for side in [CardTailShape.Side.trailing, .leading, .top] {
    let rect = CGRect(x: 0, y: 0, width: 400, height: 260)
    let shape = CardTailShape(radius: 18, tailLength: 28, tailHeight: 32, tipRadius: 3, baseFillet: 12, tail: side)
    let bounds = shape.path(in: rect).boundingRect
    check(rect.insetBy(dx: -0.5, dy: -0.5).contains(bounds), "\(side) card stays in its rect")
}
let topTail = CardTailShape(radius: 18, tailLength: 28, tailHeight: 32, tail: .top).path(in: CGRect(x: 0, y: 0, width: 400, height: 260))
check(topTail.contains(CGPoint(x: 200, y: 2)), "top card's tail points up")

let model = NotchViewModel()
let sample = try NotchInput.decode(inputJSON(rings: [ringJSON(key: "a"), ringJSON(key: "b")]))
model.snapshots = sample.rings.map { NotchProvider(ring: $0, cardSize: CGSize(width: 400, height: 300)) }
check(close(model.ringCenter(index: 1) - model.ringCenter(index: 0), NotchLayout.cellPitch(for: .right)), "rings sit a pitch apart")
check(close(model.notchLength, NotchLayout.pillHeight) && close(model.notchDepth, NotchLayout.pillWidth), "folded notch is the pill")
model.isExpanded = true
check(close(model.notchLength, model.shapeLength) && close(model.notchDepth, model.bodyDepth), "open notch is the full shape")
model.edge = .top
model.cutout = CGSize(width: 400, height: 32)
check(model.shapeLength >= 400 + 2 * NotchLayout.curlRadius, "top notch is never narrower than the cutout")
model.isExpanded = false
check(model.restingDepth == 0 && close(model.restingLength, 400), "notch folds into the cutout")
check(close(model.bodyDepth, NotchLayout.bodyDepth(for: .top) + 32), "rings start below the cutout")

let meters = try NotchInput.decode(inputJSON(rings: [ringJSON(key: "m", meters: meterJSON)])).rings[0].meters
check(MeterProjection(meter: meters[0], stale: false) == .live, "fresh meter is live")
check(MeterProjection(meter: meters[0], stale: true) == .staleValue, "stale meter is grey")
check(MeterProjection(meter: meters[1], stale: true) == .resetPassed, "passed meter reads Reset")
check(meters[1].fraction == 0 && close(meters[0].fraction, 0.42), "bar fraction")
check(SpotlightPercent("42%").number == "42" && SpotlightPercent("42%").unit == "%", "spotlight splits the unit")
check(SpotlightPercent("Reset").unit.isEmpty, "spotlight keeps Reset whole")

Design.multiplier = 1
let one = NotchCardMetrics.height(for: try NotchInput.decode(inputJSON(rings: [ringJSON(key: "h", meters: meterJSON)])).rings[0], layout: .linear)
Design.multiplier = 1.5
check(NotchLayout.ringDiameter > 44 * 1.49, "size scales the ring")
Design.multiplier = 1
let shortCard = NotchProvider(ring: sample.rings[0], cardSize: CGSize(width: NotchCardMetrics.totalWidth, height: one))
model.edge = .right
check(model.cardSize([shortCard]).height >= NotchCardMetrics.minHeight, "the panel reserves room even for short cards")

check(NotchPanel.behavior(showInFullScreen: true).contains(.fullScreenAuxiliary), "full screen joins aux spaces")
check(!NotchPanel.behavior(showInFullScreen: false).contains(.fullScreenAuxiliary), "full screen off stays off")
check(NotchPanel.behavior(showInFullScreen: false).contains(.canJoinAllSpaces), "every desktop space keeps the notch")
let rejoin = NotchPanel.rejoinBehavior(from: NotchPanel.behavior(showInFullScreen: true))
check(
    rejoin.contains(.moveToActiveSpace) && !rejoin.contains(.canJoinAllSpaces) && rejoin.contains(.fullScreenAuxiliary)
        && rejoin.contains(.stationary),
    "rejoining moves the notch onto the active space and keeps its other behaviour")

var sent: [String] = []
let controller = NotchWindowController(send: { sent.append($0) })
let menu = controller.contextMenu()
check(menu.delegate != nil, "the native context menu tracks highlighted actions for the cursor")
check(menu.items.map(\.title) == ["Keep open", "", "Settings…", "", "Quit Minicode Widget"], "menu items")
for title in ["Settings…", "Quit Minicode Widget", "Keep open"] {
    if let item = menu.items.first(where: { $0.title == title }), let action = item.action {
        NSApplication.shared.sendAction(action, to: item.target, from: item)
    }
}
check(sent == ["settings", "quit"], "menu sends settings and quit")
check(controller.model.isPinned, "Keep open pins the notch")
check(controller.contextMenu().items.first?.state == .on, "Keep open shows its state")

var writes: [NSCursor] = []
let cursor = WidgetCursor { writes.append($0) }
cursor.hover(gear: true, ring: false, canReorder: true, modifiers: .option)
check(writes.last === NSCursor.pointingHand, "the settings gear takes precedence over the drag modifier")
cursor.hover(gear: false, ring: true, canReorder: true, modifiers: .option)
check(writes.last === NSCursor.openHand, "Option offers a grab on a movable ring")
cursor.drag()
check(writes.last === NSCursor.closedHand, "a carried ring closes the hand")
cursor.hover(gear: false, ring: true, canReorder: false, modifiers: .option)
check(writes.last === NSCursor.pointingHand, "a lone ring never offers a drag")
cursor.leave()
let onExit = writes.count
cursor.leave()
check(writes.last === NSCursor.arrow && writes.count == onExit, "leaving resets once without fighting the next app")
final class OpeningDelegate: NSObject, NSMenuDelegate {
    var opened = false
    func menuWillOpen(_ menu: NSMenu) { opened = true }
}
let previous = OpeningDelegate()
menu.delegate = previous
cursor.attach(to: menu)
menu.delegate?.menuWillOpen?(menu)
check(previous.opened, "the existing menu delegate still prepares its actions")
menu.delegate?.menu?(menu, willHighlight: menu.items[2])
cursor.hover(gear: false, ring: true, canReorder: true, modifiers: .option)
check(writes.last === NSCursor.pointingHand, "highlighted menu items own the pointer over the notch")
menu.delegate?.menu?(menu, willHighlight: menu.items[1])
check(writes.last === NSCursor.arrow, "a separator never gets the pointing hand")
menu.delegate?.menu?(menu, willHighlight: menu.items[0])
menu.delegate?.menuDidClose?(menu)
check(writes.last === NSCursor.arrow && !cursor.trackingMenu, "closing the menu releases the pointer")
cursor.close()
check(menu.delegate === previous, "the application menu gets its delegate back")

let panel = NotchPanel(contentRect: CGRect(x: 0, y: 0, width: 480, height: 800))
check(!panel.styleMask.contains(.titled) && !panel.hasShadow, "no system frame around the transparent card area")
check(panel.styleMask.contains(.nonactivatingPanel) && !panel.canBecomeKey && !panel.canBecomeMain, "no focus theft")
check(!panel.isOpaque && panel.backgroundColor == .clear, "the glass has no solid window behind it")
check(!panel.canHide && !panel.hidesOnDeactivate, "app hide or deactivation never hides the notch panel")
panel.contentView = NSView(frame: panel.frame)
var reorderBegins = 0
var ordinaryClicks = 0
panel.onReorderBegan = { reorderBegins += 1; return true }
panel.onClick = { ordinaryClicks += 1 }
for flags: NSEvent.ModifierFlags in [.option, .command, []] {
    let press = NSEvent.mouseEvent(
        with: .leftMouseDown, location: CGPoint(x: 10, y: 10), modifierFlags: flags,
        timestamp: 0, windowNumber: panel.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
    panel.mouseDown(with: press)
}
check(reorderBegins == 2 && ordinaryClicks == 1, "Option and Command both start a drag, ordinary press still clicks")
panel.close()

func measurementKey(_ meters: String) throws -> NotchCardMetrics.Key {
    let data = try NotchInput.decode(inputJSON(rings: [ringJSON(key: "clock", meters: meters)]))
    return NotchCardMetrics.Key(ring: data.rings[0], layout: .spotlight, multiplier: 1)
}
let originalKey = try measurementKey(meterJSON)
let nextMinuteKey = try measurementKey(meterJSON.replacingOccurrences(of: "2h 10m", with: "2h 9m"))
check(originalKey == nextMinuteKey, "one-line countdown ticks reuse the existing card measurement")
let emptyKey = try measurementKey("[]")
check(originalKey != emptyKey, "removing the meters invalidates the card measurement")
if let directory = CommandLine.arguments.dropFirst().first {
    try exerciseSnapshots(URL(fileURLWithPath: directory), save: CommandLine.arguments.contains("--capture"))
}

let display = CGRect(x: -1920, y: 120, width: 1920, height: 1080)
func covers(_ rect: CGRect, pid: Int = 42, layer: Int = 0, alpha: Double = 1) -> Bool {
    let window: [String: Any] = [
        kCGWindowOwnerPID as String: pid, kCGWindowLayer as String: layer,
        kCGWindowAlpha as String: alpha, kCGWindowBounds as String: rect.dictionaryRepresentation,
    ]
    return FullScreen.covers(display, frontmost: 42, windows: [window])
}
check(covers(display), "borderless game covers the selected display")
check(!covers(display.offsetBy(dx: 1920, dy: 0)), "a game on the other screen leaves the notch alone")
check(!covers(display.insetBy(dx: 0, dy: 24)), "a maximized window below the menu bar is not full screen")
check(!covers(display, pid: 7), "a background app cannot suppress the notch")
check(!covers(display, layer: -1), "desktop wallpaper cannot suppress the notch")
check(!covers(display, alpha: 0), "an invisible overlay cannot suppress the notch")

do {
    var clickEvents: [String] = []
    let hoverInput = try NotchInput.decode(
        inputJSON(rings: [ringJSON(key: "claude:a", meters: meterJSON), ringJSON(key: "codex:b", meters: meterJSON)])
            .replacingOccurrences(of: #""cardTrigger":"click""#, with: #""cardTrigger":"hover""#))
    let clickController = NotchWindowController(send: { clickEvents.append($0) })
    clickController.apply(hoverInput)
    let place = NotchPlacement(edge: clickController.model.edge, panelSize: clickController.model.panelSize)
    let slack = clickController.model.slack

    clickController.handleClick(at: place.point(along: slack + clickController.model.shapeLength / 2, across: 5))
    check(clickController.model.isExpanded && !clickController.model.isPinned, "left-clicking folded notch expands transiently without pinning")

    let ring0 = place.point(along: slack + clickController.model.ringCenter(index: 0), across: clickController.model.bodyDepth / 2)
    clickController.handleClick(at: ring0)
    check(!clickController.model.isPinned, "left-clicking a ring in hover mode never pins the notch")

    let orb = clickController.model.orbHandlePoint
    let nearGearCorner = place.point(
        along: slack + orb.x - NotchLayout.orbHotZone / 2 + 1,
        across: orb.y - NotchLayout.orbHotZone / 2 + 1)
    clickController.handleClick(at: nearGearCorner)
    check(!clickController.model.isPinned && clickEvents.isEmpty, "misclicking the corner outside the gear circle never pins or opens settings")

    let paddingPoint = place.point(along: slack + 4, across: clickController.model.bodyDepth / 2)
    clickController.handleClick(at: paddingPoint)
    check(!clickController.model.isPinned, "left-clicking notch padding never pins the notch")

    let gearCenter = place.point(along: slack + orb.x, across: orb.y)
    clickController.handleClick(at: gearCenter)
    check(clickEvents == ["settings"] && !clickController.model.isPinned, "clicking the gear opens settings without pinning")

    let clickInput = try NotchInput.decode(
        inputJSON(rings: [ringJSON(key: "claude:a", meters: meterJSON), ringJSON(key: "codex:b", meters: meterJSON)]))
    clickController.apply(clickInput)
    clickController.handleClick(at: ring0)
    check(clickController.model.cardIndex == 0 && !clickController.model.isPinned, "click mode opens the ring card without pinning")
    clickController.handleClick(at: ring0)
    check(clickController.model.cardIndex == nil && !clickController.model.isPinned, "clicking the open ring again dismisses the card without pinning")
    clickController.handleClick(at: paddingPoint)
    check(!clickController.model.isPinned, "misclicking notch padding in click mode never pins")

    let keepOpenMenu = clickController.contextMenu()
    let keepOpenItem = keepOpenMenu.items[0]
    if let action = keepOpenItem.action {
        NSApplication.shared.sendAction(action, to: keepOpenItem.target, from: keepOpenItem)
    }
    check(clickController.model.isPinned && clickController.model.isExpanded, "explicit Keep open menu pins the notch")
    let unpinMenu = clickController.contextMenu()
    let unpinItem = unpinMenu.items[0]
    if let action = unpinItem.action {
        NSApplication.shared.sendAction(action, to: unpinItem.target, from: unpinItem)
    }
    check(!clickController.model.isPinned, "explicit Keep open menu unpins the notch")
}

do {
    let visController = NotchWindowController(send: { _ in })
    visController.apply(try NotchInput.decode(inputJSON(rings: [ringJSON(key: "codex:pro", meters: meterJSON)])))
    var fakeVisible = false
    var fakeOnActiveSpace = false
    var allowOrderFront = true
    var allowRejoin = true
    var orderOutCount = 0
    var orderFrontCount = 0
    var rejoinCount = 0
    var watchCount = 0

    func sync(hide: Bool, recoverSpace: Bool = false, menuActive: Bool = false) {
        visController.reconcileVisibility(
            hide: hide,
            recoverSpace: recoverSpace,
            menuActive: menuActive,
            isVisible: { fakeVisible },
            isOnActiveSpace: { fakeOnActiveSpace },
            orderOut: {
                orderOutCount += 1
                fakeVisible = false
                fakeOnActiveSpace = false
            },
            orderFront: {
                orderFrontCount += 1
                if allowOrderFront {
                    fakeVisible = true
                    fakeOnActiveSpace = true
                }
            },
            rejoinSpace: {
                rejoinCount += 1
                if allowRejoin { fakeOnActiveSpace = true }
            },
            startWatching: { watchCount += 1 })
    }

    sync(hide: false, recoverSpace: true)
    check(orderFrontCount == 1 && fakeVisible && fakeOnActiveSpace && watchCount == 1, "initial show fronts the panel once")

    fakeVisible = false
    fakeOnActiveSpace = false
    sync(hide: false, recoverSpace: false)
    check(orderFrontCount == 2 && fakeVisible && watchCount == 2, "recovers when AppKit orders out the panel while not hidden for full screen")
    for _ in 0..<5 { sync(hide: false, recoverSpace: false) }
    check(orderFrontCount == 2, "healthy visible panel is never fronted repeatedly on poll ticks")

    fakeVisible = false
    fakeOnActiveSpace = false
    allowOrderFront = false
    sync(hide: false, recoverSpace: false)
    check(orderFrontCount == 3 && !fakeVisible, "attempts one recovery when ordered out")
    for _ in 0..<5 { sync(hide: false, recoverSpace: false) }
    check(orderFrontCount == 3, "does not spam orderFront when macOS refuses visibility")
    allowOrderFront = true
    sync(hide: false, recoverSpace: true)
    check(orderFrontCount == 4 && fakeVisible && fakeOnActiveSpace, "retries once on space or display transition and recovers")

    fakeOnActiveSpace = false
    let outsBeforeOffSpace = orderOutCount
    let frontsBeforeOffSpace = orderFrontCount
    sync(hide: false, recoverSpace: false)
    check(
        rejoinCount == 1 && fakeOnActiveSpace && orderOutCount == outsBeforeOffSpace
            && orderFrontCount == frontsBeforeOffSpace,
        "a poll tick rejoins a panel dropped from the active space without ordering it out")
    for _ in 0..<5 { sync(hide: false, recoverSpace: false) }
    check(rejoinCount == 1, "a rejoined panel stays quiet on later polls")

    fakeOnActiveSpace = false
    sync(hide: false, recoverSpace: false)
    check(rejoinCount == 2 && fakeOnActiveSpace, "a panel dropped again later rejoins again")

    fakeOnActiveSpace = false
    allowRejoin = false
    sync(hide: false, recoverSpace: false)
    for _ in 0..<5 { sync(hide: false, recoverSpace: false) }
    check(rejoinCount == 3, "polls try one rejoin when macOS keeps the panel off the active space")
    sync(hide: false, recoverSpace: true)
    check(rejoinCount == 4 && !fakeOnActiveSpace, "a space or display change retries the rejoin")
    allowRejoin = true
    sync(hide: false, recoverSpace: true)
    check(rejoinCount == 5 && fakeOnActiveSpace, "the retry recovers once macOS allows it")
    sync(hide: false, recoverSpace: false)
    check(rejoinCount == 5, "a recovered panel needs no further rejoin")

    fakeVisible = false
    fakeOnActiveSpace = false
    let outsBeforeMenu = orderOutCount
    let frontsBeforeMenu = orderFrontCount
    sync(hide: false, recoverSpace: true, menuActive: true)
    check(
        orderOutCount == outsBeforeMenu && orderFrontCount == frontsBeforeMenu,
        "an active menu suppresses visibility and space recovery")
    sync(hide: false, recoverSpace: false, menuActive: false)
    check(orderFrontCount == frontsBeforeMenu + 1 && fakeVisible, "visibility recovers once the menu closes")

    visController.togglePinned()
    visController.model.cardIndex = 0
    visController.model.isHoveringSettings = true
    let outsBeforeGame = orderOutCount
    let frontsBeforeGame = orderFrontCount
    sync(hide: true, recoverSpace: false)
    check(
        orderOutCount == outsBeforeGame + 1 && !fakeVisible && visController.model.cardIndex == nil
            && !visController.model.isHoveringSettings && visController.model.isPinned && visController.model.isExpanded,
        "true full screen hides the panel, clears transient hover state, and preserves pin")
    for _ in 0..<3 { sync(hide: true, recoverSpace: true) }
    check(orderOutCount == outsBeforeGame + 1 && orderFrontCount == frontsBeforeGame, "staying in full screen does not re-hide or front")
    sync(hide: false, recoverSpace: false)
    check(
        orderFrontCount == frontsBeforeGame + 1 && fakeVisible && visController.model.isPinned && visController.model.isExpanded,
        "exiting full screen restores the panel and its pin")
}

if failures > 0 {
    FileHandle.standardError.write(Data("\(failures) failed, \(passes) passed\n".utf8))
    exit(1)
}
print("\(passes) passed")
