use minibot_native::pressable::Pressable;
use std::path::PathBuf;

use gpui::{
    App, ClickEvent, Font, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels,
    Role, SharedString, StatefulInteractiveElement, Styled, TextRun, Window, div, px, relative,
};
use minicode_theme::MiniTokens;
use minicode_ui::{Icon, LucideIcon};

use crate::activity::live_dots;
use crate::app::glass_pill;
use crate::mascot;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_13, PX_14, TextStep, TypeScaled};

pub const CONNECTING: &str = "Connecting";
pub const CONNECTING_LABEL: &str = "Connecting to your machines";
pub const FAILED_TITLE: &str = "Mini couldn’t start";
pub const TRY_AGAIN: &str = "Try again";
pub const SYNTHETIC_FAILURE: &str =
    "Synthetic startup failed: saved machine list could not be read";

const FACE: f32 = 64.;
const STACK_GAP: f32 = 16.;
const PILL_HEIGHT: f32 = 34.;
const PILL_PAD: f32 = 16.;
const PILL_GAP: f32 = 8.;
const PILL_TEXT: TextStep = PX_13;
const DOT: f32 = 4.;
const DOT_GAP: f32 = 2.5;
const TILE: f32 = 52.;
const TILE_ICON: f32 = 24.;
const TILE_TINT: f32 = 0.13;
const COPY_WIDTH: f32 = 340.;
const COPY_GAP: f32 = 8.;
const TITLE_SIZE: f32 = 22.;
const TITLE_LINE: f32 = 1.25;
const DETAIL_SIZE: f32 = 14.;
const DETAIL_LINE: f32 = 1.5;
const BUTTON_HEIGHT: f32 = 44.;
const BUTTON_PAD: f32 = 16.;
const BUTTON_TEXT: TextStep = PX_14;
const BUTTON_WEIGHT: f32 = 620.;
const BALANCE_STEPS: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Startup {
    Waiting,
    Failed {
        message: String,
        store_root: Option<PathBuf>,
    },
}

impl Startup {
    pub fn synthetic(state: &str) -> Option<Startup> {
        match state {
            "startup-loading" => Some(Startup::Waiting),
            "startup-error" => Some(Startup::Failed {
                message: SYNTHETIC_FAILURE.into(),
                store_root: None,
            }),
            _ => None,
        }
    }
}

pub fn waiting(t: &MiniTokens) -> impl IntoElement {
    div()
        .id("startup-waiting")
        .relative()
        .child(minicode_ui::locator::probe(
            minicode_ui::locator::Target::Surface,
            Some("startup-waiting".into()),
            CONNECTING_LABEL.into(),
        ))
        .debug_selector(|| "startup-waiting".into())
        .named(Role::Status, CONNECTING_LABEL)
        .flex()
        .flex_col()
        .items_center()
        .gap(px(STACK_GAP))
        .child(mascot::live_face(
            "startup-face",
            mascot::shape(None),
            t.accent,
            px(FACE),
            t,
            true,
        ))
        .child(
            glass_pill(t, px(PILL_HEIGHT))
                .gap(px(PILL_GAP))
                .px(px(PILL_PAD))
                .text_color(t.ink2)
                .text_step(PILL_TEXT)
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .child(live_dots(
                    "startup-dots".into(),
                    t.accent,
                    true,
                    DOT,
                    DOT_GAP,
                ))
                .child(CONNECTING),
        )
}

struct Lettering<'a> {
    family: &'a str,
    weight: FontWeight,
    size: f32,
    track: f32,
}

fn lines(window: &Window, text: &SharedString, copy: &Lettering, width: Pixels) -> usize {
    let mut font: Font = gpui::font(SharedString::from(copy.family.to_owned()));
    font.weight = copy.weight;
    let run = TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_spaced_text(
            text.clone(),
            px(copy.size),
            &[run],
            Some(width),
            None,
            px(copy.track),
            &[],
            &[],
            &[],
        )
        .map_or(1, |shaped| {
            shaped
                .iter()
                .map(|line| line.wrap_boundaries.len() + 1)
                .sum()
        })
}

