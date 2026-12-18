import AppKit
import SwiftUI

@MainActor
func exerciseSnapshots(_ directory: URL, save: Bool) throws {
    for name in ["Linear", "Simple", "DotMatrix", "Spotlight"] {
        let data = try Data(contentsOf: directory.appendingPathComponent("\(name).json"))
        let input = try JSONDecoder().decode(NotchInput.self, from: data)
        let controller = NotchWindowController(send: { _ in })
        controller.apply(input)
        let model = controller.model
        check(model.snapshots.map(\.ring) == input.rings, "Rust ring identity and order reach the view")
        check(model.layout == input.layout, "card uses the selected layout")
        check(model.snapshots.contains { $0.ring.stale }, "includes stale data")
        if input.layout == .simple {
            model.isExpanded = true
            model.cardIndex = 0
            let rects = controller.interactiveRects
            check(!rects.contains { $0.contains(CGPoint(x: 200, y: 100)) }, "above the short Minimal card clicks pass through")
            check(rects.contains { $0.contains(CGPoint(x: 200, y: 188)) }, "the visible Minimal card accepts clicks")
        }
        guard save else { continue }
        func capture(_ state: String) throws {
            let frame = CGRect(origin: .zero, size: model.panelSize).integral
            let panel = NotchPanel(contentRect: frame)
            let view = NotchHostingView(rootView: NotchRootView(model: model))
            view.frame = frame
            panel.contentView = view
            defer { panel.close() }
            view.layoutSubtreeIfNeeded()
            guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else {
                throw CocoaError(.fileWriteUnknown)
            }
            view.cacheDisplay(in: view.bounds, to: bitmap)
            guard let png = bitmap.representation(using: .png, properties: [:]) else {
                throw CocoaError(.fileWriteUnknown)
            }
            try png.write(to: directory.appendingPathComponent("notch-\(state).png"))
        }
        model.isExpanded = true
        model.cardIndex = 0
        try capture(name)
        if input.layout == .spotlight {
            for index in model.snapshots.indices {
                model.cardIndex = index
                try capture("account-\(index)")
            }
            model.edge = .left
            model.isHoveringSettings = true
            try capture("left")
            model.isHoveringSettings = false
            model.cardIndex = nil
            model.isExpanded = false
            try capture("folded")
            model.edge = .top
            model.cutout = CGSize(width: 200, height: 32)
            model.isExpanded = true
            model.cardIndex = 0
            try capture("top")
        }
    }
}
