import SwiftUI

struct NotchProvider: Identifiable, Equatable {
    let ring: NotchRing
    let cardSize: CGSize

    var key: String { ring.key }
    var id: String { ring.key }
}

struct NotchIdentityState: Equatable {
    let cardIndex: Int?
    let hoveredIndex: Int?

    static func reconcile(
        previous: [String], current: [String], cardIndex: Int?, hoveredIndex: Int?
    ) -> NotchIdentityState {
        func reindex(_ oldIndex: Int?) -> Int? {
            guard let oldIndex, previous.indices.contains(oldIndex) else { return nil }
            return current.firstIndex(of: previous[oldIndex])
        }
        return NotchIdentityState(
            cardIndex: reindex(cardIndex), hoveredIndex: reindex(hoveredIndex))
    }
}

@MainActor
final class NotchViewModel: ObservableObject {
    @Published var snapshots: [NotchProvider] = []
    @Published var cardIndex: Int?
    @Published var cardShowing = 0
    @Published var isExpanded = false
    @Published var isPinned = false
    @Published var isHoveringSettings = false
    @Published var draggingIndex: Int?
    @Published var dragAlong: CGFloat = 0
    @Published var edge: NotchEdge = .right
    @Published var cutout: CGSize?
    @Published var layout: CardLayout = .spotlight

    var bezelInset: CGFloat { cutout?.height ?? 0 }

    var bodyDepth: CGFloat { NotchLayout.bodyDepth(for: edge) + bezelInset }

    var orbHandlePoint: CGPoint {
        CGPoint(x: shapeLength, y: NotchLayout.orbInsetFromEdge)
    }

    func isOnOrbHandle(along: CGFloat, across: CGFloat) -> Bool {
        hypot(along - orbHandlePoint.x, across - orbHandlePoint.y) <= NotchLayout.orbHotZone / 2
    }

    var cardInset: CGFloat {
        bodyDepth + NotchLayout.cardGap
    }

    func ringCenter(index: Int) -> CGFloat {
        stackLead + NotchLayout.ringCenter(index: index, edge: edge)
    }

    var stackLead: CGFloat {
        (shapeLength - NotchLayout.shapeLength(cellCount: snapshots.count, edge: edge)) / 2
    }

    var cardSnapshot: NotchProvider? {
        guard let cardIndex, snapshots.indices.contains(cardIndex) else { return nil }
        return snapshots[cardIndex]
    }

    func cardSize(_ providers: [NotchProvider]) -> CGSize {
        NotchCardMetrics.size(
            CGSize(
                width: NotchCardMetrics.totalWidth,
                height: max(providers.map(\.cardSize.height).max() ?? 0, NotchCardMetrics.minHeight)),
            edge: edge)
    }

    func cardSize(of provider: NotchProvider) -> CGSize {
        NotchCardMetrics.size(provider.cardSize, edge: edge)
    }

    var shapeLength: CGFloat { shapeLength(cellCount: snapshots.count) }
    var panelSize: CGSize { panelSize(for: snapshots) }
    var slack: CGFloat { slack(for: snapshots) }

    func slack(for providers: [NotchProvider]) -> CGFloat {
        NotchLayout.slack(for: edge, cardSize: cardSize(providers))
    }

    func shapeLength(cellCount: Int) -> CGFloat {
        let stack = NotchLayout.shapeLength(cellCount: cellCount, edge: edge)
        guard let cutout else { return stack }
        return max(stack, cutout.width + 2 * NotchLayout.curlRadius)
    }

    func panelSize(for providers: [NotchProvider]) -> CGSize {
        let card = cardSize(providers)
        return NotchPlacement.panelSize(
            edge: edge,
            length: shapeLength(cellCount: providers.count)
                + 2 * NotchLayout.slack(for: edge, cardSize: card),
            depth: NotchLayout.cardDepth(for: edge, cardSize: card) + bodyDepth)
    }

    var notchLength: CGFloat {
        isExpanded ? shapeLength : restingLength
    }

    var notchDepth: CGFloat {
        isExpanded ? bodyDepth : restingDepth
    }

    var restingLength: CGFloat { cutout?.width ?? NotchLayout.pillHeight }
    var restingDepth: CGFloat { cutout == nil ? NotchLayout.pillWidth : 0 }
    var restingHotDepth: CGFloat { cutout?.height ?? restingDepth + NotchLayout.pillHotZone }

    var notchSize: CGSize {
        NotchPlacement.panelSize(edge: edge, length: notchLength, depth: notchDepth)
    }

    var notchLeadingInset: CGFloat {
        slack + (shapeLength - notchLength) / 2
    }
}
