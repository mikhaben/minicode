import AppKit
import SwiftUI

@MainActor
final class NotchWindowController {
    let model = NotchViewModel()

    var send: (String) -> Void
    private var cardTrigger: CardTrigger = .hover
    private var display: String?
    private var showInFullScreen = true

    init(send: @escaping (String) -> Void) {
        self.send = send
    }

    private var panel: NotchPanel?
    private var hostingView: NotchHostingView<NotchRootView>?
    private var appObservers: [NSObjectProtocol] = []
    private var mouseMonitors: [Any] = []
    private var clearHoverWork: DispatchWorkItem?
    private var cursorTimer: Timer?
    private var isShown = false

    private let hoverGrace: TimeInterval = 0.25
    private let foldGrace: TimeInterval = 0.45
    private var foldWork: DispatchWorkItem?
    private let cursor = WidgetCursor()
    private(set) var hoveredIndex: Int?
    private var lastVisibleFrame: CGRect?
    private var lastScreenFrame: CGRect?
    private var lastScreenID: String?

    private var workspaceObservers: [NSObjectProtocol] = []
    private var visibility = NotchVisibilityState()
    private var hiddenForFullScreen: Bool { visibility.isHidden }

    func show() {
        guard !isShown else { return }
        isShown = true
        WidgetCursor.enableBackgroundUpdates()
        cursor.attach(to: NSApp.mainMenu?.items.first?.submenu)
        relocate(providers: model.snapshots)
        startDisplayPoll()
        let workspace = NSWorkspace.shared.notificationCenter
        workspaceObservers.append(
            workspace.addObserver(
                forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.updateVisibility() }
            })
        for event in [
            NSWorkspace.activeSpaceDidChangeNotification,
            NSWorkspace.didWakeNotification,
            NSWorkspace.sessionDidBecomeActiveNotification,
        ] {
            workspaceObservers.append(
                workspace.addObserver(forName: event, object: nil, queue: .main) { [weak self] _ in
                    MainActor.assumeIsolated { self?.updateVisibility(recoverSpace: true) }
                })
        }
        workspaceObservers.append(
            workspace.addObserver(
                forName: NSWorkspace.screensDidWakeNotification, object: nil, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.relocate(providers: self?.model.snapshots ?? []) }
            })

        let center = NotificationCenter.default
        appObservers.append(
            center.addObserver(
                forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.relocate(providers: self?.model.snapshots ?? []) }
            })
        for event in [
            NSApplication.didUnhideNotification,
            NSApplication.didBecomeActiveNotification,
            NSApplication.didResignActiveNotification,
        ] {
            appObservers.append(
                center.addObserver(forName: event, object: nil, queue: .main) { [weak self] _ in
                    MainActor.assumeIsolated { self?.updateVisibility(recoverSpace: true) }
                })
        }
    }

    func close() {
        foldWork?.cancel()
        foldWork = nil
        clearHoverWork?.cancel()
        clearHoverWork = nil
        cursorTimer?.invalidate()
        cursorTimer = nil
        stopWatchingCursor()
        workspaceObservers.forEach(NSWorkspace.shared.notificationCenter.removeObserver)
        workspaceObservers.removeAll()
        appObservers.forEach(NotificationCenter.default.removeObserver)
        appObservers.removeAll()
        cursor.close()
        panel?.orderOut(nil)
        panel?.close()
        panel = nil
        hostingView = nil
        lastVisibleFrame = nil
        lastScreenFrame = nil
        lastScreenID = nil
        visibility.reset()
        isShown = false
    }

    func apply(_ input: NotchInput) {
        let displayChanged = display != input.display
        let fullScreenChanged = showInFullScreen != input.showInFullScreen
        Design.multiplier = CGFloat(input.size)
        cardTrigger = input.cardTrigger
        display = input.display
        showInFullScreen = input.showInFullScreen
        if model.layout != input.layout { model.layout = input.layout }
        NotchCardMetrics.forget(keeping: Set(input.rings.map(\.key)))
        let providers = input.rings.map { ring in
            NotchProvider(
                ring: ring,
                cardSize: CGSize(
                    width: NotchCardMetrics.totalWidth,
                    height: NotchCardMetrics.height(for: ring, layout: input.layout)))
        }
        apply(providers: providers, edge: input.side, recoverSpace: displayChanged || fullScreenChanged)
    }

    private func apply(providers: [NotchProvider], edge: NotchEdge, recoverSpace: Bool) {
        if model.edge != edge { model.edge = edge }
        if let screen = targetScreen { adoptCutout(of: screen) }
        var moved = true
        if let panel, let screen = targetScreen { moved = panelFrame(on: screen, providers: providers) != panel.frame }
        let identities = NotchIdentityState.reconcile(
            previous: model.snapshots.map(\.key), current: providers.map(\.key),
            cardIndex: model.cardIndex, hoveredIndex: hoveredIndex)
        if let index = model.draggingIndex,
            !providers.indices.contains(index) || model.snapshots[index].key != providers[index].key
        {
            reorder = nil
            model.draggingIndex = nil
        }
        model.snapshots = providers
        if model.cardIndex != identities.cardIndex { model.cardIndex = identities.cardIndex }
        hoveredIndex = identities.hoveredIndex
        panel?.setShowsInFullScreen(showInFullScreen)
        invalidateGeometry()
        guard isShown else { return }
        if moved {
            relocate(providers: providers)
        } else {
            updateVisibility(recoverSpace: recoverSpace)
            updateInteractiveRects()
        }
    }

    private var targetScreen: NSScreen? {
        NotchGeometry.preferredScreen(from: NSScreen.screens, displayID: display)
    }

    private func panelFrame(on screen: NSScreen, providers: [NotchProvider]) -> CGRect {
        NotchGeometry.panelFrame(for: screen, panelSize: model.panelSize(for: providers), edge: model.edge)
    }

    private func adoptCutout(of screen: NSScreen) {
        let cutout = model.edge == .top ? screen.cameraCutout.map { CGSize(width: $0.width, height: $0.height) } : nil
        if model.cutout != cutout { model.cutout = cutout }
    }

    func relocate(providers: [NotchProvider]) {
        guard let screen = targetScreen else { return }
        adoptCutout(of: screen)
        let frame = panelFrame(on: screen, providers: providers)
        lastVisibleFrame = screen.visibleFrame
        lastScreenFrame = screen.frame
        lastScreenID = screen.displayIdentifier

        if let panel {
            panel.setFrame(frame, display: true)
        } else {
            let panel = NotchPanel(contentRect: frame)
            panel.setShowsInFullScreen(showInFullScreen)
            let hosting = NotchHostingView(rootView: NotchRootView(model: model))
            panel.contextMenuProvider = { [weak self] in self?.contextMenu() }
            panel.onClick = { [weak self] in self?.handleClick() }
            panel.onReorderBegan = { [weak self] in self?.beginReorder() ?? false }

            let container = NotchContainerView(frame: CGRect(origin: .zero, size: frame.size))
            container.autoresizingMask = [.width, .height]
            hosting.frame = container.bounds
            hosting.autoresizingMask = [.width, .height]
            container.addSubview(hosting)
            panel.contentView = container
            panel.ignoresMouseEvents = true
            self.panel = panel
            self.hostingView = hosting
        }
        invalidateGeometry()
        updateVisibility(on: screen, recoverSpace: true)
        updateInteractiveRects()
    }

    private func updateVisibility(on display: NSScreen? = nil, recoverSpace: Bool = false) {
        guard let panel, let screen = display ?? targetScreen else { return }
        let hide = !showInFullScreen && FullScreen.obscures(screen)
        reconcileVisibility(
            hide: hide,
            recoverSpace: recoverSpace,
            isVisible: { panel.isVisible },
            isOnActiveSpace: { panel.isOnActiveSpace },
            orderOut: { panel.orderOut(nil) },
            orderFront: { panel.orderFrontRegardless() },
            rejoinSpace: { panel.rejoinActiveSpace() },
            startWatching: { self.startWatchingCursor() })
    }

    func reconcileVisibility(
        hide: Bool,
        recoverSpace: Bool = false,
        menuActive: Bool? = nil,
        isVisible: () -> Bool,
        isOnActiveSpace: () -> Bool,
        orderOut: () -> Void,
        orderFront: () -> Void,
        rejoinSpace: () -> Void,
        startWatching: () -> Void
    ) {
        let activeMenu = menuActive ?? (isShowingContextMenu || cursor.trackingMenu)
        switch visibility.transition(
            hide: hide,
            isVisible: isVisible(),
            isOnActiveSpace: isOnActiveSpace(),
            recoverSpace: recoverSpace,
            menuActive: activeMenu)
        {
        case .none:
            return
        case .hide:
            panel?.ignoresMouseEvents = true
            orderOut()
            stopWatchingCursor()
            foldWork?.cancel()
            foldWork = nil
            clearHoverWork?.cancel()
            clearHoverWork = nil
            reorder = nil
            hoveredIndex = nil
            model.draggingIndex = nil
            model.cardIndex = nil
            model.isHoveringSettings = false
            model.isExpanded = model.isPinned
            cursor.leave()
            invalidateGeometry()
        case .show:
            orderFront()
            visibility.recordShowResult(isVisible: isVisible())
            startWatching()
            updateInteractiveRects()
        case .reattachSpace:
            rejoinSpace()
            visibility.recordReattachResult(isOnActiveSpace: isOnActiveSpace())
            startWatching()
            updateInteractiveRects()
        }
    }

    private func stopWatchingCursor() {
        mouseMonitors.forEach(NSEvent.removeMonitor)
        mouseMonitors.removeAll()
    }

    private struct Geometry {
        let placement: NotchPlacement
        let slack: CGFloat
        let notchRect: CGRect
        let liveRect: CGRect
        let cardRect: CGRect?
        let interactiveRects: [CGRect]
        let ringCentres: [CGFloat]
        let cellPitch: CGFloat
    }

    private var cachedGeometry: Geometry?

    private func invalidateGeometry() { cachedGeometry = nil }

    private var geometry: Geometry {
        if let cachedGeometry { return cachedGeometry }
        let built = makeGeometry()
        cachedGeometry = built
        return built
    }

    private func makeGeometry() -> Geometry {
        let placement = NotchPlacement(edge: model.edge, panelSize: panel?.frame.size ?? model.panelSize)
        let slack = model.slack
        let notchRect = placement.rect(
            along: slack, across: 0, length: model.shapeLength, depth: model.notchDepth)

        let side = NotchLayout.orbHotZone
        let orbHandlePoint = model.orbHandlePoint
        let orbCentre = placement.point(along: slack + orbHandlePoint.x, across: orbHandlePoint.y)
        let handleRect = CGRect(
            x: orbCentre.x - side / 2, y: orbCentre.y - side / 2, width: side, height: side)

        let liveRect: CGRect
        if model.isExpanded {
            liveRect = notchRect.union(handleRect)
        } else {
            let length = max(model.restingLength, NotchLayout.pillHotZone)
            liveRect = placement.rect(
                along: slack + (model.shapeLength - length) / 2, across: 0, length: length,
                depth: model.restingHotDepth)
        }

        let card = model.cardIndex.flatMap { cardRect(index: $0, placement: placement, slack: slack) }
        var rects = [liveRect]
        if model.isExpanded, let card { rects.append(card) }
        return Geometry(
            placement: placement,
            slack: slack,
            notchRect: notchRect,
            liveRect: liveRect,
            cardRect: card,
            interactiveRects: rects,
            ringCentres: model.snapshots.indices.map { slack + model.ringCenter(index: $0) },
            cellPitch: NotchLayout.cellPitch(for: model.edge))
    }

    private func cardRect(index: Int, placement: NotchPlacement, slack: CGFloat) -> CGRect? {
        guard model.snapshots.indices.contains(index) else { return nil }
        let size = model.cardSize(of: model.snapshots[index])
        let padding = 2 * NotchCardMetrics.margin
        let across = (model.edge.isVertical ? size.width : size.height) - padding
        let along = (model.edge.isVertical ? size.height : size.width) - padding
        let centre = slack + model.ringCenter(index: index)
        return placement.rect(
            along: centre - along / 2,
            across: model.bodyDepth,
            length: along,
            depth: NotchLayout.cardGap + across)
    }

    private func isOverHandle(_ local: CGPoint) -> Bool {
        let g = geometry
        return model.isOnOrbHandle(
            along: g.placement.along(of: local) - g.slack, across: g.placement.across(of: local))
    }

    var interactiveRects: [CGRect] { geometry.interactiveRects }

    private func updateInteractiveRects(at point: CGPoint? = nil) {
        guard !hiddenForFullScreen else { return }
        let rects = interactiveRects
        if hostingView?.interactiveRects != rects { hostingView?.interactiveRects = rects }
        if let panel {
            let local = point ?? localCursor(in: panel.frame)
            let ignores = reorder == nil && !rects.contains { $0.contains(local) }
            if panel.ignoresMouseEvents != ignores { panel.ignoresMouseEvents = ignores }
        }
    }

    private func startDisplayPoll() {
        let poll = Timer(timeInterval: 0.3, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, let screen = self.targetScreen else { return }
                if self.panel == nil
                    || screen.visibleFrame != self.lastVisibleFrame
                    || screen.frame != self.lastScreenFrame
                    || screen.displayIdentifier != self.lastScreenID
                {
                    self.relocate(providers: self.model.snapshots)
                } else {
                    self.updateVisibility(on: screen)
                }
                if self.panel?.isOnActiveSpace == true { self.cursorMoved() }
            }
        }
        RunLoop.main.add(poll, forMode: .common)
        cursorTimer = poll
    }

    private func startWatchingCursor() {
        guard mouseMonitors.isEmpty else { return }
        watch([.leftMouseDown, .rightMouseDown]) { $0.dismissCardIfClickedOutside() }
        watch([.leftMouseUp]) { $0.endReorder() }
        watch([.mouseMoved, .leftMouseDragged, .flagsChanged]) { $0.cursorMoved() }
    }

    private func watch(_ mask: NSEvent.EventTypeMask, _ action: @escaping @MainActor (NotchWindowController) -> Void) {
        let handler: (NSEvent) -> Void = { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, !self.hiddenForFullScreen, !self.cursor.trackingMenu,
                    self.panel?.isOnActiveSpace == true else { return }
                action(self)
            }
        }
        if let global = NSEvent.addGlobalMonitorForEvents(matching: mask.subtracting(.flagsChanged), handler: handler) {
            mouseMonitors.append(global)
        }
        if let local = NSEvent.addLocalMonitorForEvents(
            matching: mask,
            handler: { event in
                handler(event)
                return event
            })
        {
            mouseMonitors.append(local)
        }
    }

    private func dismissCardIfClickedOutside() {
        guard cardTrigger == .click, model.cardIndex != nil, let panel else { return }
        let local = localCursor(in: panel.frame)
        let g = geometry
        guard !(g.cardRect?.contains(local) ?? false), !g.notchRect.contains(local) else { return }
        setCardIndex(nil, animation: NotchMotion.dismiss)
        updateInteractiveRects()
    }

    private func localCursor(in frame: CGRect) -> CGPoint {
        let mouse = NSEvent.mouseLocation
        return CGPoint(x: mouse.x - frame.minX, y: frame.maxY - mouse.y)
    }

    private func cursorMoved() {
        guard isShown, !hiddenForFullScreen, !cursor.trackingMenu, !isShowingContextMenu, let panel else { return }
        if reorder != nil {
            if NSEvent.pressedMouseButtons & 1 == 0 {
                endReorder()
                return
            }
            cursor.drag()
            return continueReorder()
        }
        let local = localCursor(in: panel.frame)
        if !model.isExpanded && !geometry.liveRect.contains(local) && panel.ignoresMouseEvents { return }
        let onCard = model.isExpanded && (geometry.cardRect?.contains(local) ?? false)
        setExpanded(geometry.liveRect.contains(local) || onCard)

        let g = geometry
        let inNotch = model.isExpanded && g.notchRect.contains(local)
        var target: Int?
        if inNotch {
            target = cellIndex(along: g.placement.along(of: local))
        } else if model.isExpanded, let current = model.cardIndex,
            g.cardRect?.contains(local) ?? false
        {
            target = current
        }

        let overHandle = model.isExpanded && isOverHandle(local)
        if model.isHoveringSettings != overHandle { model.isHoveringSettings = overHandle }
        let overRing = inNotch && target != nil
        cursor.hover(gear: overHandle, ring: overRing, canReorder: model.snapshots.count > 1,
            modifiers: overRing ? NSEvent.modifierFlags : [])

        if let target {
            clearHoverWork?.cancel()
            clearHoverWork = nil
            hoveredIndex = target
            if cardTrigger == .hover { showCard(at: target) }
        } else if hoveredIndex != nil, clearHoverWork == nil {
            let work = DispatchWorkItem { [weak self] in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.clearHoverWork = nil
                    self.hoveredIndex = nil
                    if self.cardTrigger == .hover {
                        self.setCardIndex(nil, animation: NotchMotion.dismiss)
                    }
                }
            }
            clearHoverWork = work
            DispatchQueue.main.asyncAfter(deadline: .now() + hoverGrace, execute: work)
        }

        updateInteractiveRects(at: local)
    }

    private func animate(_ animation: Animation, _ body: () -> Void) {
        withAnimation(NotchMotion.respectingReduceMotion(animation, NotchMotion.systemReducesMotion), body)
    }

    private func setCardIndex(_ index: Int?, animation: Animation) {
        guard model.cardIndex != index else { return }
        animate(animation) { model.cardIndex = index }
        invalidateGeometry()
    }

    private func setExpanded(_ wanted: Bool) {
        if wanted {
            foldWork?.cancel()
            foldWork = nil
            guard !model.isExpanded else { return }
            animate(NotchMotion.unfold) { model.isExpanded = true }
            invalidateGeometry()
            return
        }

        guard model.isExpanded, !model.isPinned, !isShowingContextMenu, foldWork == nil else { return }
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.foldWork = nil
                guard !self.model.isPinned, !self.isShowingContextMenu else { return }
                self.clearHoverWork?.cancel()
                self.clearHoverWork = nil
                self.hoveredIndex = nil
                self.animate(NotchMotion.unfold) {
                    self.model.isExpanded = false
                    self.model.cardIndex = nil
                }
                self.invalidateGeometry()
                self.cursor.leave()
                self.updateInteractiveRects()
            }
        }
        foldWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + foldGrace, execute: work)
    }

    private var isShowingContextMenu: Bool { panel?.isShowingContextMenu ?? false }

    private var reorder: (index: Int, grab: CGFloat)?

    private func beginReorder() -> Bool {
        guard model.isExpanded, model.snapshots.count > 1, let panel else { return false }
        let g = geometry
        let local = localCursor(in: panel.frame)
        guard !isOverHandle(local), g.notchRect.contains(local), let index = cellIndex(along: g.placement.along(of: local))
        else { return false }

        setCardIndex(nil, animation: NotchMotion.dismiss)
        hoveredIndex = nil
        reorder = (index, g.placement.along(of: local) - g.ringCentres[index])
        cursor.drag()
        model.draggingIndex = index
        model.dragAlong = model.ringCenter(index: index)
        updateInteractiveRects()
        return true
    }

    private func continueReorder() {
        guard let picked = reorder, let panel else { return }
        let g = geometry
        guard g.ringCentres.indices.contains(picked.index), let first = g.ringCentres.first,
            let last = g.ringCentres.last
        else { return endReorder() }
        let along = min(max(g.placement.along(of: localCursor(in: panel.frame)) - picked.grab, first), last)
        if let slot = g.ringCentres.firstIndex(where: { abs(along - $0) <= g.cellPitch / 2 }),
            slot != picked.index
        {
            var list = model.snapshots
            list.insert(list.remove(at: picked.index), at: slot)
            reorder = (slot, picked.grab)
            animate(NotchMotion.glide) {
                model.snapshots = list
                model.draggingIndex = slot
            }
            send(NotchMessage.order(list.map(\.key)))
            invalidateGeometry()
        }
        let offset = along - g.slack
        if model.dragAlong != offset { model.dragAlong = offset }
    }

    private func endReorder() {
        guard let picked = reorder else { return }
        reorder = nil
        withAnimation(
            NotchMotion.respectingReduceMotion(NotchMotion.glide, NotchMotion.systemReducesMotion),
            completionCriteria: .logicallyComplete
        ) {
            model.dragAlong = model.ringCenter(index: picked.index)
        } completion: { [weak self] in
            guard let self, self.reorder == nil else { return }
            self.model.draggingIndex = nil
        }
        cursorMoved()
    }

    func handleClick(at point: CGPoint? = nil) {
        endReorder()
        guard model.isExpanded else {
            setExpanded(true)
            updateInteractiveRects(at: point)
            return
        }
        guard let local = point ?? panel.map({ localCursor(in: $0.frame) }) else { return }
        if isOverHandle(local) {
            send(NotchMessage.settings)
            return
        }
        if geometry.cardRect?.contains(local) ?? false { return }
        let g = geometry
        if cardTrigger == .click, g.notchRect.contains(local),
            let index = cellIndex(along: g.placement.along(of: local))
        {
            if model.cardIndex == index {
                setCardIndex(nil, animation: NotchMotion.dismiss)
            } else {
                showCard(at: index)
            }
            updateInteractiveRects(at: local)
        }
    }

    private func showCard(at index: Int) {
        guard model.cardIndex != index else { return }
        let appearing = model.cardIndex == nil
        animate(appearing ? NotchMotion.cardOpen : NotchMotion.glide) {
            if appearing { model.cardShowing += 1 }
            model.cardIndex = index
        }
        invalidateGeometry()
    }

    func togglePinned() {
        model.isPinned.toggle()
        if model.isPinned {
            foldWork?.cancel()
            foldWork = nil
            animate(NotchMotion.unfold) { model.isExpanded = true }
            invalidateGeometry()
        }
        updateInteractiveRects()
    }

    private func cellIndex(along: CGFloat) -> Int? {
        let g = geometry
        return g.ringCentres.firstIndex { abs(along - $0) <= g.cellPitch / 2 }
    }

    func contextMenu() -> NSMenu {
        let menu = NSMenu()
        menu.delegate = cursor
        menu.autoenablesItems = false

        let keepOpen = NSMenuItem(
            title: "Keep open", action: #selector(NotchMenuActions.togglePinned(_:)),
            keyEquivalent: "")
        keepOpen.target = menuActions
        keepOpen.state = model.isPinned ? .on : .off
        keepOpen.isEnabled = true
        menu.addItem(keepOpen)
        menu.addItem(.separator())

        let settings = NSMenuItem(
            title: "Settings…", action: #selector(NotchMenuActions.openSettings(_:)),
            keyEquivalent: ",")
        settings.target = menuActions
        settings.isEnabled = true
        menu.addItem(settings)
        menu.addItem(.separator())

        let quit = NSMenuItem(
            title: "Quit Minicode Widget", action: #selector(NotchMenuActions.quit(_:)),
            keyEquivalent: "q")
        quit.target = menuActions
        quit.isEnabled = true
        menu.addItem(quit)
        return menu
    }

    private lazy var menuActions = NotchMenuActions(
        togglePinned: { [weak self] in self?.togglePinned() },
        openSettings: { [weak self] in self?.send(NotchMessage.settings) },
        quit: { [weak self] in self?.send(NotchMessage.quit) })
}
