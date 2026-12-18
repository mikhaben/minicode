use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AnyElement, App, BoxShadow, FontWeight, IntoElement, ParentElement, SharedString, Styled,
    Window, div, point, prelude::*, px, relative,
};
use minibot_native::pressable::Pressable;
use minicode_app_client::rules::activity::{ActivityKind, ActivityStep};
use minicode_app_client::rules::held_ticker::WORK_WAVE_MS;
use minicode_app_client::rules::work_status::WorkStatus;
use minicode_connection::minicode_protocol::sessions::{Block, TaskStatus};
use minicode_minibot_logic::rules::activity::{
    ActivityBatch, BackgroundCommandRow, BackgroundOutput,
};
use minicode_minibot_logic::rules::agent_status::{AgentStatusView, AgentTone};
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::motion::{Pose, Rate, Still, looping};
use minicode_ui::sweep::{Band, SHEEN_AT_REST, WAVE_AT_REST, sweep};
use minicode_ui::tasks::TasksLook;
use minicode_ui::text_selection::Selection;
use minicode_ui::{Icon, LucideIcon, Ticked};

use crate::motion::{DOT_AT_REST, DOT_PERIOD, DotPose, SHEEN_PERIOD, dot, wave_spread};
use minicode_ui::type_scale::{PX_12, PX_13, PX_14, PX_15, TextStep, TypeScaled};

