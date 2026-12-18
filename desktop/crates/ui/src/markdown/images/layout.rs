use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Size, Style, Window, px, relative, size,
};
use minicode_markdown::InlineImage;

use super::dimensions::{Dimension, Metrics};

pub(super) struct SizedImage {
    child: AnyElement,
    natural: Size<Pixels>,
    width: Option<Dimension>,
    height: Option<Dimension>,
    font_size: Pixels,
}

pub(super) fn sized(
    child: impl IntoElement,
    natural: Size<Pixels>,
    spec: &InlineImage,
    font_size: Pixels,
) -> SizedImage {
    SizedImage {
        child: child.into_any_element(),
        natural,
        width: spec.width.as_deref().and_then(Dimension::parse),
        height: spec.height.as_deref().and_then(Dimension::parse),
        font_size,
    }
}

impl IntoElement for SizedImage {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for SizedImage {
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
        _: &mut App,
    ) -> (LayoutId, ()) {
        let font = window
            .text_system()
            .resolve_font(&window.text_style().font());
        let text = window.text_system();
        let metrics = Metrics {
            em: self.font_size.into(),
            rem: window.rem_size().into(),
            ex: text.x_height(font, self.font_size).into(),
            cap: text.cap_height(font, self.font_size).into(),
            ch: text
                .advance(font, self.font_size, '0')
                .map(|size| size.width)
                .unwrap_or(self.font_size * 0.5)
                .into(),
            ic: text
                .advance(font, self.font_size, '水')
                .map(|size| size.width)
                .unwrap_or(self.font_size)
                .into(),
            lh: window
                .text_style()
                .line_height_in_pixels(window.rem_size())
                .into(),
            rlh: f32::from(window.rem_size()) * crate::type_scale::ROOT_LEADING,
            viewport: [
                window.viewport_size().width.into(),
                window.viewport_size().height.into(),
            ],
        };
        let (natural, width, height) = (self.natural, self.width.clone(), self.height.clone());
        let mut style = Style::default();
        style.min_size.width = px(0.).into();
        style.max_size.width = relative(1.).into();
        let layout = window.request_measured_layout(style, move |known, available, _, _| {
            let reference = match available.width {
                AvailableSpace::Definite(width) => Some(f32::from(width)),
                _ => None,
            };
            let height = height
                .as_ref()
                .and_then(|height| height.resolve(metrics, None, natural.height.into()));
            let requested = width
                .as_ref()
                .and_then(|width| width.resolve(metrics, reference, natural.width.into()))
                .unwrap_or_else(|| {
                    height
                        .filter(|_| natural.height > px(0.))
                        .map_or(f32::from(natural.width), |height| {
                            height * (natural.width / natural.height)
                        })
                });
            let width = known.width.unwrap_or_else(|| {
                px(reference.map_or(requested, |reference| requested.min(reference)))
            });
            let height = known.height.unwrap_or_else(|| {
                px(height.unwrap_or_else(|| {
                    if natural.width > px(0.) {
                        f32::from(width) * (natural.height / natural.width)
                    } else {
                        0.
                    }
                }))
            });
            size(width, height)
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.layout_as_root(
            size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::Definite(bounds.size.height),
            ),
            window,
            cx,
        );
        self.child.prepaint_at(bounds.origin, window, cx);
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
        self.child.paint(window, cx);
    }
}
