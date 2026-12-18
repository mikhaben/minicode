use gpui::{
    AnyElement, App, Bounds, ContentMask, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Style, Styled, Window, canvas, point,
};

pub fn scroll_edges(offset: Pixels, max: Pixels) -> (bool, bool) {
    let scrolled = -offset;
    (scrolled > gpui::px(0.), scrolled < max - gpui::px(1.))
}

pub fn edge_fade(begin: bool, top: Pixels, bottom: Pixels) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| fade(window, bounds, begin, top, bottom),
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub fn ramp_top(progress: f32, height: Pixels) -> Pixels {
    height * (1. - 2. * progress.clamp(0., 1.))
}

pub struct BottomUp {
    child: Option<AnyElement>,
    progress: f32,
}

pub fn bottom_up(child: impl IntoElement, progress: f32) -> BottomUp {
    BottomUp {
        child: Some(child.into_any_element()),
        progress,
    }
}

impl IntoElement for BottomUp {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for BottomUp {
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
        let child = self.child.as_mut().expect("a mask holds its child");
        let child_layout = child.request_layout(window, cx);
        let mut style = Style::default();
        style.min_size.width = gpui::px(0.).into();
        (window.request_layout(style, [child_layout], cx), ())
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
        if let Some(child) = &mut self.child {
            child.prepaint(window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(child) = &mut self.child else {
            return;
        };
        if self.progress >= 1. {
            child.paint(window, cx);
            return;
        }
        let ramp = bounds.size.height;
        let top = bounds.top() + ramp_top(self.progress, ramp);
        let faded = Bounds::from_corners(point(bounds.left(), top), bounds.bottom_right());
        let shown = Bounds::from_corners(
            point(bounds.left(), top.max(bounds.top())),
            bounds.bottom_right(),
        );
        fade(window, faded, true, ramp, gpui::px(0.));
        window.with_content_mask(Some(ContentMask { bounds: shown }), |window| {
            child.paint(window, cx)
        });
        fade(window, faded, false, ramp, gpui::px(0.));
    }
}

#[cfg(target_os = "macos")]
fn fade(window: &mut Window, bounds: Bounds<Pixels>, begin: bool, top: Pixels, bottom: Pixels) {
    let marker = gpui_apple::metal_renderer::edge_fade_marker(
        begin,
        f32::from(top) * window.scale_factor(),
        f32::from(bottom) * window.scale_factor(),
    );
    window.paint_layer(bounds, |window| {
        window.paint_quad(gpui::fill(bounds, gpui::black()).border_color(marker));
    });
}

#[cfg(not(target_os = "macos"))]
fn fade(_: &mut Window, _: Bounds<Pixels>, _: bool, _: Pixels, _: Pixels) {}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::{ramp_top, scroll_edges};

    #[test]
    fn a_list_fades_only_the_edges_that_hide_rows_as_reacts_scroll_mask_does() {
        assert_eq!(
            scroll_edges(px(0.), px(0.)),
            (false, false),
            "nothing to scroll"
        );
        assert_eq!(
            scroll_edges(px(0.), px(40.)),
            (false, true),
            "rows wait below"
        );
        assert_eq!(
            scroll_edges(px(-20.), px(40.)),
            (true, true),
            "rows on both sides"
        );
        assert_eq!(
            scroll_edges(px(-39.5), px(40.)),
            (true, false),
            "within a pixel of the end counts as the end"
        );
    }

    #[test]
    fn the_ramp_climbs_from_below_the_row_to_above_it_as_reacts_mask_slides() {
        let row = px(28.);
        assert_eq!(ramp_top(0., row), row, "nothing shows at the start");
        assert_eq!(
            ramp_top(0.5, row),
            px(0.),
            "half-way the ramp spans the row"
        );
        assert_eq!(
            ramp_top(1., row),
            -row,
            "at the end the ramp sits above the row"
        );
    }
}