const SMALL_ICON: f32 = 15.;
const MARK: f32 = 14.;
const LINE_HEIGHT: f32 = 32.;
const STEP_HEIGHT: f32 = 34.;
const PEEK: f32 = 28.;
const FACE_GAP: f32 = 8.;
const DETAIL_INDENT: f32 = 8. + SMALL_ICON + 8.;
const DETAIL_MAX: f32 = 200.;
const LIVE_DOT: f32 = 3.5;
const LIVE_DOT_GAP: f32 = 2.;
const NEED_DOT: f32 = 7.;
const TEXT_XS: TextStep = PX_12;
const TEXT_SM: TextStep = PX_13;
const TEXT_MD: TextStep = PX_14;
const TICKER_LINE: f32 = 1.4;
const FAILED: &str = "Failed";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Fold {
    Batch(String),
    Step(String),
    Live(String),
    Receipt(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folds(HashSet<Fold>);

impl Folds {
    pub fn is_open(&self, fold: &Fold) -> bool {
        self.0.contains(fold)
    }

    pub fn toggle(&mut self, fold: Fold) {
        if !self.0.remove(&fold) {
            self.0.insert(fold);
        }
    }
}

pub type Toggle = Rc<dyn Fn(Fold, &mut Window, &mut App)>;
pub type ShowOutput = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;
pub type RetryRead = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum OutputRead {
    Live,
    Resyncing,
    Offline,
    Failed(String),
}

fn step_icon(kind: ActivityKind) -> LucideIcon {
    match kind {
        ActivityKind::Read => LucideIcon::FileText,
        ActivityKind::Search => LucideIcon::Search,
        ActivityKind::Edit => LucideIcon::Pencil,
        ActivityKind::Run => LucideIcon::Terminal,
        ActivityKind::Web => LucideIcon::Globe,
        ActivityKind::Agent => LucideIcon::GitBranch,
        ActivityKind::Thinking => LucideIcon::Brain,
        ActivityKind::Other => LucideIcon::CircleHelp,
    }
}

fn chevron(open: bool, color: gpui::Hsla) -> Icon {
    let glyph = if open {
        LucideIcon::ChevronDown
    } else {
        LucideIcon::ChevronRight
    };
    Icon::new(glyph, px(SMALL_ICON), color)
}

const AGENT_ACTIVITY: &str = "Agent activity";
const SHOW_STEPS: &str = "Show steps";

fn fold_button(
    id: SharedString,
    fold: Fold,
    label: impl Into<SharedString>,
    open: bool,
    t: &MiniTokens,
    toggle: &Toggle,
) -> gpui::Stateful<gpui::Div> {
    let toggle = toggle.clone();
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .named(gpui::Role::Button, label.into())
        .aria_expanded(open)
        .pressable(t)
        .cursor_pointer()
        .on_click(move |_, window, cx| toggle(fold.clone(), window, cx))
}

pub fn sheen(id: String, text: String, base: gpui::Hsla, high: gpui::Hsla) -> AnyElement {
    looping(id, SHEEN_PERIOD, Rate::Half, move |pose| {
        let band = match pose {
            Pose::Moving(phase) => Band::sheen(phase),
            Pose::Still(_) => Band::Sheen {
                peak: SHEEN_AT_REST,
            },
        };
        sweep(text, base, high, band)
    })
    .into_any_element()
}

fn step_row(t: &MiniTokens, step: &ActivityStep, folds: &Folds, toggle: &Toggle) -> AnyElement {
    let fold = Fold::Step(step.id.clone());
    let expandable = step.detail.is_some() || step.kind == ActivityKind::Run;
    let open = expandable && folds.is_open(&fold);
    let mono = step.kind == ActivityKind::Run;
    let words: AnyElement = if step.active {
        sheen(
            format!("sheen-{}", step.id),
            step.title.clone(),
            t.ink3,
            t.ink,
        )
    } else {
        step.title.clone().into_any_element()
    };
    let title = div()
        .flex_1()
        .min_w_0()
        .text_step(if mono { TEXT_XS } else { TEXT_SM })
        .when(mono, |title| title.font_family(t.font_mono))
        .when(!open, |title| title.truncate())
        .child(words);
    let line = div()
        .w_full()
        .flex()
        .gap(px(8.))
        .px(px(8.))
        .rounded(t.r_sm)
        .text_color(t.ink2)
        .when(open, |line| line.items_start().py(px(8.)))
        .when(!open, |line| line.items_center().min_h(px(STEP_HEIGHT)))
        .child(
            div()
                .flex_none()
                .when(open, |icon| icon.mt(px(2.)))
                .child(Icon::new(
                    step_icon(step.kind),
                    px(SMALL_ICON),
                    if step.failed { t.attn } else { t.ink3 },
                )),
        )
        .child(title)
        .when(step.failed, |line| {
            line.child(
                div()
                    .flex_none()
                    .text_step(TEXT_XS)
                    .font_weight(FontWeight(600.))
                    .text_color(t.attn)
                    .child(FAILED),
            )
        })
        .when(open, |line| line.child(chevron(true, t.ink3)));
    let line = if expandable {
        fold_button(
            format!("step-{}", step.id).into(),
            fold,
            step.title.clone(),
            open,
            t,
            toggle,
        )
        .child(line)
        .into_any_element()
    } else {
        line.into_any_element()
    };
    div()
        .child(line)
        .children(step.detail.clone().filter(|_| open).map(|detail| {
            div()
                .id(SharedString::from(format!("step-detail-{}", step.id)))
                .mt(px(2.))
                .mr(px(8.))
                .mb(px(8.))
                .ml(px(DETAIL_INDENT))
                .px(px(12.))
                .py(px(8.))
                .max_h(px(DETAIL_MAX))
                .overflow_y_scroll()
                .rounded(t.r_sm)
                .bg(t.sunk)
                .text_color(t.ink2)
                .font_family(t.font_mono)
                .text_step(TEXT_XS)
                .line_height(relative(1.55))
                .child(detail)
        }))
        .into_any_element()
}

fn steps(t: &MiniTokens, steps: &[ActivityStep], folds: &Folds, toggle: &Toggle) -> gpui::Div {
    div()
        .w_full()
        .mt(px(2.))
        .mb(px(8.))
        .flex()
        .flex_col()
        .children(steps.iter().map(|step| step_row(t, step, folds, toggle)))
}

pub fn batch(t: &MiniTokens, batch: &ActivityBatch, folds: &Folds, toggle: &Toggle) -> AnyElement {
    let fold = Fold::Batch(batch.id.clone());
    let open = folds.is_open(&fold);
    let color = if batch.failed { t.attn } else { t.ink3 };
    let summary = fold_button(
        format!("batch-{}", batch.id).into(),
        fold,
        batch.summary.clone(),
        open,
        t,
        toggle,
    )
    .flex()
    .items_center()
    .gap(px(8.))
    .max_w_full()
    .min_h(px(LINE_HEIGHT))
    .ml(px(-8.))
    .px(px(8.))
    .rounded(t.r_sm)
    .text_color(color)
    .text_step(TEXT_XS)
    .when(batch.failed, |summary| {
        summary.child(div().flex_none().child(Icon::new(
            LucideIcon::CircleAlert,
            px(SMALL_ICON),
            color,
        )))
    })
    .child(div().min_w_0().truncate().child(batch.summary.clone()))
    .child(div().flex_none().child(chevron(open, color)));
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .when(!open, |column| column.items_start())
        .text_color(t.ink3)
        .text_step(TEXT_SM)
        .child(summary)
        .when(open, |column| {
            column.child(steps(t, &batch.steps, folds, toggle))
        })
        .into_any_element()
}

fn tone_color(t: &MiniTokens, tone: AgentTone) -> gpui::Hsla {
    match tone {
        AgentTone::Run => t.accent,
        AgentTone::Done => t.ok,
        AgentTone::Need | AgentTone::Failed => t.attn,
        AgentTone::Background | AgentTone::Stopped | AgentTone::Quiet => t.ink3,
    }
}

pub fn live_dots(id: String, color: gpui::Hsla, live: bool, size: f32, gap: f32) -> AnyElement {
    let dots = move |shown: [DotPose; 3]| {
        div().flex().gap(px(gap)).children(shown.map(|shown| {
            div()
                .size(px(size))
                .rounded_full()
                .bg(color)
                .opacity(shown.opacity)
                .relative()
                .top(px(-shown.rise))
        }))
    };
    if !live {
        return dots([DOT_AT_REST; 3]).into_any_element();
    }
    looping(id, DOT_PERIOD, Rate::Smooth, move |pose| {
        dots([0, 1, 2].map(|index| dot(pose, index)))
    })
    .into_any_element()
}

pub fn mark(t: &MiniTokens, tone: AgentTone, live: bool, id: String) -> AnyElement {
    let color = tone_color(t, tone);
    let glyph = |glyph| Icon::new(glyph, px(MARK), color).into_any_element();
    let inner = match tone {
        AgentTone::Run | AgentTone::Background => {
            live_dots(id, color, live, LIVE_DOT, LIVE_DOT_GAP)
        }
        AgentTone::Need => div()
            .size(px(NEED_DOT))
            .rounded_full()
            .bg(t.attn)
            .into_any_element(),
        AgentTone::Done => glyph(LucideIcon::Check),
        AgentTone::Failed => glyph(LucideIcon::CircleX),
        AgentTone::Stopped => glyph(LucideIcon::Square),
        AgentTone::Quiet => div()
            .size(px(NEED_DOT))
            .rounded_full()
            .border_1()
            .border_color(color)
            .into_any_element(),
    };
    div()
        .flex_none()
        .size(px(MARK))
        .flex()
        .items_center()
        .justify_center()
        .child(inner)
        .into_any_element()
}

fn label(t: &MiniTokens, status: &WorkStatus, id: String) -> AnyElement {
    let text = status.label.clone();
    if !status.wave {
        return text.into_any_element();
    }
    let spread = px(wave_spread(&text));
    let (base, high, ink2) = (t.ink3, t.ink, t.ink2);
    looping(
        id,
        std::time::Duration::from_millis(WORK_WAVE_MS as u64),
        Rate::Half,
        move |pose| match pose {
            Pose::Moving(phase) => {
                sweep(text, base, high, Band::wave(phase, spread)).into_any_element()
            }
            Pose::Still(Still::Capture) => sweep(
                text,
                base,
                high,
                Band::Wave {
                    center: WAVE_AT_REST,
                    spread,
                },
            )
            .into_any_element(),
            Pose::Still(Still::Reduced) => div().text_color(ink2).child(text).into_any_element(),
        },
    )
    .into_any_element()
}

fn ticker(t: &MiniTokens, words: &Ticked<WorkStatus>, step: TextStep, id: &str) -> gpui::Div {
    minicode_ui::ticker(
        words,
        px(step.size() * TICKER_LINE),
        TICKER_LINE,
        id,
        |status, which| label(t, status, format!("wave-{which}-{id}")),
    )
}

pub fn status_words(
    t: &MiniTokens,
    view: &AgentStatusView,
    words: &Ticked<WorkStatus>,
    step: TextStep,
    id: &str,
) -> gpui::Div {
    let color = match view.tone {
        AgentTone::Need | AgentTone::Failed => t.attn,
        AgentTone::Done | AgentTone::Stopped => t.ink3,
        _ => t.ink2,
    };
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_step(step)
        .font_weight(FontWeight(500.))
        .text_color(color)
        .when(view.tone == AgentTone::Done, |line| {
            line.child(mark(t, view.tone, view.work.live, format!("mark-{id}")))
        })
        .child(ticker(t, words, step, id))
        .children(view.tag.clone().map(|tag| {
            div()
                .flex_none()
                .text_color(t.ink3)
                .child(format!(" · {tag}"))
        }))
}

pub struct LiveRow<'a> {
    pub turn: &'a str,
    pub view: &'a AgentStatusView,
    pub words: &'a Ticked<WorkStatus>,
    pub steps: &'a [ActivityStep],
}

pub fn live(
    t: &MiniTokens,
    row: LiveRow,
    face: AnyElement,
    folds: &Folds,
    toggle: &Toggle,
) -> AnyElement {
    let LiveRow {
        turn,
        view,
        words,
        steps: live_steps,
    } = row;
    let fold = Fold::Live(turn.to_owned());
    let open = folds.is_open(&fold);
    let peek = (!live_steps.is_empty()).then(|| {
        fold_button(
            format!("peek-{turn}").into(),
            fold.clone(),
            SHOW_STEPS,
            open,
            t,
            toggle,
        )
        .flex_none()
        .size(px(PEEK))
        .ml(px(2.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .child(chevron(open, t.ink3))
    });
    div()
        .id(SharedString::from(format!("activity-{turn}")))
        .named(gpui::Role::Region, AGENT_ACTIVITY)
        .flex()
        .flex_col()
        .gap(px(2.))
        .when(!open, |column| column.items_start())
        .text_color(t.ink3)
        .text_step(TEXT_SM)
        .child(
            div()
                .max_w_full()
                .min_h(px(LINE_HEIGHT))
                .p(px(8.))
                .flex()
                .items_center()
                .gap(px(FACE_GAP))
                .rounded(t.r_lg)
                .rounded_bl(t.r_tail)
                .bg(t.bot)
                .text_step(TEXT_MD)
                .child(div().flex_none().child(face))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(status_words(t, view, words, TEXT_MD, turn))
                        .children(peek),
                ),
        )
        .when(open && !live_steps.is_empty(), |column| {
            column.child(steps(t, live_steps, folds, toggle))
        })
        .into_any_element()
}

fn ring(t: &MiniTokens) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: t.line,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.),
        inset: true,
    }]
}

