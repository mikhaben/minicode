import SwiftUI

struct NotchRootView: View {
    @ObservedObject var model: NotchViewModel
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var scale: CGFloat { Design.multiplier }

    var body: some View {
        GeometryReader { proxy in
            let place = NotchPlacement(edge: model.edge, panelSize: proxy.size)

            ZStack(alignment: .topLeading) {
                Color.clear

                notch(place)

                SettingsOrb(isHovered: model.isHoveringSettings, edge: model.edge, scale: scale)
                    .position(orbCentre(place))
                    .scaleEffect(model.isExpanded ? 1 : NotchLayout.orbMergeScale)
                    .opacity(model.isExpanded ? 1 : 0)
                    .animation(motion(orbMotion), value: model.isExpanded)

                if let provider = model.cardSnapshot, let index = model.cardIndex,
                    model.isExpanded
                {
                    NotchUsageCard(ring: provider.ring, layout: model.layout, scale: scale, edge: model.edge)
                        .id(model.cardShowing)
                        .geometryGroup()
                        .position(cardCentre(place, index: index, provider: provider))
                        .transition(
                            .opacity.combined(
                                with: .offset(
                                    x: model.edge.outward.x * Design.px(24),
                                    y: model.edge.outward.y * Design.px(24))))
                }
            }
            .frame(width: proxy.size.width, height: proxy.size.height)
        }
        .animation(motion(NotchMotion.unfold), value: model.isExpanded)
    }

    private var orbMotion: Animation {
        model.isExpanded ? NotchMotion.stagger(index: model.snapshots.count) : NotchMotion.merge
    }

    private func notch(_ place: NotchPlacement) -> some View {
        let shape = SideNotchShape(
            edge: model.edge, curlRadius: NotchLayout.curlRadius, cornerRadius: NotchLayout.cornerRadius)
        return Color.clear
            .frame(width: model.notchSize.width, height: model.notchSize.height)
            .notchGlass(shape)
            .overlay(alignment: contentAlignment) { cells }
            .overlay { carried }
            .clipShape(shape)
            .position(
                place.point(
                    along: model.notchLeadingInset + model.notchLength / 2,
                    across: model.notchDepth / 2))
    }

    @ViewBuilder
    private var cells: some View {
        let stack = ForEach(Array(model.snapshots.enumerated()), id: \.element.id) { index, provider in
            ProviderCell(ring: provider.ring, scale: scale)
                .frame(width: model.edge.isVertical ? nil : NotchLayout.cellAlong(for: model.edge))
                .opacity(model.isExpanded ? 1 : 0)
                .offset(
                    x: model.isExpanded ? 0 : model.edge.outward.x * Design.px(28),
                    y: model.isExpanded ? 0 : model.edge.outward.y * Design.px(28)
                )
                .animation(motion(NotchMotion.stagger(index: index)), value: model.isExpanded)
                .opacity(model.draggingIndex == index ? 0 : 1)
        }

        Group {
            if model.edge.isVertical {
                VStack(spacing: NotchLayout.cellSpacing) { stack }
                    .padding(.top, leadIn)
                    .frame(width: model.bodyDepth)
            } else {
                HStack(spacing: NotchLayout.cellSpacing) { stack }
                    .padding(.leading, leadIn)
                    .padding(.top, model.bezelInset)
                    .frame(height: model.bodyDepth)
            }
        }
        .allowsHitTesting(model.isExpanded)
    }

    @ViewBuilder
    private var carried: some View {
        if let index = model.draggingIndex, model.snapshots.indices.contains(index) {
            let inNotch = NotchPlacement(edge: model.edge, panelSize: model.notchSize)
            ProviderCell(ring: model.snapshots[index].ring, scale: scale)
                .frame(width: model.edge.isVertical ? nil : NotchLayout.cellAlong(for: model.edge))
                .position(
                    inNotch.point(
                        along: model.dragAlong
                            + (NotchLayout.cellAlong(for: model.edge) - NotchLayout.ringDiameter) / 2,
                        across: model.bezelInset + NotchLayout.bodyDepth(for: model.edge) / 2)
                )
                .transition(.identity)
        }
    }

    private var contentAlignment: Alignment {
        switch model.edge {
        case .right: .topTrailing
        case .left, .top: .topLeading
        }
    }

    private var leadIn: CGFloat {
        model.stackLead + NotchLayout.curlRadius + NotchLayout.padStart(for: model.edge)
    }

    private func motion(_ animation: Animation) -> Animation? {
        NotchMotion.respectingReduceMotion(animation, reduceMotion)
    }

    private func orbCentre(_ place: NotchPlacement) -> CGPoint {
        place.point(along: model.slack + model.orbHandlePoint.x, across: model.orbHandlePoint.y)
    }

    private func cardCentre(
        _ place: NotchPlacement, index: Int, provider: NotchProvider
    ) -> CGPoint {
        let size = model.cardSize(of: provider)
        let depth = model.edge.isVertical ? size.width : size.height
        return place.point(
            along: model.slack + model.ringCenter(index: index),
            across: model.cardInset - NotchCardMetrics.margin + depth / 2)
    }
}

