use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, Render, Role, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use minicode_app_client::rules::monitor::format_disk_bytes;
use minicode_app_core::background::{self, Background, Progress, State, Work, WorkId};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::dot_field::{BLOCKS_MAX, DotField, Fill, Outcome};
use minicode_ui::focus::ButtonStop;
use minicode_ui::locator::{Target, locator};
use minicode_ui::notice::{NoticeShell, NoticeTone};
use minicode_ui::orb::{Orb, OrbState, orb_family};
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{LEADING_TIGHT, PX_11, PX_12, PX_20, TypeScaled};

#[cfg(test)]
#[path = "background_tests.rs"]
mod tests;

const REFUSALS_MAX: f32 = 144.;
const HIDDEN_ORB: f32 = 16.;
const HIDDEN_COMPACT: f32 = 32.;

pub struct BackgroundNotices {
    background: Entity<Background>,
    _changed: Subscription,
}

impl BackgroundNotices {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let background = Background::shared(cx);
        let changed = cx.observe(&background, |_, _, cx| cx.notify());
        Self {
            background,
            _changed: changed,
        }
    }

    pub fn visible(&self, cx: &App) -> bool {
        self.background.read(cx).shown().next().is_some()
    }
}

fn outcome(work: &Work) -> Outcome {
    match work.state {
        State::Running => Outcome::Running,
        State::Failed => Outcome::Failed,
        State::Done if work.refusals.is_empty() => Outcome::Done,
        State::Done => Outcome::Partial,
    }
}

fn dots(progress: &Progress, work: &Work) -> Fill {
    let share = |done: f64, total: f64| Fill::Tide((done / total.max(1.)) as f32);
    match progress {
        Progress::Unmeasured => Fill::Wave,
        Progress::Counted { done, total } if *total > BLOCKS_MAX => {
            share(*done as f64, *total as f64)
        }
        Progress::Counted { done, total } => Fill::Blocks {
            done: *done,
            total: *total,
            refused: work.refusals.iter().map(|refusal| refusal.at).collect(),
            stepped: false,
        },
        Progress::Step { index, total, .. } => Fill::Blocks {
            done: if work.state == State::Done {
                *total
            } else {
                *index
            },
            total: *total,
            refused: Vec::new(),
            stepped: true,
        },
        Progress::Bytes { done, total } => share(*done as f64, *total as f64),
    }
}

enum Measure {
    Amount { done: String, total: String },
    Label(SharedString),
}

impl Measure {
    fn of(progress: &Progress) -> Option<Self> {
        match progress {
            Progress::Unmeasured => None,
            Progress::Counted { done, total } => Some(Self::Amount {
                done: done.to_string(),
                total: total.to_string(),
            }),
            Progress::Step { label, .. } => Some(Self::Label(label.clone())),
            Progress::Bytes { done, total } => Some(Self::Amount {
                done: format_disk_bytes(*done),
                total: format_disk_bytes(*total),
            }),
        }
    }

    fn words(&self) -> SharedString {
        match self {
            Self::Amount { done, total } => format!("{done} of {total}").into(),
            Self::Label(label) => label.clone(),
        }
    }

    fn render(self, look: &Theme) -> AnyElement {
        match self {
            Self::Amount { done, total } => div()
                .flex()
                .items_baseline()
                .gap(px(4.))
                .child(
                    div()
                        .text_step(PX_20.with_leading(LEADING_TIGHT))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(done),
                )
                .child(
                    div()
                        .text_step(PX_11)
                        .text_color(look.text_tertiary)
                        .child(format!("of {total}")),
                )
                .into_any_element(),
            Self::Label(label) => div()
                .truncate()
                .text_step(PX_12)
                .text_color(look.text_secondary)
                .child(label)
                .into_any_element(),
        }
    }
}

fn running_line(key: &str, id: WorkId, work: &Work, look: &Theme, cx: &App) -> Option<AnyElement> {
    let measure = Measure::of(&work.progress);
    if measure.is_none() && work.stop.is_none() {
        return None;
    }
    let stop = work.stop.as_ref().map(|stop| {
        let label = if stop.asked { "Stopping…" } else { "Stop" };
        super::button(
            format!("background-stop-{key}"),
            label,
            false,
            stop.asked,
            cx,
        )
        .flex_none()
        .when(!stop.asked, |button| {
            button.on_click(move |_, _, cx| background::stop(id, cx))
        })
    });
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_h(px(24.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .children(measure.map(|measure| measure.render(look))),
            )
            .children(stop)
            .into_any_element(),
    )
}

