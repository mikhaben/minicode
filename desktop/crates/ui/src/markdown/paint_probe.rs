use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, TextLayout, Window,
};

pub(super) fn code(
    child: AnyElement,
    layout: TextLayout,
    focus_start: Option<usize>,
) -> AnyElement {
    Code {
        child,
        layout,
        focus_start,
    }
    .into_any_element()
}

struct Code {
    child: AnyElement,
    layout: TextLayout,
    focus_start: Option<usize>,
}

impl IntoElement for Code {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Code {
    type RequestLayoutState = ();
    type PrepaintState = ();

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
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let bounds = self.layout.bounds();
        gpui::frame_stats::record_draw_region("markdown-code", bounds);
        if let Some(position) = self
            .focus_start
            .and_then(|start| self.layout.position_for_index(start))
        {
            let mut active = bounds;
            active.origin.y = position.y;
            active.size.height = bounds.bottom() - position.y;
            gpui::frame_stats::record_draw_region("markdown-code-focus", active);
        }
        self.child.paint(window, cx);
    }
}
