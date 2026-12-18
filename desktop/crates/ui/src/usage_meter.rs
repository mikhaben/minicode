use std::f32::consts::{FRAC_PI_2, TAU};

use crate::a11y::Named;
use gpui::{
    App, Bounds, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, PathBuilder,
    Pixels, RenderOnce, Role, SharedString, Styled, Window, canvas, div, fill, point, px, relative,
    size,
};
use minicode_app_client::rules::accounts::UsageTone;
use minicode_theme::{MiniTokens, Theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeterTone {
    Normal,
    Warm,
    Hot,
    Working,
}

impl From<UsageTone> for MeterTone {
    fn from(tone: UsageTone) -> Self {
        match tone {
            UsageTone::Normal => MeterTone::Normal,
            UsageTone::Warning => MeterTone::Warm,
            UsageTone::Danger => MeterTone::Hot,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeterLook {
    pub bar_height: Pixels,
    pub track: Hsla,
    pub normal: Hsla,
    pub warm: Hsla,
    pub hot: Hsla,
    pub working: Hsla,
    pub ring_size: Pixels,
    pub ring_stroke: Pixels,
    pub ring_track: Option<Hsla>,
    pub ring_track_opacity: f32,
}

impl MeterLook {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            bar_height: px(6.),
            track: theme.fill_control,
            normal: theme.text_tertiary,
            warm: theme.needs,
            hot: theme.failed,
            working: theme.working,
            ring_size: px(14.),
            ring_stroke: px(2.),
            ring_track: None,
            ring_track_opacity: 0.25,
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            bar_height: px(10.),
            track: tokens.chart2,
            normal: tokens.chart,
            warm: tokens.ask,
            hot: tokens.attn,
            working: tokens.accent,
            ring_size: px(22.),
            ring_stroke: px(3.),
            ring_track: Some(tokens.line2),
            ring_track_opacity: 0.25,
        }
    }

    pub fn tone(&self, tone: MeterTone) -> Hsla {
        match tone {
            MeterTone::Normal => self.normal,
            MeterTone::Warm => self.warm,
            MeterTone::Hot => self.hot,
            MeterTone::Working => self.working,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Bar,
    Ring,
}

#[derive(IntoElement)]
pub struct UsageMeter {
    shape: Shape,
    fraction: f32,
    tone: MeterTone,
    look: MeterLook,
    label: Option<SharedString>,
}

impl UsageMeter {
    pub fn bar(fraction: f32, tone: MeterTone, look: MeterLook) -> Self {
        Self::new(Shape::Bar, fraction, tone, look)
    }

    pub fn ring(fraction: f32, tone: MeterTone, look: MeterLook) -> Self {
        Self::new(Shape::Ring, fraction, tone, look)
    }

    fn new(shape: Shape, fraction: f32, tone: MeterTone, look: MeterLook) -> Self {
        Self {
            shape,
            fraction: if fraction.is_finite() {
                fraction.clamp(0., 1.)
            } else {
                0.
            },
            tone,
            look,
            label: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn fraction(&self) -> f32 {
        self.fraction
    }
}

fn paint_ring(
    bounds: Bounds<Pixels>,
    amount: f32,
    stroke: Pixels,
    color: Hsla,
    window: &mut Window,
) {
    if amount <= 0. {
        return;
    }
    let center = bounds.center();
    let radius = (bounds.size.width - stroke) / 2.;
    let mut path = PathBuilder::stroke(stroke);
    let steps = (amount * 100.).ceil() as usize;
    for step in 0..=steps {
        let angle = (step as f32 / steps as f32 * amount) * TAU - FRAC_PI_2;
        let at = center + point(radius * angle.cos(), radius * angle.sin());
        if step == 0 {
            path.move_to(at);
        } else {
            path.line_to(at);
        }
    }
    if amount >= 1. {
        path.close();
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
    if amount < 1. {
        let cap = stroke / 2.;
        for angle in [-FRAC_PI_2, amount * TAU - FRAC_PI_2] {
            let at = center + point(radius * angle.cos() - cap, radius * angle.sin() - cap);
            window.paint_quad(fill(Bounds::new(at, size(stroke, stroke)), color).corner_radii(cap));
        }
    }
}

fn shaped<E: Styled + ParentElement>(
    meter: E,
    shape: Shape,
    fraction: f32,
    tone: Hsla,
    look: MeterLook,
) -> E {
    match shape {
        Shape::Bar => meter
            .h(look.bar_height)
            .w_full()
            .overflow_hidden()
            .rounded_full()
            .bg(look.track)
            .child(div().h_full().w(relative(fraction)).rounded_full().bg(tone)),
        Shape::Ring => {
            let track = look
                .ring_track
                .unwrap_or_else(|| tone.opacity(look.ring_track_opacity));
            let stroke = look.ring_stroke;
            meter.size(look.ring_size).flex_none().child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        paint_ring(bounds, 1., stroke, track, window);
                        paint_ring(bounds, fraction, stroke, tone, window);
                    },
                )
                .size_full(),
            )
        }
    }
}

impl RenderOnce for UsageMeter {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let tone = self.look.tone(self.tone);
        match self.label {
            Some(label) => shaped(
                div()
                    .id(ElementId::Name(label.clone()))
                    .debug_selector(|| label.to_string())
                    .named(
                        match self.shape {
                            Shape::Bar => Role::ProgressIndicator,
                            Shape::Ring => Role::Image,
                        },
                        label,
                    ),
                self.shape,
                self.fraction,
                tone,
                self.look,
            )
            .into_any_element(),
            None => shaped(div(), self.shape, self.fraction, tone, self.look).into_any_element(),
        }
    }
}
