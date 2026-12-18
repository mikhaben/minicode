import AppKit

enum NotchEdge: String, Decodable, Sendable {
    case right
    case left
    case top

    var isVertical: Bool { self != .top }

    var outward: CGPoint {
        switch self {
        case .right: CGPoint(x: 1, y: 0)
        case .left: CGPoint(x: -1, y: 0)
        case .top: CGPoint(x: 0, y: -1)
        }
    }
}

struct CameraCutout: Equatable {
    let minX: CGFloat
    let width: CGFloat
    let height: CGFloat
}

@MainActor
protocol ScreenDescribing {
    var frameValue: CGRect { get }
    var visibleFrameValue: CGRect { get }
    var displayIdentifier: String? { get }
    var cameraCutout: CameraCutout? { get }
}

extension NSScreen: ScreenDescribing {
    var frameValue: CGRect { frame }
    var visibleFrameValue: CGRect { visibleFrame }

    var displayIdentifier: String? {
        guard let number = deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber,
            let uuid = CGDisplayCreateUUIDFromDisplayID(number.uint32Value)?.takeRetainedValue()
        else { return nil }
        return CFUUIDCreateString(nil, uuid) as String
    }

    var cameraCutout: CameraCutout? {
        guard let left = auxiliaryTopLeftArea, let right = auxiliaryTopRightArea else { return nil }
        let width = frame.width - left.width - right.width
        let height = max(safeAreaInsets.top, left.height, right.height)
        guard width > 0, height > 0 else { return nil }
        return CameraCutout(minX: left.width, width: width, height: height)
    }
}

@MainActor
enum NotchGeometry {
    static func panelFrame(
        for screen: some ScreenDescribing, panelSize: CGSize, edge: NotchEdge = .right
    ) -> CGRect {
        let full = screen.frameValue
        let usable = screen.visibleFrameValue
        let width = panelSize.width.rounded(.up)
        let height = panelSize.height.rounded(.up)

        let origin: CGPoint
        switch edge {
        case .right:
            origin = CGPoint(x: usable.maxX - width, y: full.midY - height / 2)
        case .left:
            origin = CGPoint(x: usable.minX, y: full.midY - height / 2)
        case .top:
            let centre = screen.cameraCutout.map { full.minX + $0.minX + $0.width / 2 } ?? full.midX
            origin = CGPoint(x: centre - width / 2, y: full.maxY - height)
        }

        return CGRect(x: origin.x.rounded(), y: origin.y.rounded(), width: width, height: height)
    }

    static func preferredScreen<Screen: ScreenDescribing>(from screens: [Screen], displayID: String?) -> Screen? {
        if let displayID, let picked = screens.first(where: { $0.displayIdentifier == displayID }) {
            return picked
        }
        return screens.first
    }
}

struct NotchPlacement {
    let edge: NotchEdge
    let panelSize: CGSize

    func point(along: CGFloat, across: CGFloat) -> CGPoint {
        switch edge {
        case .right: CGPoint(x: panelSize.width - across, y: along)
        case .left: CGPoint(x: across, y: along)
        case .top: CGPoint(x: along, y: across)
        }
    }

    func rect(along: CGFloat, across: CGFloat, length: CGFloat, depth: CGFloat) -> CGRect {
        switch edge {
        case .right:
            CGRect(x: panelSize.width - across - depth, y: along, width: depth, height: length)
        case .left:
            CGRect(x: across, y: along, width: depth, height: length)
        case .top:
            CGRect(x: along, y: across, width: length, height: depth)
        }
    }

    static func panelSize(edge: NotchEdge, length: CGFloat, depth: CGFloat) -> CGSize {
        edge.isVertical ? CGSize(width: depth, height: length) : CGSize(width: length, height: depth)
    }

    func along(of point: CGPoint) -> CGFloat {
        edge.isVertical ? point.y : point.x
    }

    func across(of point: CGPoint) -> CGFloat {
        switch edge {
        case .right: panelSize.width - point.x
        case .left: point.x
        case .top: point.y
        }
    }
}

@MainActor
enum NotchLayout {
    static var sideBodyDepth: CGFloat { Design.px(186) }

    static func bodyDepth(for edge: NotchEdge) -> CGFloat {
        edge.isVertical ? sideBodyDepth : 2 * sideRingMargin + cellExtent
    }