fn refusals(key: &str, work: &Work, look: &Theme) -> Option<AnyElement> {
    if work.refusals.is_empty() {
        return None;
    }
    let rows = work.refusals.iter().map(|refusal| {
        div()
            .flex()
            .flex_none()
            .items_baseline()
            .gap(px(12.))
            .child(
                div()
                    .id(format!("background-refused-{key}-{}", refusal.at))
                    .max_w(gpui::relative(0.6))
                    .flex_none()
                    .truncate()
                    .text_step(PX_12)
                    .font_weight(FontWeight::MEDIUM)
                    .tooltip(tooltip(refusal.name.clone()))
                    .child(refusal.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .text_step(PX_11)
                    .text_color(look.text_secondary)
                    .child(refusal.reason.clone()),
            )
    });
    Some(
        div()
            .id(format!("background-refusals-{key}"))
            .flex()
            .flex_col()
            .gap(px(6.))
            .max_h(px(REFUSALS_MAX))
            .overflow_y_scroll()
            .children(rows)
            .into_any_element(),
    )
}

fn problem(key: &str, id: WorkId, work: &Work, look: &Theme, cx: &App) -> Option<AnyElement> {
    let problem = work.problem.clone()?;
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .id(format!("background-problem-{key}"))
                    .flex_1()
                    .min_w_0()
                    .max_h(px(REFUSALS_MAX))
                    .overflow_y_scroll()
                    .text_step(PX_11)
                    .text_color(look.text_secondary)
                    .child(problem),
            )
            .children(work.retries().then(|| {
                super::button(format!("background-retry-{key}"), "Retry", false, false, cx)
                    .flex_none()
                    .on_click(move |_, _, cx| background::retry(id, cx))
            }))
            .into_any_element(),
    )
}

fn notice(id: WorkId, work: &Work, cx: &App) -> NoticeShell {
    let look = *minicode_ui::theme(cx);
    let key = format!("{id:?}");
    let outcome = outcome(work);
    let field = DotField::new(
        format!("background-dots-{key}"),
        dots(&work.progress, work),
        outcome,
    );
    let below = match work.state {
        State::Running => running_line(&key, id, work, &look, cx),
        State::Done => refusals(&key, work, &look),
        State::Failed => problem(&key, id, work, &look, cx),
    };
    let shell = NoticeShell::new(
        format!("background-{key}"),
        work.title.clone(),
        work.title.clone(),
    )
    .open_header()
    .tone(match outcome {
        Outcome::Running | Outcome::Done => NoticeTone::Neutral,
        Outcome::Partial => NoticeTone::Warn,
        Outcome::Failed => NoticeTone::Error,
    });
    let shell = match work.running() {
        true => shell.on_hide(move |_, _, cx| background::dismiss(id, cx)),
        false => shell.on_dismiss("Dismiss", false, move |_, _, cx| {
            background::dismiss(id, cx)
        }),
    };
    let measure = Measure::of(&work.progress).map(|measure| measure.words());
    shell.child(
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(12.))
            .pt(px(6.))
            .pb(px(11.))
            .child(
                div()
                    .id(format!("background-progress-{key}"))
                    .when_some(measure.filter(|_| work.running()), |field, measure| {
                        field.named(Role::ProgressIndicator, measure)
                    })
                    .child(field),
            )
            .children(below),
    )
}

impl Render for BackgroundNotices {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().flex().flex_none().flex_col().gap(px(8.)).children(
            self.background
                .read(cx)
                .shown()
                .map(|(id, work)| notice(id, work, cx)),
        )
    }
}

pub struct HiddenWork {
    background: Entity<Background>,
    compact: bool,
    _changed: Subscription,
}

pub fn hidden_work(compact: bool, window: &mut Window, cx: &mut App) -> Entity<HiddenWork> {
    window.use_keyed_state(("hidden-work", usize::from(compact)), cx, |_, cx| {
        let background = Background::shared(cx);
        let changed = cx.observe(&background, |_, _, cx| cx.notify());
        HiddenWork {
            background,
            compact,
            _changed: changed,
        }
    })
}

fn hidden_row(id: WorkId, work: &Work, compact: bool, cx: &App) -> impl IntoElement + use<> {
    let look = *minicode_ui::theme(cx);
    let key = format!("{id:?}");
    let measure = Measure::of(&work.progress).map(|measure| measure.words());
    let name: SharedString = match &measure {
        Some(measure) => format!("{}, {measure}", work.title).into(),
        None => work.title.clone(),
    };
    let orb = Orb::new(format!("hidden-work-orb-{key}"))
        .family(orb_family(cx))
        .state(OrbState::Updating)
        .flat()
        .size(px(HIDDEN_ORB));
    let selector = format!("hidden-work-{key}");
    let locator = locator(
        cx,
        Target::Press,
        Some(selector.clone().into()),
        name.clone(),
    );
    let row = div()
        .id(selector.clone())
        .debug_selector(move || selector)
        .named(Role::Button, name.clone())
        .relative()
        .children(locator)
        .flex()
        .flex_none()
        .rounded(RADIUS_DESKTOP.md)
        .bg(look.fill_selected)
        .cursor_pointer()
        .button_stop()
        .hover(move |style| style.bg(look.fill_hover))
        .on_click(move |_, _, cx| background::reveal(id, cx))
        .child(orb);
    if compact {
        return row
            .size(px(HIDDEN_COMPACT))
            .items_center()
            .justify_center()
            .tooltip(tooltip(name));
    }
    row.items_start().gap(px(8.)).p(px(8.)).child(
        div()
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .truncate()
                    .text_step(PX_12.with_leading(LEADING_TIGHT))
                    .font_weight(FontWeight::MEDIUM)
                    .child(work.title.clone()),
            )
            .children(measure.map(|measure| {
                div()
                    .mt(px(2.))
                    .truncate()
                    .text_step(PX_11.with_leading(LEADING_TIGHT))
                    .text_color(look.text_tertiary)
                    .child(measure)
            })),
    )
}

impl Render for HiddenWork {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self
            .background
            .read(cx)
            .hidden()
            .map(|(id, work)| hidden_row(id, work, self.compact, cx))
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .when(!rows.is_empty(), |list| list.pb(px(6.)))
            .children(rows)
    }
}
