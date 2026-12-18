import AppKit
import SwiftUI

@MainActor
enum Design {
    static let baseScale: CGFloat = 44.0 / 117.0
    static var multiplier: CGFloat = 1
    static var scale: CGFloat { baseScale * multiplier }

    static func px(_ pixels: CGFloat) -> CGFloat { pixels * scale }

    private static let capRatio: CGFloat = 0.714

    static func fontSize(capPixels pixels: CGFloat) -> CGFloat {
        px(pixels) / capRatio
    }
}

@MainActor
enum Typography {
    static var percent: Font { Font.system(size: Design.fontSize(capPixels: 27), weight: .semibold) }
}

enum NotchMotion {
    static let unfold = Animation.spring(response: 0.42, dampingFraction: 0.78)
    static let contents = Animation.spring(response: 0.36, dampingFraction: 0.82)
    static let glide = Animation.spring(response: 0.5, dampingFraction: 0.86)
    static let reading = Animation.spring(response: 0.9, dampingFraction: 0.9)
    static let dismiss = Animation.easeOut(duration: 0.18)
    static let cardOpen = Animation.spring(response: 0.18, dampingFraction: 0.85)
    static let orbHover = Animation.spring(response: 0.36, dampingFraction: 0.7)
    static let merge = Animation.easeIn(duration: 0.2)

    static func staggerDelay(index: Int) -> Double {
        min(Double(index) * 0.045, 0.18)
    }

    static func stagger(index: Int) -> Animation {
        contents.delay(staggerDelay(index: index))
    }

    static func respectingReduceMotion(_ animation: Animation, _ reduce: Bool) -> Animation? {
        reduce ? nil : animation
    }

    @MainActor
    static var systemReducesMotion: Bool {
        NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    }
}

enum Glass {
    static let tint = Color.black.opacity(0.55)
    static let rim = Color.white.opacity(0.10)
    static let rimWidth: CGFloat = 1
}

extension View {
    func notchGlass<S: Shape>(_ shape: S) -> some View {
        background {
            ShapeVibrancy(shape: shape)
                .overlay(shape.fill(Glass.tint))
                .overlay(shape.stroke(Glass.rim, lineWidth: Glass.rimWidth))
        }
    }
}

final class MaskedEffectView: NSVisualEffectView {
    var pathProvider: ((CGRect) -> CGPath)?

    override func layout() {
        super.layout()
        guard let pathProvider else { return }
        let shape = (layer?.mask as? CAShapeLayer) ?? CAShapeLayer()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        shape.frame = bounds
        var flip = CGAffineTransform(a: 1, b: 0, c: 0, d: -1, tx: 0, ty: bounds.height)
        shape.path = pathProvider(bounds).copy(using: &flip)
        layer?.mask = shape
        CATransaction.commit()
    }
}

struct ShapeVibrancy<S: Shape>: NSViewRepresentable {
    let shape: S

    func makeNSView(context: Context) -> MaskedEffectView {
        let view = MaskedEffectView()
        view.material = .hudWindow
        view.blendingMode = .behindWindow
        view.state = .active
        view.wantsLayer = true
        view.pathProvider = { shape.path(in: $0).cgPath }
        return view
    }

    func updateNSView(_ view: MaskedEffectView, context: Context) {
        view.pathProvider = { shape.path(in: $0).cgPath }
        view.needsLayout = true
    }
}

struct CompactEmptyState: View {
    let label: String

    var body: some View {
        Text(label)
            .font(.system(size: 12.5, weight: .medium))
            .foregroundStyle(Color.csLabel)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 14)
            .padding(.vertical, 13)
    }
}

struct GlassDivider: View {
    var body: some View { Rectangle().fill(Color.csDivider).frame(height: 1) }
}

private func rgb(_ r: Double, _ g: Double, _ b: Double) -> Color {
    Color(red: r / 255, green: g / 255, blue: b / 255)
}

private func hex(_ v: Int) -> Color {
    rgb(Double((v >> 16) & 0xFF), Double((v >> 8) & 0xFF), Double(v & 0xFF))
}

extension Color {
    static let csTitle = hex(0xF2F2_F5)
    static let csLabel = hex(0xA6A6_B0)
    static let csFaint = hex(0x7A7C_88)
    static let csDivider = Color.white.opacity(0.08)
    static let csWell = Color.white.opacity(0.08)
    static let csRingTrack = hex(0x3030_30)
    static let csAccent = hex(0xF2F2_F5)
    static let csOnAccent = hex(0x1111_14)
    static let csOk = rgb(91, 208, 140)
    static let csOkDeep = rgb(67, 185, 119)
    static let csAmber = rgb(240, 194, 90)
    static let csAmberDeep = rgb(216, 162, 60)
    static let csCrit = rgb(240, 122, 106)
    static let csCritDeep = rgb(217, 88, 63)
}

enum UsageStyle {
    static func color(_ level: UsageLevel) -> Color {
        switch level {
        case .safe: .csOk
        case .warn: .csAmber
        case .critical: .csCrit
        }
    }

    static func gradient(_ level: UsageLevel) -> [Color] {
        switch level {
        case .safe: [.csOkDeep, .csOk]
        case .warn: [.csAmberDeep, .csAmber]
        case .critical: [.csCritDeep, .csCrit]
        }
    }
}

struct BrandMark: View {
    let provider: RingProvider
    var size: CGFloat = 16

    private static var icons: [RingProvider: NSImage] = [:]

    private var image: NSImage {
        if let existing = Self.icons[provider] { return existing }
        let image = NSImage(data: Data(provider.svg.utf8)) ?? NSImage()
        Self.icons[provider] = image
        return image
    }

    var body: some View {
        Image(nsImage: image)
            .resizable()
            .renderingMode(.template)
            .interpolation(.high)
            .frame(width: size, height: size)
            .foregroundStyle(Color.white)
    }
}