pub fn background(t: &MiniTokens, row: &BackgroundCommandRow, show: &ShowOutput) -> AnyElement {
    let show = show.clone();
    let id = row.id.clone();
    let selector = format!("background-{}", row.id);
    div()
        .py(px(8.))
        .child(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .named(
                    gpui::Role::Button,
                    SharedString::from(format!("Recorded output: {}", row.title)),
                )
                .pressable(t)
                .cursor_pointer()
                .on_click(move |_, window, cx| show(Some(id.clone()), window, cx))
                .w_full()
                .rounded(t.r_sm)
                .bg(t.surface)
                .shadow(ring(t))
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(8.))
                        .min_h(px(STEP_HEIGHT))
                        .text_color(t.ink2)
                        .child(div().flex_none().child(Icon::new(
                            LucideIcon::Terminal,
                            px(SMALL_ICON),
                            t.ink3,
                        )))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(t.font_mono)
                                .text_step(TEXT_XS)
                                .child(row.title.clone()),
                        )
                        .child(mark(
                            t,
                            row.view.tone,
                            row.view.work.live,
                            format!("mark-{}", row.id),
                        ))
                        .child(div().flex_none().child(chevron(false, t.ink3))),
                ),
        )
        .into_any_element()
}

fn task_word(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Completed => "Done",
        TaskStatus::InProgress => "In progress",
        TaskStatus::Pending => "Pending",
        TaskStatus::Cancelled => "cancelled",
        TaskStatus::Unknown => "unknown",
    }
}

