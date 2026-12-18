use gpui::{
    App, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, SharedString, Styled, Window, div, prelude::FluentBuilder, px,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};

use crate::icon::{Glyph, Icon};
use crate::theme::theme;
use crate::type_scale::{PX_10_5, TextStep, TypeScaled};

const HEIGHT: Pixels = px(18.);
const PADDING_X: Pixels = px(6.);
const GAP: Pixels = px(4.);
const DOT: Pixels = px(6.);
const ICON: Pixels = px(12.);
const TEXT: TextStep = PX_10_5;
const PULSE_PERIOD: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BadgeTone {
    #[default]
    Neutral,
    Ok,
    Warn,
    Bad,
    Accent,
    Park,
}

impl BadgeTone {
    pub fn fill(self, theme: &Theme) -> Hsla {
        match self {
            BadgeTone::Neutral => theme.fill_hover,
            BadgeTone::Ok => theme.done.opacity(0.12),
            BadgeTone::Warn => theme.needs_tint,
            BadgeTone::Bad => theme.failed_soft,
            BadgeTone::Accent => theme.working.opacity(0.14),
            BadgeTone::Park => theme.command.opacity(0.13),
        }
    }

    pub fn ink(self, theme: &Theme) -> Hsla {
        match self {
            BadgeTone::Neutral => theme.text_secondary,
            BadgeTone::Ok => theme.done,
            BadgeTone::Warn => theme.needs,
            BadgeTone::Bad => theme.failed,
            BadgeTone::Accent => theme.working,
            BadgeTone::Park => theme.command,
        }
    }

    pub fn dot(self, theme: &Theme) -> Hsla {
        match self {
            BadgeTone::Neutral => theme.text_faint,
            tone => tone.ink(theme),
        }
    }
}

#[derive(IntoElement)]
pub struct Badge {
    id: ElementId,
    label: SharedString,
    tone: BadgeTone,
    dot: bool,
    pulse: bool,
    icon: Option<Glyph>,
}

impl Badge {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            tone: BadgeTone::Neutral,
            dot: false,
            pulse: false,
            icon: None,
        }
    }

    pub fn tone(mut self, tone: BadgeTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn dot(mut self, dot: bool) -> Self {
        self.dot = dot;
        self
    }

    pub fn pulse(mut self, pulse: bool) -> Self {
        self.pulse = pulse;
        self
    }

    pub fn icon(mut self, glyph: impl Into<Glyph>) -> Self {
        self.icon = Some(glyph.into());
        self
    }
}

impl RenderOnce for Badge {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *theme(cx);
        let ink = self.tone.ink(&theme);
        let dot_ink = self.tone.dot(&theme);
        let selector = self.id.to_string();
        let dot = self.dot.then(|| {
            let dot = move |opacity: f32| {
                div()
                    .flex_none()
                    .size(DOT)
                    .rounded_full()
                    .bg(dot_ink)
                    .opacity(opacity)
            };
            if self.pulse {
                crate::motion::looping(
                    ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "pulse".into()),
                    PULSE_PERIOD,
                    crate::motion::Rate::Half,
                    move |pose| {
                        dot(match pose {
                            crate::motion::Pose::Moving(phase) => {
                                1. - 0.5 * (1. - (phase * std::f32::consts::TAU).cos()) / 2.
                            }
                            crate::motion::Pose::Still(_) => 1.,
                        })
                    },
                )
                .into_any_element()
            } else {
                dot(1.).into_any_element()
            }
        });
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .items_center()
            .gap(GAP)
            .h(HEIGHT)
            .px(PADDING_X)
            .rounded(RADIUS_DESKTOP.xs)
            .whitespace_nowrap()
            .bg(self.tone.fill(&theme))
            .text_step(TEXT)
            .line_height(TEXT.px())
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink)
            .children(dot)
            .when_some(self.icon, |badge, glyph| {
                badge.child(Icon::new(glyph, ICON, ink))
            })
            .child(self.label)
    }
}
