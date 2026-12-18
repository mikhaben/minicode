import AppKit

extension NSEvent.ModifierFlags {
    var reordersRings: Bool { contains(.option) || contains(.command) }
}

@MainActor
final class WidgetCursor: NSObject, NSMenuDelegate {
    private let write: (NSCursor) -> Void
    private var last: NSCursor?
    private weak var applicationMenu: NSMenu?
    private weak var previousDelegate: (any NSMenuDelegate)?
    private(set) var trackingMenu = false

    init(write: @escaping (NSCursor) -> Void = { $0.set() }) {
        self.write = write
    }

    func attach(to menu: NSMenu?) {
        guard let menu, menu.delegate !== self else { return }
        applicationMenu = menu
        previousDelegate = menu.delegate
        menu.delegate = self
    }

    func close() {
        if applicationMenu?.delegate === self { applicationMenu?.delegate = previousDelegate }
        trackingMenu = false
        apply(nil)
    }

    func hover(gear: Bool, ring: Bool, canReorder: Bool, modifiers: NSEvent.ModifierFlags) {
        guard !trackingMenu else { return }
        if gear {
            apply(.pointingHand)
        } else if ring {
            apply(canReorder && modifiers.reordersRings ? .openHand : .pointingHand)
        } else {
            apply(nil)
        }
    }

    func drag() {
        if !trackingMenu { apply(.closedHand) }
    }

    func leave() {
        if !trackingMenu { apply(nil) }
    }

    private func apply(_ cursor: NSCursor?) {
        if let cursor {
            write(cursor)
        } else if last != nil {
            write(.arrow)
        }
        last = cursor
    }

    func menuWillOpen(_ menu: NSMenu) {
        if menu === applicationMenu { previousDelegate?.menuWillOpen?(menu) }
        trackingMenu = true
        apply(nil)
    }

    func menu(_ menu: NSMenu, willHighlight item: NSMenuItem?) {
        if menu === applicationMenu { previousDelegate?.menu?(menu, willHighlight: item) }
        let actionable = item.map { $0.isEnabled && !$0.isSeparatorItem && !$0.isHidden } ?? false
        apply(actionable ? .pointingHand : nil)
    }

    func menuDidClose(_ menu: NSMenu) {
        trackingMenu = false
        apply(nil)
        if menu === applicationMenu { previousDelegate?.menuDidClose?(menu) }
    }

    static func enableBackgroundUpdates() {
        typealias MainConnection = @convention(c) () -> Int32
        typealias SetProperty = @convention(c) (Int32, Int32, CFString, CFTypeRef) -> Int32
        guard let handle = dlopen(nil, RTLD_LAZY) else { return }
        defer { dlclose(handle) }
        if let connection = dlsym(handle, "CGSMainConnectionID"),
            let property = dlsym(handle, "CGSSetConnectionProperty")
        {
            let id = unsafeBitCast(connection, to: MainConnection.self)()
            let set = unsafeBitCast(property, to: SetProperty.self)
            if set(id, id, "SetsCursorInBackground" as CFString, kCFBooleanTrue) == 0 { return }
        }
        FileHandle.standardError.write(Data("Minicode Widget: macOS declined background cursor updates.\n".utf8))
    }
}
