use crate::pressable::Pressable;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, BoxShadow, FontWeight, Hsla, IntoElement, ParentElement, Role, Styled, Task,
    Window, div, point, prelude::*, px, relative,
};
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::motion::{Pose, Rate, looping};
use minicode_ui::type_scale::{PX_12, PX_13, PX_14, PX_17, PX_22, TextStep, TypeScaled};
use minicode_ui::{Icon, LucideIcon};

const PANEL_MIN_HEIGHT: f32 = 320.;
const PANEL_PAD_Y: f32 = 48.;
const PANEL_PAD_X: f32 = 24.;
const PANEL_GAP: f32 = 16.;
const TILE: f32 = 52.;
const TILE_ICON: f32 = 24.;
const ALERT_TINT: f32 = 0.13;
const COPY_WIDTH: f32 = 340.;
const COPY_GAP: f32 = 8.;
const TITLE_SIZE: TextStep = PX_22;
const TITLE_LINE: f32 = 1.25;
const DETAIL_SIZE: TextStep = PX_14;
const DETAIL_LINE: f32 = 1.5;
const BUTTON_HEIGHT: f32 = 44.;
const BUTTON_PAD: f32 = 16.;
const GHOST_PAD: f32 = 12.;
const BUTTON_TEXT: TextStep = PX_14;
const BUTTON_WEIGHT: f32 = 620.;
const BUSY_GAP: f32 = 8.;
const BUSY_ICON: f32 = 15.;
const COMPACT_TITLE_SIZE: TextStep = PX_17;
const COMPACT_TITLE_LINE: f32 = 1.3;
const DETAILS_WIDTH: f32 = 480.;
const DETAILS_TEXT: TextStep = PX_13;
const DETAILS_COPY: f32 = 28.;
const DETAILS_HEIGHT: f32 = 220.;
const DETAILS_MONO: TextStep = PX_12;
const DETAILS_LINE: f32 = 1.55;
const COPIED_FOR: Duration = Duration::from_millis(1500);
const SKELETON_PERIOD: Duration = Duration::from_millis(1800);
const SKELETON_LOW: f32 = 0.45;
const SKELETON_GAP: f32 = 12.;
const SKELETON_PAD: f32 = 8.;
const THREAD_BONES: [(bool, f32, f32); 4] = [
    (true, 0.62, 52.),
    (false, 0.84, 76.),
    (true, 0.48, 44.),
    (false, 0.72, 64.),
];

pub fn ring(color: Hsla, width: f32, inset: bool) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(width),
        inset,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Empty,
    Sad,
    Curious,
}

pub type Click = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct StateAction {
    pub id: &'static str,
    pub label: &'static str,
    pub on_click: Click,
}

pub struct StatePanel {
    pub mood: Mood,
    pub title: String,
    pub detail: Option<String>,
    pub badge: Option<LucideIcon>,
    pub action: Option<StateAction>,
    pub secondary: Option<StateAction>,
}

#[derive(Default)]
pub struct PanelShape {
    pub compact: bool,
    pub surface: bool,
    pub busy: Option<&'static str>,
    pub details: Option<AnyElement>,
}

fn button(
    t: &MiniTokens,
    action: StateAction,
    quiet: bool,
    busy: Option<&'static str>,
) -> AnyElement {
    let hover = t.sunk2;
    let on_click = action.on_click;
    let idle = busy.is_none();
    div()
        .id(action.id)
        .debug_selector(move || action.id.to_owned())
        .h(px(BUTTON_HEIGHT))
        .px(px(if quiet { BUTTON_PAD } else { GHOST_PAD }))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(BUSY_GAP))
        .rounded_full()
        .text_step(BUTTON_TEXT)
        .font_weight(FontWeight(BUTTON_WEIGHT))
        .whitespace_nowrap()
        .when(quiet, |button| button.bg(t.sunk).text_color(t.ink))
        .when(quiet && idle, |button| {
            button.hover(move |style| style.bg(hover))
        })
        .when(!quiet, |button| button.text_color(t.ink2))
        .when(idle, |button| {
            button
                .cursor_pointer()
                .on_click(move |_, window, cx| on_click(window, cx))
        })
        .map(|button| match busy {
            Some(words) => button
                .child(Icon::new(LucideIcon::LoaderCircle, px(BUSY_ICON), t.ink2))
                .child(words),
            None => button.child(action.label),
        })
        .into_any_element()
}

