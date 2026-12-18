import AppKit
import SwiftUI

struct NotchUsageCard: View {
    let ring: NotchRing
    let layout: CardLayout
    let scale: CGFloat
    var edge: NotchEdge = .right

    private var tail: CardTailShape.Side {
        switch edge {
        case .right: .trailing
        case .left: .leading
        case .top: .top
        }
    }

    private var tailPadding: Edge.Set {
        switch tail {
        case .trailing: .trailing
        case .leading: .leading
        case .top: .top
        }
    }

    var body: some View {
        UsageSection(ring: ring, layout: layout)
            .frame(width: NotchCardMetrics.cardWidth)
            .padding(tailPadding, NotchCardMetrics.tailLength)
            .notchGlass(NotchCardMetrics.shape(tail: tail))
            .clipShape(NotchCardMetrics.shape(tail: tail))
            .padding(NotchCardMetrics.margin)
            .animation(nil, value: layout)
            .animation(nil, value: ring.key)
    }
}

@MainActor
enum NotchCardMetrics {
    static let cardWidth: CGFloat = 360
    static let margin: CGFloat = 8
    static var tailLength: CGFloat { Design.px(75) }
    static var tailHeight: CGFloat { Design.px(87) }
    static var totalWidth: CGFloat { cardWidth + tailLength + 2 * margin }
    static var minHeight: CGFloat { totalWidth / 2 }
    static var cardCorner: CGFloat { Design.px(49.5) }
    static var tailTipRadius: CGFloat { Design.px(9) }
    static var tailBaseFillet: CGFloat { Design.px(34) }

    static func shape(tail: CardTailShape.Side) -> CardTailShape {
        CardTailShape(
            radius: cardCorner, tailLength: tailLength, tailHeight: tailHeight,
            tipRadius: tailTipRadius, baseFillet: tailBaseFillet, tail: tail)
    }

    static func size(_ measured: CGSize, edge: NotchEdge) -> CGSize {
        guard !edge.isVertical else { return measured }
        return CGSize(width: measured.width - tailLength, height: measured.height + tailLength)
    }

    static func height(for ring: NotchRing, layout: CardLayout) -> CGFloat {
        let key = Key(ring: ring, layout: layout, multiplier: Design.multiplier)
        if let cached = cache[ring.key], cached.key == key { return cached.height }

        let host = NSHostingView(
            rootView: NotchUsageCard(ring: ring, layout: layout, scale: Design.multiplier))
        host.appearance = NSAppearance(named: .darkAqua)
        host.frame = CGRect(x: 0, y: 0, width: totalWidth, height: 0)
        host.layoutSubtreeIfNeeded()
        let height = host.fittingSize.height
        cache[ring.key] = (key, height)
        return height
    }

    static func forget(keeping keys: Set<String>) {
        cache = cache.filter { keys.contains($0.key) }
    }

    struct Key: Equatable {
        private struct Row: Equatable {
            let label: String
            let caption: String?
            let percent: String
            let showsReset: Bool
        }

        private let name: String
        private let email: String?
        private let plan: String?
        private let state: String?
        private let empty: String?
        private let rows: [Row]
        private let resetCount: Int
        let layout: CardLayout
        let multiplier: CGFloat

        init(ring: NotchRing, layout: CardLayout, multiplier: CGFloat) {
            name = ring.name
            email = ring.email
            plan = ring.plan
            state = ring.state
            empty = ring.empty
            rows = ring.meters.map {
                Row(label: $0.label, caption: $0.caption, percent: $0.percent, showsReset: !$0.passed && $0.reset != nil)
            }
            resetCount = ring.resets.count
            self.layout = layout
            self.multiplier = multiplier
        }
    }

    private static var cache: [String: (key: Key, height: CGFloat)] = [:]
}

struct UsageSection: View {
    let ring: NotchRing
    let layout: CardLayout

    var body: some View {
        VStack(spacing: 0) {
            AccountHeader(ring: ring)
            GlassDivider()
            if !ring.meters.isEmpty {
                meters
                if !ring.resets.isEmpty {
                    GlassDivider()
                    LimitResetStrip(resets: ring.resets)
                }
            } else if let empty = ring.empty {
                CompactEmptyState(label: empty)
            }
        }
    }

    @ViewBuilder private var meters: some View {
        switch layout {
        case .spotlight:
            SpotlightMeters(hero: ring.meters.first, compact: Array(ring.meters.dropFirst()), stale: ring.stale)
        case .linear, .simple, .dotMatrix:
            MeterRows(rows: ring.meters, layout: layout, stale: ring.stale)
        }
    }
}

struct AccountTile: View {
    let letter: String
    var size: CGFloat = 24
    var active = false

    private static let keylineGap: CGFloat = 2.5

    private var radius: CGFloat { size * 0.26 }