pub fn tasks(t: &MiniTokens, block: &Block, selection: &Selection) -> AnyElement {
    let Block::Tasks(tasks) = block else {
        return div().into_any_element();
    };
    let look = TasksLook {
        text_size: PX_15,
        line_height: 1.6,
        ink: t.ink,
        meta_size: TEXT_XS,
        meta_ink: t.ink3,
        list_top: px(8.),
        indent: px(16.),
        item_gap: px(2.),
        status_word: task_word,
    };
    minicode_ui::tasks::selectable_tasks(
        &look,
        tasks,
        selection,
        format!("tasks-{}", tasks.id).into(),
    )
}

const RECORDED_OUTPUT: &str = "Recorded output";
const OUTPUT_RECONNECTING: &str =
    "Recorded output is reconnecting; showing the last received content.";
const OUTPUT_GONE: &str = "This recorded background block is no longer available.";
const NO_OUTPUT: &str = "No recorded output.";
const OUTPUT_OFFLINE: &str = "Recorded output is offline; showing the last received content.";
const OUTPUT_UNAVAILABLE: &str = "Recorded output unavailable: ";
const TRY_AGAIN: &str = "Try again";
const PANEL_PAD: f32 = 16.;
const PILL_HEIGHT: f32 = 30.;
const PANEL_TITLE: TextStep = PX_14;
const PANEL_GAP: f32 = 12.;
const NOTE_MARGIN: f32 = 8.;