pub fn state_panel(t: &MiniTokens, panel: StatePanel) -> AnyElement {
    shaped_state_panel(t, panel, PanelShape::default())
}

pub fn shaped_state_panel(t: &MiniTokens, panel: StatePanel, shape: PanelShape) -> AnyElement {
    let sad = panel.mood == Mood::Sad;
    let fallback = match panel.mood {
        Mood::Sad => LucideIcon::TriangleAlert,
        Mood::Empty => LucideIcon::MessagesSquare,
        Mood::Curious => LucideIcon::Sparkles,
    };
    let (tile, ink) = if sad {
        (t.attn.opacity(ALERT_TINT), t.attn)
    } else {
        (t.sunk, t.ink2)
    };
    let actions: Vec<AnyElement> = panel
        .action
        .map(|action| button(t, action, true, shape.busy))
        .into_iter()
        .chain(panel.secondary.map(|action| button(t, action, false, None)))
        .collect();
    div()
        .id("state-panel")
        .debug_selector(|| "state-panel".to_owned())
        .w_full()
        .when(!shape.compact, |panel| {
            panel
                .min_h(px(PANEL_MIN_HEIGHT))
                .py(px(PANEL_PAD_Y))
                .px(px(PANEL_PAD_X))
        })
        .when(shape.compact, |panel| panel.p(px(PANEL_PAD_X)))
        .when(shape.surface, |panel| {
            panel
                .rounded(t.r_lg)
                .bg(t.surface)
                .shadow(vec![ring(t.line, 1., false)])
        })
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(PANEL_GAP))
        .text_center()
        .child(
            div()
                .size(px(TILE))
                .flex()
                .items_center()
                .justify_center()
                .rounded(t.r_sm)
                .bg(tile)
                .child(Icon::new(
                    panel.badge.unwrap_or(fallback),
                    px(TILE_ICON),
                    ink,
                )),
        )
        .child(
            div()
                .max_w(px(COPY_WIDTH))
                .flex()
                .flex_col()
                .gap(px(COPY_GAP))
                .child(
                    div()
                        .text_color(t.ink)
                        .when(!shape.compact, |title| {
                            title
                                .font_family(t.font_display)
                                .font_weight(t.display_weight)
                                .text_step(TITLE_SIZE)
                                .line_height(relative(TITLE_LINE))
                        })
                        .when(shape.compact, |title| {
                            title
                                .font_family(t.font_ui)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_step(COMPACT_TITLE_SIZE)
                                .line_height(relative(COMPACT_TITLE_LINE))
                        })
                        .child(panel.title),
                )
                .children(panel.detail.map(|detail| {
                    div()
                        .text_color(t.ink2)
                        .text_step(DETAIL_SIZE)
                        .line_height(relative(DETAIL_LINE))
                        .child(detail)
                })),
        )
        .when(!actions.is_empty(), |panel| {
            panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(COPY_GAP))
                    .children(actions),
            )
        })
        .children(shape.details)
        .into_any_element()
}

struct DetailsFold {
    open: bool,
    copied: bool,
    reset: Option<Task<()>>,
}