    var body: some View {
        Text(letter)
            .font(.system(size: size * 0.5, weight: .bold))
            .foregroundStyle(Color.csOnAccent)
            .frame(width: size, height: size)
            .background(
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .fill(Color.csAccent)
            )
            .overlay {
                if active {
                    RoundedRectangle(cornerRadius: radius + Self.keylineGap, style: .continuous)
                        .strokeBorder(Color.csAccent.opacity(0.6), lineWidth: 1)
                        .padding(-Self.keylineGap)
                }
            }
    }
}

struct PlanChip: View {
    let plan: String

    var body: some View {
        Text(plan)
            .font(.system(size: 10.5, weight: .semibold))
            .foregroundStyle(Color.csLabel)
            .lineLimit(1)
            .fixedSize(horizontal: true, vertical: false)
            .padding(.vertical, 3)
            .padding(.horizontal, 7)
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color.csWell))
    }
}

struct AccountHeader: View {
    let ring: NotchRing

    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            AccountTile(letter: ring.initial, active: ring.active)
            VStack(alignment: .leading, spacing: 2) {
                Text(ring.name)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Color.csTitle)
                    .lineLimit(1)
                if let email = ring.email {
                    Text(email)
                        .font(.system(size: 11.5))
                        .foregroundStyle(Color.csLabel)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                if let state = ring.state {
                    Text(state)
                        .font(.system(size: 11))
                        .foregroundStyle(Color.csFaint)
                        .lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 8)
            if let plan = ring.plan { PlanChip(plan: plan) }
        }
        .padding(.horizontal, 16)
        .padding(.top, 14)
        .padding(.bottom, 12)
    }
}

private struct LimitResetStrip: View {
    let resets: [NotchLimitReset]

    var body: some View {
        VStack(spacing: 5) {
            ForEach(resets) { reset in
                HStack(spacing: 8) {
                    Text(reset.title).font(.system(size: 11)).foregroundStyle(Color.csFaint)
                        .lineLimit(1).truncationMode(.tail)
                    Spacer(minLength: 8)
                    Text("\(reset.value)\(Text(reset.stamp ?? "").fontWeight(.semibold))")
                        .font(.system(size: 11)).foregroundStyle(Color.csLabel)
                        .lineLimit(1).layoutPriority(1)
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
    }
}

enum MeterProjection: Equatable {
    case live
    case staleValue
    case resetPassed

    init(meter: NotchMeter, stale: Bool) {
        if meter.passed {
            self = .resetPassed
        } else {
            self = stale ? .staleValue : .live
        }
    }
}

private struct ResetText: View {
    let line: NotchResetLine?
    var size: CGFloat = 11

    var body: some View {
        if let line {
            text(line)
                .foregroundStyle(Color.csLabel)
                .font(.system(size: size))
                .lineLimit(1)
        }
    }

    private func text(_ line: NotchResetLine) -> Text {
        let stamp = Text(line.stamp).fontWeight(.semibold)
        guard let countdown = line.countdown else { return Text("\(line.lead)\(stamp)") }
        return Text("\(line.lead)\(Text(countdown).fontWeight(.semibold)) · \(stamp)")
    }
}

private struct MeterRows: View {
    let rows: [NotchMeter]
    let layout: CardLayout
    var stale = false

    private var isSimple: Bool { layout == .simple }
    private var isDotMatrix: Bool { layout == .dotMatrix }
    private var barVariant: ProgressBar.Variant {
        isDotMatrix ? .dotMatrix : .capsule(height: 7)
    }

    var body: some View {
        VStack(spacing: isSimple ? 13 : 16) {
            ForEach(rows) { row($0) }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, isSimple ? 16 : 12)
    }

    @ViewBuilder private func row(_ meter: NotchMeter) -> some View {
        let projection = MeterProjection(meter: meter, stale: stale)
        VStack(alignment: .leading, spacing: 9) {
            if !isSimple {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(meter.label).font(.system(size: 12.5, weight: .semibold)).foregroundStyle(Color.csTitle)
                    if let caption = meter.caption {
                        Text(caption).font(.system(size: 11)).foregroundStyle(Color.csFaint)
                    }
                    Spacer(minLength: 8)
                    switch projection {
                    case .live:
                        Text(meter.percent)
                            .font(.system(size: isDotMatrix ? 15 : 17, weight: .bold, design: .monospaced))
                            .foregroundStyle(UsageStyle.color(meter.level))
                    case .staleValue:
                        Text(meter.percent)
                            .font(.system(size: isDotMatrix ? 15 : 17, weight: .bold, design: .monospaced))
                            .foregroundStyle(Color.csFaint)
                    case .resetPassed:
                        Text(meter.percent)
                            .font(.system(size: isDotMatrix ? 15 : 17, weight: .bold))
                            .foregroundStyle(Color.csFaint)
                    }
                }
            }
            ProgressBar(fraction: meter.fraction, level: meter.level, variant: barVariant, stale: stale)
            if !isSimple, projection != .resetPassed {
                ResetText(line: meter.reset, size: isDotMatrix ? 10.5 : 11)
            }
        }
    }
}

private struct ProgressBar: View {
    enum Variant {
        case capsule(height: CGFloat)
        case dotMatrix
    }
    let fraction: CGFloat
    let level: UsageLevel
    let variant: Variant
    var stale = false

    var body: some View {
        switch variant {
        case .capsule(let height):
            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule().fill(Color.csWell)
                    Group {
                        if stale {
                            Capsule().fill(Color.csFaint.opacity(0.45))
                        } else {
                            Capsule().fill(
                                LinearGradient(
                                    colors: UsageStyle.gradient(level), startPoint: .leading,
                                    endPoint: .trailing))
                        }
                    }
                    .frame(width: max(0, geo.size.width * fraction))
                }
            }
            .frame(height: height)
            .modifier(CriticalGlow(active: level == .critical && !stale, color: .csCrit))
        case .dotMatrix:
            let side: CGFloat = 9
            let gap: CGFloat = 3
            Canvas { gc, size in
                let fillColor = stale ? Color.csFaint.opacity(0.45) : UsageStyle.color(level)
                let spacing = side + gap
                let cols = max(1, Int((size.width + gap) / spacing))
                let gridW = CGFloat(cols) * side + CGFloat(cols - 1) * gap
                let x0 = (size.width - gridW) / 2
                let y = (size.height - side) / 2
                let filled = Int((fraction * CGFloat(cols)).rounded())
                let radius = side * 0.18
                for col in 0..<cols {
                    let rect = CGRect(x: x0 + CGFloat(col) * spacing, y: y, width: side, height: side)
                    let color = col < filled ? fillColor : Color.csFaint.opacity(0.3)
                    gc.fill(Path(roundedRect: rect, cornerRadius: radius), with: .color(color))
                }
            }
            .frame(height: side)
        }
    }
}

