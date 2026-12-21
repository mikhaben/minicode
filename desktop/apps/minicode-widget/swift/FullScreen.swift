import AppKit

enum FullScreen {
    static func covers(_ display: CGRect, frontmost: pid_t, windows: NSArray) -> Bool {
        windows.contains { entry in
            guard let window = entry as? NSDictionary,
                (window[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == frontmost,
                let layer = window[kCGWindowLayer as String] as? Int, layer >= 0,
                let alpha = window[kCGWindowAlpha as String] as? Double, alpha > 0,
                let bounds = window[kCGWindowBounds as String] as? NSDictionary,
                let rect = CGRect(dictionaryRepresentation: bounds)
            else { return false }
            return rect.contains(display)
        }
    }

    @MainActor
    static func obscures(_ screen: NSScreen) -> Bool {
        guard let app = NSWorkspace.shared.frontmostApplication,
            app.processIdentifier != ProcessInfo.processInfo.processIdentifier,
            let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber,
            let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
        else { return false }
        return covers(CGDisplayBounds(number.uint32Value), frontmost: app.processIdentifier, windows: windows as NSArray)
    }
}

enum NotchVisibilityAction: Equatable {
    case none
    case hide
    case show
    case reattachSpace
}

struct NotchVisibilityState: Equatable {
    private(set) var isHidden = true
    private var visibilityRecoveryRefused = false
    private var spaceRecoveryRefused = false

    mutating func reset() {
        isHidden = true
        visibilityRecoveryRefused = false
        spaceRecoveryRefused = false
    }

    mutating func transition(
        hide: Bool, isVisible: Bool, isOnActiveSpace: Bool, recoverSpace: Bool, menuActive: Bool = false
    ) -> NotchVisibilityAction {
        if hide {
            visibilityRecoveryRefused = false
            spaceRecoveryRefused = false
            guard !isHidden else { return .none }
            isHidden = true
            return .hide
        }
        if isHidden {
            guard !menuActive else { return .none }
            isHidden = false
            visibilityRecoveryRefused = false
            spaceRecoveryRefused = false
            return .show
        }
        if menuActive {
            return .none
        }
        if recoverSpace {
            visibilityRecoveryRefused = false
            spaceRecoveryRefused = false
        }
        if !isVisible {
            guard !visibilityRecoveryRefused else { return .none }
            return .show
        }
        visibilityRecoveryRefused = false
        guard !isOnActiveSpace else {
            spaceRecoveryRefused = false
            return .none
        }
        return spaceRecoveryRefused ? .none : .reattachSpace
    }

    mutating func recordShowResult(isVisible: Bool) {
        visibilityRecoveryRefused = !isVisible
    }

    mutating func recordReattachResult(isOnActiveSpace: Bool) {
        spaceRecoveryRefused = !isOnActiveSpace
    }
}
