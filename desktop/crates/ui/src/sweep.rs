use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, ContentMask, Element, ElementId, GlobalElementId, Hsla, InspectorElementId,
    IntoElement, LayoutId, Pixels, SharedString, StyledText, Window, WrappedLineLayout, point, px,
};

use minicode_theme::GLINT_MIX_TARGET;

use crate::markdown::mix;
use crate::motion::{self, CubicBezier, Rate, Still};
use crate::orb::layer::{ShimmerSlot, place_shimmer};

pub const WAVE_AT_REST: f32 = 1.25;
pub const SHEEN_AT_REST: f32 = 1.;
const SHEEN_HALF_WIDTH: f32 = 0.4;
const GLINT_HALF_WIDTH: f32 = 0.3;
const GLINT_FROM: f32 = -0.5;
const GLINT_TRAVEL: f32 = 2.;
const GLINT_INK: f32 = 0.25;
const SHIMMER: Duration = Duration::from_millis(3400);
const SHIMMER_PASS: f32 = 0.52;
const SHIMMER_EASE: CubicBezier = CubicBezier::new(0.4, 0., 0.3, 1.);

pub fn shimmer_center(phase: f32) -> f32 {
    -0.205 + 1.41 * SHIMMER_EASE.at(phase / SHIMMER_PASS)
}

pub(crate) fn shimmer_band(spread: Pixels, cx: &mut App) -> Band {
    Band::Wave {
        center: shimmer_center(motion::phase(SHIMMER, cx)),
        spread,
    }
}

pub fn shimmer(text: impl Into<SharedString>, base: Hsla, high: Hsla, reduced: Hsla) -> Sweep {
    let text = text.into();
    let spread = px(text.chars().count() as f32 * 0.9);
    let mut sweep = sweep(
        text,
        base,
        high,
        Band::Wave {
            center: WAVE_AT_REST,
            spread,
        },
    );
    sweep.reduced = Some(reduced);
    sweep
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Band {
    Wave { center: f32, spread: Pixels },
    Sheen { peak: f32 },
    Glint { center: f32 },
}

impl Band {
    pub fn wave(phase: f32, spread: Pixels) -> Band {
        Band::Wave {
            center: -0.25 + 1.5 * phase,
            spread,
        }
    }

    pub fn sheen(phase: f32) -> Band {
        Band::Sheen { peak: 2. * phase }
    }

    pub fn glint(progress: f32) -> Band {
        Band::Glint {
            center: GLINT_FROM + GLINT_TRAVEL * progress,
        }
    }

    pub fn weight(self, x: f32, width: f32) -> f32 {
        let (center, half) = match self {
            Band::Wave { center, spread } => (center * width, f32::from(spread)),
            Band::Sheen { peak } => (peak * width, SHEEN_HALF_WIDTH * width),
            Band::Glint { center } => (center * width, GLINT_HALF_WIDTH * width),
        };
        if half <= 0. {
            return 0.;
        }
        (1. - (x - center).abs() / half).max(0.)
    }
}

pub fn band_basis(text_width: f32, bounds_width: f32) -> f32 {
    text_width.min(bounds_width).max(1.)
}

pub fn glint_high(ink: Hsla) -> Hsla {
    mix(ink, GLINT_INK, GLINT_MIX_TARGET.into())
}

pub fn sweep(text: impl Into<SharedString>, base: Hsla, high: Hsla, band: Band) -> Sweep {
    Sweep {
        text: StyledText::new(text.into()),
        base,
        high,
        band,
        reduced: None,
    }
}

pub struct Sweep {
    text: StyledText,
    base: Hsla,
    high: Hsla,
    band: Band,
    reduced: Option<Hsla>,
}

pub struct SweepPaint {
    slot: Option<ShimmerSlot>,
    frame: Option<ShimmerPaint>,
}

pub(crate) struct ShimmerPaint {
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) mask: ContentMask<Pixels>,
    pub(crate) spread: Pixels,
    lines: Vec<Arc<WrappedLineLayout>>,
    line_height: Pixels,
    width: f32,
    base: Hsla,
    high: Hsla,
}

impl ShimmerPaint {
    pub(crate) fn paint(&self, band: Band, window: &mut Window) {
        window.paint_layer(self.bounds, |window| {
            window.with_content_mask(Some(self.mask), |window| {
                for wrapped in &self.lines {
                    let line = &wrapped.unwrapped_layout;
                    let baseline =
                        (self.line_height - line.ascent - line.descent) / 2. + line.ascent;
                    for run in &line.runs {
                        for glyph in &run.glyphs {
                            let centre = f32::from(glyph.position.x + line.font_size * 0.25);
                            let color = mix(self.high, band.weight(centre, self.width), self.base);
                            let origin = self.bounds.origin
                                + point(glyph.position.x, baseline + glyph.position.y);
                            let _painted = if glyph.is_emoji {
                                window.paint_emoji(origin, run.font_id, glyph.id, line.font_size)
                            } else {
                                window.paint_glyph(
                                    origin,
                                    run.font_id,
                                    glyph.id,
                                    line.font_size,
                                    color,
                                )
                            };
                        }
                    }
                }
            });
        });
    }
}

impl IntoElement for Sweep {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Sweep {
    type RequestLayoutState = ();
    type PrepaintState = SweepPaint;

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
        self.text.request_layout(None, None, window, cx)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.text.prepaint(None, None, bounds, state, window, cx);
        let layout = self.text.layout();
        let lines = layout.line_layouts();
        let text_width = lines
            .iter()
            .map(|line| f32::from(line.unwrapped_layout.width))
            .fold(0., f32::max);
        let mut frame = ShimmerPaint {
            bounds,
            mask: ContentMask {
                bounds: window.content_mask().bounds.intersect(&bounds),
            },
            spread: match self.band {
                Band::Wave { spread, .. } => spread,
                _ => px(0.),
            },
            lines: lines.into_iter().collect(),
            line_height: layout.line_height(),
            width: band_basis(text_width, f32::from(bounds.size.width)),
            base: self.base,
            high: self.high,
        };
        if let Some(reduced) = self.reduced {
            match motion::still(cx) {
                Some(Still::Reduced) => {
                    frame.base = reduced;
                    frame.high = reduced;
                }
                Some(Still::Capture) => {}
                None => {
                    match place_shimmer(frame) {
                        Ok(slot) => {
                            return SweepPaint {
                                slot: Some(slot),
                                frame: None,
                            };
                        }
                        Err(unhosted) => frame = unhosted,
                    }
                    let _ = motion::request(Rate::Smooth, window, cx);
                }
            }
        }
        SweepPaint {
            slot: None,
            frame: Some(frame),
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        painted: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(slot) = &painted.slot {
            slot.opacity(window.element_opacity());
        }
        if let Some(frame) = &painted.frame {
            let band = if self.reduced.is_some() && motion::still(cx).is_none() {
                shimmer_band(frame.spread, cx)
            } else {
                self.band
            };
            frame.paint(band, window);
        }
    }
}