pub fn details_fold(
    id: &'static str,
    text: String,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let t = minicode_ui::minibot_tokens(cx).clone();
    let fold = window.use_keyed_state(id, cx, |_, _| DetailsFold {
        open: false,
        copied: false,
        reset: None,
    });
    let (open, copied) = {
        let fold = fold.read(cx);
        (fold.open, fold.copied)
    };
    let toggle = fold.clone();
    let copy = fold.clone();
    let copy_text = text.clone();
    let hover = t.sunk;
    let copy_hover = t.sunk2;
    div()
        .w_full()
        .max_w(px(DETAILS_WIDTH))
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .flex()
                .items_center()
                .gap(px(4.))
                .py(px(4.))
                .px(px(12.))
                .rounded_full()
                .text_color(t.ink3)
                .text_step(DETAILS_TEXT)
                .hover(move |style| style.bg(hover))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    toggle.update(cx, |fold, cx| {
                        fold.open = !fold.open;
                        cx.notify();
                    })
                })
                .child("Details")
                .child(Icon::new(
                    if open {
                        LucideIcon::ChevronUp
                    } else {
                        LucideIcon::ChevronDown
                    },
                    px(BUSY_ICON),
                    t.ink3,
                )),
        )
        .when(open, |details| {
            details.child(
                div()
                    .relative()
                    .w_full()
                    .mt(px(COPY_GAP))
                    .rounded(t.r_sm)
                    .bg(t.sunk)
                    .text_left()
                    .child(
                        div()
                            .id("details-copy")
                            .debug_selector(|| "details-copy".to_owned())
                            .absolute()
                            .top(px(4.))
                            .right(px(4.))
                            .size(px(DETAILS_COPY))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(t.r_sm)
                            .cursor_pointer()
                            .hover(move |style| style.bg(copy_hover))
                            .pressable(&t)
                            .named(Role::Button, if copied { "Copied" } else { "Copy details" })
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    copy_text.clone(),
                                ));
                                copy.update(cx, |fold, cx| {
                                    fold.copied = true;
                                    fold.reset = Some(cx.spawn(async move |fold, cx| {
                                        cx.background_executor().timer(COPIED_FOR).await;
                                        let _gone = fold.update(cx, |fold, cx| {
                                            fold.copied = false;
                                            cx.notify();
                                        });
                                    }));
                                    cx.notify();
                                })
                            })
                            .child(Icon::new(
                                if copied {
                                    LucideIcon::Check
                                } else {
                                    LucideIcon::Copy
                                },
                                px(BUSY_ICON),
                                t.ink2,
                            )),
                    )
                    .child(
                        div()
                            .id("details-text")
                            .max_h(px(DETAILS_HEIGHT))
                            .overflow_y_scroll()
                            .py(px(12.))
                            .pl(px(16.))
                            .pr(px(DETAILS_COPY + 8.))
                            .text_color(t.ink2)
                            .font_family(t.font_mono)
                            .text_step(DETAILS_MONO)
                            .line_height(relative(DETAILS_LINE))
                            .child(text),
                    ),
            )
        })
        .into_any_element()
}

pub fn rows_skeleton(t: &MiniTokens, id: &'static str, label: String, rows: usize) -> AnyElement {
    let t = t.clone();
    looping(id, SKELETON_PERIOD, Rate::Half, move |pose| {
        let eased = breath(pose);
        let bone = |width: f32, height: f32| {
            div()
                .h(px(height))
                .w(relative(width))
                .rounded_full()
                .bg(t.sunk)
        };
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .named(Role::ProgressIndicator, label.clone())
            .flex()
            .flex_col()
            .py(px(SKELETON_PAD))
            .rounded(t.r_lg)
            .bg(t.surface)
            .shadow(vec![ring(t.line, 1., false)])
            .opacity(1. - (1. - SKELETON_LOW) * eased)
            .children((0..rows).map(|_| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .px(px(16.))
                    .py(px(SKELETON_GAP))
                    .child(div().flex_none().size(px(40.)).rounded(t.r_sm).bg(t.sunk))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap(px(8.))
                            .child(bone(0.58, 14.))
                            .child(bone(0.36, 11.)),
                    )
            }))
    })
    .into_any_element()
}

fn breath(pose: Pose) -> f32 {
    let phase = match pose {
        Pose::Moving(phase) => phase,
        Pose::Still(_) => 0.,
    };
    let rise = if phase < 0.5 {
        phase * 2.
    } else {
        2. - phase * 2.
    };
    rise * rise * (3. - 2. * rise)
}

pub fn thread_skeleton(t: &MiniTokens) -> AnyElement {
    let t = t.clone();
    looping(
        "thread-skeleton",
        SKELETON_PERIOD,
        Rate::Half,
        move |pose| {
            let eased = breath(pose);
            div()
                .id("thread-skeleton")
                .debug_selector(|| "thread-skeleton".to_owned())
                .w_full()
                .py(px(SKELETON_PAD))
                .flex()
                .flex_col()
                .gap(px(SKELETON_GAP))
                .opacity(1. - (1. - SKELETON_LOW) * eased)
                .children(THREAD_BONES.map(|(mine, width, height)| {
                    div()
                        .w_full()
                        .flex()
                        .when(mine, |row| row.justify_end())
                        .child(
                            div()
                                .w(relative(width))
                                .h(px(height))
                                .rounded(t.r_lg)
                                .bg(t.sunk),
                        )
                }))
        },
    )
    .into_any_element()
}
