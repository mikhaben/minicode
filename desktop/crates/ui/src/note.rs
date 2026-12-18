use gpui::{
    AnyElement, App, ElementId, FontWeight, HighlightStyle, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderOnce, SharedString, Styled, StyledText, Window, div,
    prelude::FluentBuilder, px,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};

use crate::icon::{Glyph, HugeIcon, Icon};
use crate::theme::theme;
use crate::type_scale::{PX_12, PX_12_5, TextStep, TypeScaled};

const GAP: Pixels = px(10.);
const PADDING_X: Pixels = px(14.);
const PADDING_Y: Pixels = px(11.);
const ICON: Pixels = px(16.);
const TEXT: TextStep = PX_12_5;
const DETAIL_TEXT: TextStep = PX_12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteTone {
    Plain,
    Bad,
    Warn,
    Accent,
}

impl NoteTone {
    fn border(self, theme: &Theme) -> Hsla {
        match self {
            NoteTone::Plain => theme.stroke_control,
            NoteTone::Bad => theme.failed.opacity(0.22),
            NoteTone::Warn => theme.needs_line,
            NoteTone::Accent => theme.working.opacity(0.22),
        }
    }

    fn fill(self, theme: &Theme) -> Hsla {
        match self {
            NoteTone::Plain => theme.fill_subtle,
            NoteTone::Bad => theme.failed_soft,
            NoteTone::Warn => theme.needs_tint,
            NoteTone::Accent => theme.working.opacity(0.07),
        }
    }

    fn ink(self, theme: &Theme) -> Hsla {
        match self {
            NoteTone::Plain => theme.text_tertiary,
            NoteTone::Bad => theme.failed,
            NoteTone::Warn => theme.needs,
            NoteTone::Accent => theme.working,
        }
    }

    fn glyph(self) -> HugeIcon {
        match self {
            NoteTone::Plain => HugeIcon::Info,
            NoteTone::Bad => HugeIcon::CircleAlert,
            NoteTone::Warn => HugeIcon::TriangleAlert,
            NoteTone::Accent => HugeIcon::Download,
        }
    }
}

#[derive(IntoElement)]
pub struct Note {
    id: ElementId,
    tone: NoteTone,
    icon: Option<Glyph>,
    lead: Option<SharedString>,
    body: SharedString,
    detail: Option<SharedString>,
    action: Option<AnyElement>,
}

impl Note {
    pub fn new(id: impl Into<ElementId>, tone: NoteTone, body: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            tone,
            icon: None,
            lead: None,
            body: body.into(),
            detail: None,
            action: None,
        }
    }

    pub fn icon(mut self, glyph: impl Into<Glyph>) -> Self {
        self.icon = Some(glyph.into());
        self
    }

    pub fn lead(mut self, lead: impl Into<SharedString>) -> Self {
        self.lead = Some(lead.into());
        self
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }
}

impl RenderOnce for Note {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *theme(cx);
        let selector = self.id.to_string();
        let (text, highlights) = match self.lead {
            Some(lead) => {
                let lead_len = lead.len();
                (
                    SharedString::from(format!("{lead}{}", self.body)),
                    vec![(
                        0..lead_len,
                        HighlightStyle {
                            font_weight: Some(FontWeight::SEMIBOLD),
                            color: Some(theme.text),
                            ..HighlightStyle::default()
                        },
                    )],
                )
            }
            None => (self.body, Vec::new()),
        };
        div()
            .debug_selector(move || selector)
            .flex()
            .items_center()
            .gap(GAP)
            .px(PADDING_X)
            .py(PADDING_Y)
            .rounded(RADIUS_DESKTOP.md)
            .border_1()
            .border_color(self.tone.border(&theme))
            .bg(self.tone.fill(&theme))
            .text_step(TEXT)
            .text_color(theme.text_tertiary)
            .child(div().flex_none().child(Icon::new(
                self.icon.unwrap_or(self.tone.glyph().into()),
                ICON,
                self.tone.ink(&theme),
            )))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(StyledText::new(text).with_highlights(highlights))
                    .when_some(self.detail, |column, detail| {
                        column.child(
                            div()
                                .mt(px(4.))
                                .font_family(crate::font::mono_family(cx))
                                .text_step(DETAIL_TEXT)
                                .text_color(theme.text_tertiary)
                                .child(detail),
                        )
                    }),
            )
            .children(self.action)
    }
}