fn panel_note(t: &MiniTokens, (selector, text): (&'static str, &'static str)) -> gpui::Div {
    div()
        .debug_selector(move || selector.into())
        .text_step(TEXT_SM)
        .line_height(relative(1.5))
        .text_color(t.ink3)
        .child(text)
}

pub fn output_panel(
    t: &MiniTokens,
    id: &str,
    output: Option<&BackgroundOutput>,
    read: &OutputRead,
    show: &ShowOutput,
    retry: &RetryRead,
    selection: Option<&minicode_ui::text_selection::Selection>,
) -> AnyElement {
    let retry = retry.clone();
    let failed = match read {
        OutputRead::Failed(message) => Some(message.clone()),
        _ => None,
    };
    let show = show.clone();
    let title = output.map_or(RECORDED_OUTPUT.to_owned(), |output| {
        output.step.title.clone()
    });
    let detail = output.and_then(|output| output.step.detail.clone());
    let notes: Vec<(&'static str, &'static str)> = [
        (*read == OutputRead::Resyncing).then_some(("output-reconnecting", OUTPUT_RECONNECTING)),
        (*read == OutputRead::Offline).then_some(("output-offline", OUTPUT_OFFLINE)),
        output.is_none().then_some(("output-gone", OUTPUT_GONE)),
        output
            .is_some_and(|output| !output.has_output())
            .then_some(("output-empty", NO_OUTPUT)),
    ]
    .into_iter()
    .flatten()
    .collect();
    let detail_top = if !notes.is_empty() || failed.is_some() {
        PANEL_GAP - NOTE_MARGIN
    } else {
        PANEL_GAP
    };
    div()
        .debug_selector(|| "output-panel".into())
        .w_full()
        .p(px(PANEL_PAD))
        .rounded(t.r_sm)
        .bg(t.surface)
        .shadow(ring(t))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(PANEL_GAP))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .my(px(PANEL_GAP))
                        .text_step(PANEL_TITLE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.5))
                        .text_color(t.ink)
                        .child(title),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("output-close-{id}")))
                        .debug_selector(|| "output-close".into())
                        .named(gpui::Role::Button, "Close recorded output")
                        .pressable(t)
                        .flex_none()
                        .cursor_pointer()
                        .on_click(move |_, window, cx| show(None, window, cx))
                        .child(Icon::new(LucideIcon::X, px(SMALL_ICON), t.ink)),
                ),
        )
        .when(!notes.is_empty() || failed.is_some(), |panel| {
            panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(NOTE_MARGIN))
                    .my(px(NOTE_MARGIN))
                    .children(failed.map(|message| {
                        div()
                            .debug_selector(|| "output-failed".into())
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .text_step(TEXT_SM)
                            .line_height(relative(1.5))
                            .text_color(t.ink3)
                            .child(format!("{OUTPUT_UNAVAILABLE}{message}"))
                            .child(
                                div()
                                    .id(SharedString::from(format!("output-retry-{id}")))
                                    .debug_selector(|| "output-retry".into())
                                    .named(gpui::Role::Button, TRY_AGAIN)
                                    .pressable(t)
                                    .h(px(PILL_HEIGHT))
                                    .px(px(12.))
                                    .flex()
                                    .items_center()
                                    .rounded_full()
                                    .bg(t.sunk)
                                    .text_step(TEXT_XS)
                                    .font_weight(FontWeight(550.))
                                    .text_color(t.ink2)
                                    .whitespace_nowrap()
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| retry(window, cx))
                                    .child(TRY_AGAIN),
                            )
                    }))
                    .children(notes.into_iter().map(|note| panel_note(t, note))),
            )
        })
        .children(detail.map(|detail| {
            div()
                .id(SharedString::from(format!("output-detail-{id}")))
                .debug_selector(|| "output-detail".into())
                .mt(px(detail_top))
                .px(px(12.))
                .py(px(8.))
                .max_h(px(DETAIL_MAX))
                .overflow_y_scroll()
                .rounded(t.r_sm)
                .bg(t.sunk)
                .text_color(t.ink2)
                .font_family(t.font_mono)
                .text_step(TEXT_XS)
                .line_height(relative(1.55))
                .child(minicode_ui::text_selection::selectable_text(
                    selection,
                    format!("output-{id}").into(),
                    detail.clone().into(),
                    gpui::StyledText::new(detail),
                ))
        }))
        .into_any_element()
}
