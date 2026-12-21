import AppKit
import SwiftUI

final class NotchContainerView: NSView {
    override func hitTest(_ point: NSPoint) -> NSView? {
        let local = convert(point, from: superview)
        guard bounds.contains(local) else { return nil }
        for subview in subviews.reversed() {
            if let hit = subview.hitTest(local) { return hit }
        }
        return nil
    }
}

final class NotchHostingView<Content: View>: NSHostingView<Content> {
    var interactiveRects: [CGRect] = []

    override func hitTest(_ point: NSPoint) -> NSView? {
        let local = convert(point, from: superview)
        guard interactiveRects.contains(where: { $0.contains(local) }) else { return nil }
        return super.hitTest(point)
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let local = convert(event.locationInWindow, from: nil)
        guard interactiveRects.contains(where: { $0.contains(local) }) else { return nil }
        return menu
    }
}

final class NotchPanel: NSPanel {
    var contextMenuProvider: (() -> NSMenu?)?
    var onClick: (() -> Void)?
    var onReorderBegan: (() -> Bool)?
    private(set) var isShowingContextMenu = false

    override func sendEvent(_ event: NSEvent) {
        guard event.type == .rightMouseDown,
            let menu = contextMenuProvider?(),
            let view = contentView,
            view.hitTest(event.locationInWindow) != nil
        else { return super.sendEvent(event) }

        isShowingContextMenu = true
        defer { isShowingContextMenu = false }
        NSMenu.popUpContextMenu(menu, with: event, for: view)
    }

    override func mouseDown(with event: NSEvent) {
        guard let view = contentView, view.hitTest(event.locationInWindow) != nil else {
            return super.mouseDown(with: event)
        }
        if event.modifierFlags.reordersRings, onReorderBegan?() == true { return }
        onClick?()
    }

    init(contentRect: NSRect) {
        super.init(
            contentRect: contentRect, styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered, defer: false)
        level = .statusBar
        collectionBehavior = Self.behavior(showInFullScreen: true)
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
        isMovable = false
        isMovableByWindowBackground = false
        hidesOnDeactivate = false
        canHide = false
        becomesKeyOnlyIfNeeded = true
        isReleasedWhenClosed = false
        appearance = NSAppearance(named: .darkAqua)
    }

    func setShowsInFullScreen(_ shows: Bool) {
        let wanted = Self.behavior(showInFullScreen: shows)
        guard collectionBehavior != wanted else { return }
        collectionBehavior = wanted
    }

    func rejoinActiveSpace() {
        let settled = collectionBehavior
        collectionBehavior = Self.rejoinBehavior(from: settled)
        orderFrontRegardless()
        CATransaction.flush()
        collectionBehavior = settled
    }

    static func rejoinBehavior(from settled: NSWindow.CollectionBehavior) -> NSWindow.CollectionBehavior {
        var behavior = settled
        behavior.remove(.canJoinAllSpaces)
        behavior.insert(.moveToActiveSpace)
        return behavior
    }

    static func behavior(showInFullScreen: Bool) -> NSWindow.CollectionBehavior {
        var behavior: NSWindow.CollectionBehavior = [.canJoinAllSpaces, .stationary]
        if showInFullScreen { behavior.insert(.fullScreenAuxiliary) }
        return behavior
    }

    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

final class NotchMenuActions: NSObject {
    private let pin: () -> Void
    private let settings: () -> Void
    private let quit: () -> Void

    init(togglePinned: @escaping () -> Void, openSettings: @escaping () -> Void, quit: @escaping () -> Void) {
        self.pin = togglePinned
        self.settings = openSettings
        self.quit = quit
    }

    @objc func togglePinned(_ sender: Any?) { pin() }
    @objc func openSettings(_ sender: Any?) { settings() }
    @objc func quit(_ sender: Any?) { quit() }
}
