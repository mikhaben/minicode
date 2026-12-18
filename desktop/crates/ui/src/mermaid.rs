use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use gpui::{
    AnyElement, ElementId, IntoElement, ParentElement, Styled, SvgRenderer, div, prelude::*, px,
};
use minicode_markdown::{DiagramLook, mermaid_svg};
use minicode_theme::{Theme, VISUAL_HUES, VisualInk, svg_color};

use crate::markdown::CodeLook;
use crate::photos::Decoded;
use crate::raster_cache::{Budget, Raster, RasterCache};

pub const DIAGRAMS_KEPT: usize = 16;
const DIAGRAM_CACHE_BYTES: usize = 32 * 1024 * 1024;
const DIAGRAM_MARGIN_Y: f32 = 6.;
const WARMING_PLACEHOLDER_HEIGHT: f32 = 120.;

pub fn diagram_look(theme: &Theme) -> DiagramLook {
    let ink = VisualInk::of(theme);
    DiagramLook {
        font: crate::font::SVG_SANS.to_owned(),
        text: svg_color(ink.text),
        muted: svg_color(ink.text_tertiary),
        surface: svg_color(ink.bg),
        outline: svg_color(ink.outline),
        line: svg_color(ink.edge),
        lifeline: svg_color(ink.lifeline),
        group: svg_color(ink.frame),
        group_line: svg_color(ink.frame_ring),
        note: svg_color(ink.warn_tint),
        note_line: svg_color(ink.warn_line),
        activation: svg_color(ink.track),
        series: VISUAL_HUES.map(|hue| svg_color(ink.hue(hue))),
    }
}

#[derive(Clone)]
pub struct Diagram {
    raster: Option<Raster>,
}

impl Diagram {
    fn warming() -> Self {
        Self { raster: None }
    }

    pub fn size(&self) -> (f32, f32) {
        self.raster
            .as_ref()
            .map_or((0., WARMING_PLACEHOLDER_HEIGHT), Raster::size)
    }

    #[cfg(test)]
    pub(crate) fn image_id(&self) -> gpui::ImageId {
        self.raster.as_ref().expect("rasterized diagram").image().id
    }
}

#[derive(Default)]
pub struct Diagrams(RasterCache);

fn rasterize(code: &str, look: &DiagramLook, svg: &SvgRenderer, scale: f32) -> Option<Decoded> {
    let page = mermaid_svg(code, look).ok()?;
    crate::photos::drawn_svg(page.as_bytes(), svg, None, scale).ok()
}

impl Diagrams {
    pub fn get(
        &mut self,
        code: &str,
        look: &DiagramLook,
        svg: &SvgRenderer,
        scale: f32,
    ) -> Option<Diagram> {
        if svg.is_warming_fonts() {
            return None;
        }
        let mut hasher = DefaultHasher::new();
        code.hash(&mut hasher);
        look.hash(&mut hasher);
        scale.to_bits().hash(&mut hasher);
        let budget = Budget {
            name: "diagram_cache",
            entries: DIAGRAMS_KEPT,
            bytes: DIAGRAM_CACHE_BYTES,
        };
        self.0
            .get(hasher.finish(), budget, || {
                rasterize(code, look, svg, scale)
            })
            .map(|raster| Diagram {
                raster: Some(raster),
            })
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub fn diagram_frame(id: ElementId, diagram: Diagram) -> AnyElement {
    let Some(raster) = diagram.raster else {
        return div()
            .id(id)
            .debug_selector(|| "markdown-mermaid-warming".into())
            .w_full()
            .h(px(WARMING_PLACEHOLDER_HEIGHT))
            .py(px(DIAGRAM_MARGIN_Y))
            .into_any_element();
    };
    let (width, height) = raster.size();
    let image = crate::photos::decoded_img(raster.image().clone())
        .w(px(width))
        .h(px(height));
    div()
        .id(id)
        .debug_selector(|| "markdown-mermaid".into())
        .w_full()
        .overflow_x_scroll()
        .flex()
        .py(px(DIAGRAM_MARGIN_Y))
        .child(
            div()
                .flex_none()
                .mx_auto()
                .child(raster.retain_in_frame(image)),
        )
        .into_any_element()
}

pub struct Drawing {
    theme: Option<Theme>,
    svg: SvgRenderer,
}

impl Drawing {
    pub fn of(cx: &gpui::App) -> Drawing {
        Drawing {
            theme: cx.try_global::<Theme>().copied(),
            svg: cx.svg_renderer(),
        }
    }
}

pub fn diagram_of(
    look: &CodeLook,
    closed: bool,
    language: Option<&str>,
    code: &str,
    (drawing, scale): (&Drawing, f32),
    diagrams: &mut Diagrams,
) -> Option<Diagram> {
    let fence = minicode_markdown::CodeFence::parse(language, "");
    let theme = drawing.theme.as_ref()?;
    if !(look.diagrams && closed && minicode_markdown::is_mermaid(&fence.language)) {
        return None;
    }
    if drawing.svg.is_warming_fonts() {
        return Some(Diagram::warming());
    }
    diagrams.get(code, &diagram_look(theme), &drawing.svg, scale)
}

pub fn shown_fence(
    look: &CodeLook,
    fence: minicode_markdown::CodeFence,
) -> minicode_markdown::CodeFence {
    if look.diagrams {
        minicode_markdown::diagram_code_fence(fence)
    } else {
        fence
    }
}