private struct SpotlightMeters: View {
    let hero: NotchMeter?
    let compact: [NotchMeter]
    var stale = false

    var body: some View {
        VStack(spacing: 0) {
            heroBlock
            ForEach(compact) { compactRow($0) }
        }
    }

    private var heroBlock: some View {
        let projection = hero.map { MeterProjection(meter: $0, stale: stale) } ?? .live
        return VStack(alignment: .leading, spacing: 13) {
            HStack(alignment: .center, spacing: 14) {
                percent(hero, projection: projection, value: 46, unit: 24)
                VStack(alignment: .leading, spacing: 4) {
                    Text("\(hero?.label ?? "Usage") limit")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(Color.csLabel)
                    if projection != .resetPassed {
                        ResetText(line: hero?.reset, size: 10.5)
                    }
                }
                Spacer(minLength: 0)
            }
            ProgressBar(
                fraction: hero?.fraction ?? 0, level: hero?.level ?? .safe,
                variant: .capsule(height: 6), stale: stale)
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func compactRow(_ meter: NotchMeter) -> some View {
        let projection = MeterProjection(meter: meter, stale: stale)
        return HStack(spacing: 12) {
            percent(meter, projection: projection, value: 28, unit: 15)
            VStack(alignment: .leading, spacing: 2) {
                Text(meter.label)
                    .font(.system(size: 11.5, weight: .medium))
                    .foregroundStyle(Color.csTitle)
                if projection != .resetPassed {
                    ResetText(line: meter.reset, size: 10)
                }
            }
            Spacer(minLength: 8)
            ProgressBar(fraction: meter.fraction, level: meter.level, variant: .capsule(height: 5), stale: stale)
                .frame(width: 80)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
    }

    @ViewBuilder private func percent(
        _ meter: NotchMeter?, projection: MeterProjection, value: CGFloat, unit: CGFloat
    ) -> some View {
        if let meter, projection == .resetPassed {
            Text(meter.percent)
                .font(.system(size: value * 0.55, weight: .bold))
                .foregroundStyle(Color.csFaint)
        } else if let meter {
            let color: Color = projection == .live ? UsageStyle.color(meter.level) : .csFaint
            let parts = SpotlightPercent(meter.percent)
            (Text(parts.number).font(.system(size: value, weight: .bold, design: .monospaced))
                + Text(parts.unit).font(.system(size: unit, weight: .bold, design: .monospaced)))
                .foregroundStyle(color)
        } else {
            Text("—")
                .font(.system(size: value, weight: .bold, design: .monospaced))
                .foregroundStyle(Color.csFaint)
        }
    }
}

struct SpotlightPercent: Equatable {
    let number: String
    let unit: String

    init(_ percent: String) {
        if percent.hasSuffix("%") {
            number = String(percent.dropLast())
            unit = "%"
        } else {
            number = percent
            unit = ""
        }
    }
}

private struct CriticalGlow: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let active: Bool
    let color: Color

    func body(content: Content) -> some View {
        if active && !reduceMotion {
            TimelineView(.animation(minimumInterval: 1.0 / 30)) { ctx in
                let t = ctx.date.timeIntervalSinceReferenceDate
                let phase = (sin(t * 2 * .pi / 2.2) + 1) / 2
                content.shadow(color: color.opacity(phase * 0.55), radius: phase * 7)
            }
        } else {
            content
        }
    }
}