    private static var sideRingMargin: CGFloat { (sideBodyDepth - ringDiameter) / 2 }

    static var curlRadius: CGFloat { Design.px(103) }
    static var cornerRadius: CGFloat { Design.px(78.8) }
    static var padTop: CGFloat { Design.px(69.5) }
    static var padBottom: CGFloat { Design.px(50.1) }
    static var cellSpacing: CGFloat { Design.px(83.5) }

    static var pillWidth: CGFloat { Design.px(26) }
    static var pillHeight: CGFloat { Design.px(210) }
    static var pillHotZone: CGFloat { Design.px(90) }

    static var ringDiameter: CGFloat { Design.px(117) }
    static var trackStroke: CGFloat { Design.px(15.5) }
    static var progressStroke: CGFloat { Design.px(8) }
    static var glyphSize: CGFloat { Design.px(46) }
    static var ringLabelGap: CGFloat { Design.px(26.9) }

    static var accountChipSize: CGFloat { Design.px(45) }
    static var accountChipHalo: CGFloat { Design.px(6.5) }
    static var accountChipOverhang: CGFloat { Design.px(17) }
    static var activeKeyline: CGFloat { Design.px(2.66) }

    static var orbDiameter: CGFloat { Design.px(124) }
    static var orbStroke: CGFloat { Design.px(18) }
    static var orbGap: CGFloat { Design.px(27) }
    static var orbArcRadius: CGFloat { curlRadius - orbGap }
    static var orbGlyph: CGFloat { Design.px(56) }
    static var orbMergeScale: CGFloat { (curlRadius + orbStroke) / orbArcRadius }
    static var orbHotZone: CGFloat { Design.px(152) }

    static var cardGap: CGFloat { Design.px(28) }

    static var percentLineHeight: CGFloat {
        if let cached = lineHeightCache, cached.multiplier == Design.multiplier { return cached.height }
        let font = NSFont.systemFont(ofSize: Design.fontSize(capPixels: 27), weight: .semibold)
        let height = ceil(font.ascender - font.descender + font.leading)
        lineHeightCache = (Design.multiplier, height)
        return height
    }

    private static var lineHeightCache: (multiplier: CGFloat, height: CGFloat)?

    static var cellExtent: CGFloat { ringDiameter + ringLabelGap + percentLineHeight }

    static func cellAlong(for edge: NotchEdge) -> CGFloat {
        edge.isVertical ? cellExtent : ringDiameter
    }

    static func cellPitch(for edge: NotchEdge) -> CGFloat {
        cellAlong(for: edge) + cellSpacing
    }

    static func padStart(for edge: NotchEdge) -> CGFloat {
        edge.isVertical ? padTop : (padTop + padBottom) / 2
    }

    static func padEnd(for edge: NotchEdge) -> CGFloat {
        edge.isVertical ? padBottom : (padTop + padBottom) / 2
    }

    static func ringCenter(index: Int, edge: NotchEdge = .right) -> CGFloat {
        curlRadius + padStart(for: edge) + ringDiameter / 2 + CGFloat(index) * cellPitch(for: edge)
    }

    static func bodyLength(cellCount: Int, edge: NotchEdge = .right) -> CGFloat {
        let start = padStart(for: edge)
        let end = padEnd(for: edge)
        guard cellCount > 0 else { return start + end }
        return start + CGFloat(cellCount) * cellAlong(for: edge)
            + CGFloat(cellCount - 1) * cellSpacing + end
    }

    static var orbInsetFromEdge: CGFloat { curlRadius }

    static func shapeLength(cellCount: Int, edge: NotchEdge = .right) -> CGFloat {
        bodyLength(cellCount: cellCount, edge: edge) + 2 * curlRadius
    }

    static func slack(for edge: NotchEdge, cardSize: CGSize) -> CGFloat {
        edge.isVertical ? max(endSlack, cardSize.height / 2) : max(endSlack, cardSize.width / 2)
    }

    private static var endSlack: CGFloat { Design.px(190) }

    static func cardDepth(for edge: NotchEdge, cardSize: CGSize) -> CGFloat {
        (edge.isVertical ? cardSize.width : cardSize.height) + cardGap
    }
}