struct ProviderRing: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let ring: NotchRing
    let scale: CGFloat

    private var sweep: CGFloat { CGFloat(min(max(ring.fraction ?? 0, 0), 1)) }

    var body: some View {
        ZStack {
            Circle()
                .strokeBorder(
                    Color.csRingTrack,
                    style: StrokeStyle(lineWidth: NotchLayout.trackStroke, dash: ring.stale ? [4, 3] : []))

            if ring.fraction != nil {
                Circle()
                    .inset(by: NotchLayout.trackStroke / 2)
                    .trim(from: 0, to: sweep)
                    .stroke(
                        ring.stale ? Color.csFaint : UsageStyle.color(ring.level),
                        style: StrokeStyle(lineWidth: NotchLayout.progressStroke, lineCap: .round)
                    )
                    .rotationEffect(.degrees(-90))
                    .animation(reduceMotion ? nil : NotchMotion.reading, value: sweep)
                    .animation(reduceMotion ? nil : NotchMotion.reading, value: ring.level)
            }

            BrandMark(provider: ring.provider, size: NotchLayout.glyphSize)
                .opacity(ring.stale ? 0.45 : (ring.spent ? 0.35 : 1))
        }
        .frame(width: NotchLayout.ringDiameter, height: NotchLayout.ringDiameter)
        .overlay(alignment: .bottomTrailing) {
            if let letter = ring.letter {
                AccountChip(letter: letter, active: ring.active, scale: scale)
                    .offset(x: NotchLayout.accountChipOverhang, y: NotchLayout.accountChipOverhang)
            }
        }
    }
}

private struct AccountChip: View {
    let letter: String
    let active: Bool
    let scale: CGFloat

    var body: some View {
        let side = NotchLayout.accountChipSize
        let halo = NotchLayout.accountChipHalo
        let plate = RoundedRectangle(cornerRadius: side * 0.3 + halo, style: .continuous)
        Text(letter)
            .font(.system(size: Design.fontSize(capPixels: 20), weight: .bold))
            .foregroundStyle(Color.csOnAccent)
            .frame(width: side, height: side)
            .background(
                RoundedRectangle(cornerRadius: side * 0.3, style: .continuous)
                    .fill(Color.csAccent)
            )
            .padding(halo)
            .background(plate.fill(Color.black.opacity(0.6)))
            .overlay {
                if active {
                    plate.strokeBorder(Color.csAccent.opacity(0.6), lineWidth: NotchLayout.activeKeyline)
                }
            }
    }
}

struct ProviderCell: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let ring: NotchRing
    let scale: CGFloat

    var body: some View {
        VStack(spacing: NotchLayout.ringLabelGap) {
            ProviderRing(ring: ring, scale: scale)
            Text(ring.headline)
                .font(Typography.percent)
                .foregroundStyle(ring.stale ? Color.csFaint : Color.csTitle)
                .fixedSize(horizontal: true, vertical: false)
                .frame(height: NotchLayout.percentLineHeight)
                .contentTransition(.numericText())
                .animation(reduceMotion ? nil : NotchMotion.reading, value: ring.headline)
        }
        .frame(height: NotchLayout.cellExtent)
    }
}

struct SettingsOrb: View {
    let isHovered: Bool
    var edge: NotchEdge = .right
    let scale: CGFloat

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    static func restingTrim(for edge: NotchEdge) -> ClosedRange<CGFloat> {
        switch edge {
        case .right: 0.75...1.0
        case .left, .top: 0.5...0.75
        }
    }

    private var restingTrim: ClosedRange<CGFloat> { Self.restingTrim(for: edge) }
    private var arcRadius: CGFloat { NotchLayout.orbArcRadius }

    var body: some View {
        ZStack {
            Circle()
                .trim(from: restingTrim.lowerBound, to: restingTrim.upperBound)
                .stroke(
                    Glass.tint,
                    style: StrokeStyle(lineWidth: NotchLayout.orbStroke, lineCap: .round)
                )
                .frame(width: arcRadius * 2, height: arcRadius * 2)
                .opacity(isHovered ? 0 : 1)
                .scaleEffect(isHovered ? 0.86 : 1)

            Color.clear
                .frame(width: NotchLayout.orbDiameter, height: NotchLayout.orbDiameter)
                .notchGlass(Circle())
                .opacity(isHovered ? 1 : 0)
                .scaleEffect(isHovered ? 1 : 1.1)

            Image(systemName: "gearshape")
                .font(.system(size: NotchLayout.orbGlyph, weight: .regular))
                .foregroundStyle(Color.csTitle)
                .opacity(isHovered ? 1 : 0)
                .scaleEffect(isHovered ? 1 : 0.5)
                .rotationEffect(.degrees(isHovered ? 0 : -60))
        }
        .frame(
            width: arcRadius * 2 + NotchLayout.orbStroke,
            height: arcRadius * 2 + NotchLayout.orbStroke
        )
        .animation(NotchMotion.respectingReduceMotion(NotchMotion.orbHover, reduceMotion), value: isHovered)
    }
}
