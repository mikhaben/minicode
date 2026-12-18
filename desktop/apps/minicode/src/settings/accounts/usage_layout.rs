use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Style, Window, px, size,
};

pub(super) struct UsageLayout {
    paired: AnyElement,
    stacked: AnyElement,
}

impl UsageLayout {
    pub(super) fn new(paired: impl IntoElement, stacked: impl IntoElement) -> Self {
        Self {
            paired: paired.into_any_element(),
            stacked: stacked.into_any_element(),
        }
    }
}

impl IntoElement for UsageLayout {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for UsageLayout {
    type RequestLayoutState = ();
    type PrepaintState = bool;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let paired = self.paired.request_layout(window, cx);
        let mut style = Style {
            flex_grow: 1.,
            flex_shrink: 0.,
            ..Style::default()
        };
        style.min_size.width = px(0.).into();
        (window.request_layout(style, [paired], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let stacked = self.stacked.layout_as_root(
            size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::MinContent,
            ),
            window,
            cx,
        );
        let fits = stacked.height <= bounds.size.height;
        if fits {
            self.stacked.prepaint_at(bounds.origin, window, cx);
        } else {
            self.paired.prepaint(window, cx);
        }
        fits
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        stacked: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if *stacked {
            self.stacked.paint(window, cx);
        } else {
            self.paired.paint(window, cx);
        }
    }
}