fn css_balanced_width(window: &Window, text: &SharedString, copy: &Lettering) -> Pixels {
    let widest = px(COPY_WIDTH);
    let wanted = lines(window, text, copy, widest);
    if wanted <= 1 {
        return widest;
    }
    let (mut narrow, mut wide) = (px(0.), widest);
    for _ in 0..BALANCE_STEPS {
        let middle = (narrow + wide) / 2.;
        if lines(window, text, copy, middle) <= wanted {
            wide = middle;
        } else {
            narrow = middle;
        }
    }
    wide
}

fn balanced(window: &Window, text: SharedString, copy: Lettering, line: f32) -> impl IntoElement {
    let width = css_balanced_width(window, &text, &copy);
    div()
        .w(width)
        .text_center()
        .font_family(SharedString::from(copy.family.to_owned()))
        .font_weight(copy.weight)
        .text_size(px(copy.size))
        .letter_spacing(px(copy.track))
        .line_height(relative(line))
        .child(text)
}

pub fn failed(
    t: &MiniTokens,
    window: &Window,
    message: &str,
    on_retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let title = balanced(
        window,
        FAILED_TITLE.into(),
        Lettering {
            family: t.font_display,
            weight: t.display_weight,
            size: TITLE_SIZE,
            track: TITLE_SIZE * t.display_track_em,
        },
        TITLE_LINE,
    );
    let detail = balanced(
        window,
        SharedString::from(message.to_owned()),
        Lettering {
            family: t.font_ui,
            weight: FontWeight::NORMAL,
            size: DETAIL_SIZE,
            track: 0.,
        },
        DETAIL_LINE,
    );
    div()
        .id("startup-failed")
        .debug_selector(|| "startup-failed".into())
        .role(Role::Alert)
        .flex()
        .flex_col()
        .items_center()
        .gap(px(STACK_GAP))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(TILE))
                .rounded(t.r_sm)
                .bg(t.attn.opacity(TILE_TINT))
                .child(Icon::new(LucideIcon::TriangleAlert, px(TILE_ICON), t.attn)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(COPY_GAP))
                .child(div().text_color(t.ink).child(title))
                .child(div().text_color(t.ink2).child(detail)),
        )
        .child(
            div()
                .id("startup-try-again")
                .relative()
                .child(minicode_ui::locator::probe(
                    minicode_ui::locator::Target::Press,
                    Some("startup-try-again".into()),
                    TRY_AGAIN.into(),
                ))
                .debug_selector(|| "startup-try-again".into())
                .role(Role::Button)
                .pressable(t)
                .flex()
                .items_center()
                .h(px(BUTTON_HEIGHT))
                .px(px(BUTTON_PAD))
                .rounded_full()
                .bg(t.sunk)
                .hover(|button| button.bg(t.sunk2))
                .text_color(t.ink)
                .text_step(BUTTON_TEXT)
                .font_weight(FontWeight(BUTTON_WEIGHT))
                .whitespace_nowrap()
                .cursor_pointer()
                .on_click(on_retry)
                .child(TRY_AGAIN),
        )
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use minicode_theme::{MiniMode, minibot_tokens};

    use super::*;

    struct Blank;

    impl gpui::Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui::test]
    fn the_detail_wraps_into_lines_as_even_as_css_text_wrap_balance(cx: &mut TestAppContext) {
        cx.update(|cx| crate::app::register_fonts(cx).expect("fonts"));
        let (_, cx): (_, &mut VisualTestContext) = cx.add_window_view(|_, _| Blank);
        let t = minibot_tokens(MiniMode::Night);
        let text = SharedString::from(SYNTHETIC_FAILURE);
        let detail = Lettering {
            family: t.font_ui,
            weight: FontWeight::NORMAL,
            size: DETAIL_SIZE,
            track: 0.,
        };
        cx.update(|window, _| {
            let width = css_balanced_width(window, &text, &detail);
            assert_eq!(lines(window, &text, &detail, px(COPY_WIDTH)), 2);
            assert_eq!(lines(window, &text, &detail, width), 2);
            assert_eq!(lines(window, &text, &detail, width - px(1.)), 3);
            assert!(width < px(COPY_WIDTH * 0.9), "{width:?}");
            let title = SharedString::from(FAILED_TITLE);
            let heading = Lettering {
                family: t.font_display,
                weight: t.display_weight,
                size: TITLE_SIZE,
                track: TITLE_SIZE * t.display_track_em,
            };
            assert_eq!(css_balanced_width(window, &title, &heading), px(COPY_WIDTH));
        });
    }
}
