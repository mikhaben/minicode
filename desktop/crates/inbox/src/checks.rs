use gpui::Role;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Task, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::inbox_checks::{
    Counts, ORDER, Overall, actions_job_id, describe_counts, evidence_path, headline, is_commit,
    sort_checks, state_label, summarize,
};
use minicode_connection::minicode_protocol::git::{GitCommitFileDiffMethod, GitCommitFileParams};
use minicode_connection::minicode_protocol::inbox::{
    CheckState, GithubCheck, GithubCheckDetails, GithubCheckDetailsParams, GithubChecks,
    GithubPrChecksParams, InboxGithubCheckDetails, InboxGithubPrChecks,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::icon::{HugeIcon, Icon};

use minicode_app_core::machine::Machine;
use minicode_source_control::changes::spinner;
use minicode_ui::type_scale::{LEADING_SNUG, PX_10, PX_11, PX_12, PX_13, PX_18, TypeScaled};

#[cfg(test)]
mod keyboard_tests;
mod rows;

pub const POLL: Duration = Duration::from_secs(30);
pub const NO_CHECKS: &str = "No checks reported";
const ANNOTATION_LIMIT: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trigger {
    Manual,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Attention,
    All,
}

#[derive(Default)]
struct Row {
    expanded: Option<bool>,
    details: Option<GithubCheckDetails>,
    details_key: String,
    loading: bool,
    error: Option<String>,
    steps_open: bool,
    all_annotations: bool,
    _read: Option<Task<()>>,
}

pub struct PrChecks {
    machine: Machine,
    cwd: String,
    repo: String,
    number: u64,
    open: bool,
    polling: bool,
    checks: Option<GithubChecks>,
    loading: bool,
    refreshing: bool,
    error: Option<String>,
    stale: bool,
    queued: Option<Trigger>,
    filter: Filter,
    show_others: bool,
    rows: HashMap<String, Row>,
    sources: HashMap<String, Option<Option<String>>>,
    flight: Option<Task<()>>,
    _poll: Task<()>,
}

pub fn mark(state: CheckState, theme: &Theme) -> (HugeIcon, Hsla) {
    match state {
        CheckState::Pass => (HugeIcon::CheckCircle, theme.done),
        CheckState::Fail => (HugeIcon::CircleX, theme.failed),
        CheckState::Pending => (HugeIcon::LoaderCircle, theme.text_tertiary),
        CheckState::Cancel => (HugeIcon::Minus, theme.text_tertiary),
        CheckState::Unknown => (HugeIcon::CircleHelp, theme.text_tertiary),
        CheckState::Skipping => (HugeIcon::CircleDashed, theme.text_faint),
    }
}

pub fn overall_mark(overall: &Overall, theme: &Theme) -> (HugeIcon, Hsla) {
    match overall {
        Overall::Loading => (HugeIcon::LoaderCircle, theme.text_tertiary),
        Overall::Error => (HugeIcon::AlertCircle, theme.failed),
        Overall::Fail(_) => (HugeIcon::CircleX, theme.failed),
        Overall::Pending => (HugeIcon::LoaderCircle, theme.working),
        Overall::Pass => (HugeIcon::CheckCircle, theme.done),
        Overall::Neutral => (HugeIcon::CircleDashed, theme.text_tertiary),
    }
}

fn row_key(head: &str, check: &GithubCheck, duplicate: usize) -> String {
    format!(
        "{head}\u{0}{}\u{0}{}\u{0}{}\u{0}{duplicate}",
        check.workflow,
        check.name,
        check.url.as_deref().unwrap_or_default()
    )
}

fn details_key(check: &GithubCheck) -> String {
    format!(
        "{:?}\u{0}{}\u{0}{}",
        check.state,
        check.started_at.as_deref().unwrap_or_default(),
        check.completed_at.as_deref().unwrap_or_default()
    )
}

impl PrChecks {
    pub fn new(
        machine: Machine,
        cwd: String,
        repo: String,
        number: u64,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let poll = cx.spawn(async move |checks, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let alive = checks.update(cx, |checks, cx| {
                    if checks.open && checks.polling {
                        checks.run(Trigger::Auto, cx);
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        let mut checks = Self {
            machine,
            cwd,
            repo,
            number,
            open,
            polling: true,
            checks: None,
            loading: true,
            refreshing: false,
            error: None,
            stale: false,
            queued: None,
            filter: Filter::Attention,
            show_others: false,
            rows: HashMap::new(),
            sources: HashMap::new(),
            flight: None,
            _poll: poll,
        };
        checks.run(Trigger::Manual, cx);
        checks
    }

    pub fn checks(&self) -> Option<&GithubChecks> {
        self.checks.as_ref()
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn overall(&self) -> (Overall, String) {
        summarize(
            self.loading,
            self.error.as_deref(),
            self.checks.as_ref().map(|checks| checks.checks.as_slice()),
        )
    }

    pub fn expanded_details(&self) -> Vec<&GithubCheckDetails> {
        self.rows()
            .iter()
            .filter(|(key, check)| self.is_expanded(key, check))
            .filter_map(|(key, _)| self.rows.get(key)?.details.as_ref())
            .collect()
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    pub fn set_polling(&mut self, polling: bool, cx: &mut Context<Self>) {
        let resumed = polling && !self.polling;
        self.polling = polling;
        if resumed && self.open {
            self.run(Trigger::Auto, cx);
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.run(Trigger::Manual, cx);
    }

    fn run(&mut self, trigger: Trigger, cx: &mut Context<Self>) {
        if trigger == Trigger::Auto && (!self.open || !self.polling) {
            return;
        }
        if self.flight.is_some() {
            if trigger == Trigger::Manual || self.queued.is_none() {
                self.queued = Some(trigger);
            }
            return;
        }
        self.queued = None;
        if self.checks.is_some() {
            self.refreshing = true;
        } else {
            self.loading = true;
        }
        let request = self.machine.request::<InboxGithubPrChecks>(
            GithubPrChecksParams {
                cwd: self.cwd.clone(),
                repo: self.repo.clone(),
                number: self.number,
            },
            cx,
        );
        self.flight = Some(cx.spawn(async move |checks, cx| {
            let answer = request.await;
            let _ = checks.update(cx, |checks, cx| {
                checks.flight = None;
                match answer {
                    Ok(next) => {
                        checks.checks = Some(next);
                        checks.error = None;
                        checks.stale = false;
                        checks.refresh_rows(cx);
                    }
                    Err(error) => {
                        checks.error = Some(error.to_string());
                        checks.stale = checks.checks.is_some();
                    }
                }
                checks.loading = false;
                checks.refreshing = false;
                match checks.queued.take() {
                    Some(Trigger::Manual) => checks.run(Trigger::Manual, cx),
                    Some(Trigger::Auto) if checks.open => checks.run(Trigger::Auto, cx),
                    _ => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn rows(&self) -> Vec<(String, GithubCheck)> {
        let Some(checks) = &self.checks else {
            return Vec::new();
        };
        let sorted = sort_checks(&checks.checks);
        let mut seen = HashMap::<String, usize>::new();
        sorted
            .into_iter()
            .map(|check| {
                let base = row_key(&checks.head_oid, &check, 0);
                let duplicate = seen.entry(base).or_default();
                let key = row_key(&checks.head_oid, &check, *duplicate);
                *duplicate += 1;
                (key, check)
            })
            .collect()
    }

    fn expandable(&self, check: &GithubCheck) -> bool {
        !self.cwd.is_empty() && actions_job_id(check.url.as_deref(), &self.repo).is_some()
    }

    fn first_failure(&self) -> Option<String> {
        self.rows()
            .into_iter()
            .find(|(_, check)| check.state == CheckState::Fail)
            .map(|(key, _)| key)
    }

    pub fn is_expanded(&self, key: &str, check: &GithubCheck) -> bool {
        self.expandable(check)
            && self
                .rows
                .get(key)
                .and_then(|row| row.expanded)
                .unwrap_or_else(|| self.first_failure().as_deref() == Some(key))
    }

    fn refresh_rows(&mut self, cx: &mut Context<Self>) {
        let live = self.rows();
        let keys = live
            .iter()
            .map(|(key, _)| key.clone())
            .collect::<HashSet<_>>();
        self.rows.retain(|key, _| keys.contains(key));
        for (key, check) in live {
            if !self.is_expanded(&key, &check) {
                continue;
            }
            let changed = self
                .rows
                .get(&key)
                .is_none_or(|row| row.details_key != details_key(&check) || row.details.is_none());
            if changed || check.state == CheckState::Pending {
                self.read_details(key, &check, cx);
            }
        }
    }

    fn read_details(&mut self, key: String, check: &GithubCheck, cx: &mut Context<Self>) {
        let Some(job_id) = actions_job_id(check.url.as_deref(), &self.repo) else {
            return;
        };
        let request = self.machine.request::<InboxGithubCheckDetails>(
            GithubCheckDetailsParams {
                cwd: self.cwd.clone(),
                repo: self.repo.clone(),
                job_id,
            },
            cx,
        );
        let fresh = details_key(check);
        let row = self.rows.entry(key.clone()).or_default();
        if row.details_key != fresh {
            row.details = None;
            row.details_key = fresh;
        }
        row.loading = true;
        row.error = None;
        row._read = Some(cx.spawn(async move |checks, cx| {
            let answer = request.await;
            let _ = checks.update(cx, |checks, cx| {
                let paths = match &answer {
                    Ok(details) => details
                        .annotations
                        .iter()
                        .map(|annotation| (annotation.path.clone(), annotation.line))
                        .collect(),
                    Err(_) => Vec::new(),
                };
                if let Some(row) = checks.rows.get_mut(&key) {
                    row.loading = false;
                    match answer {
                        Ok(details) => row.details = Some(details),
                        Err(error) => row.error = Some(error.to_string()),
                    }
                }
                for (path, line) in paths {
                    checks.read_source(&path, line, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn read_source(&mut self, path: &str, line: i64, cx: &mut Context<Self>) {
        let head = self
            .checks
            .as_ref()
            .map(|checks| checks.head_oid.clone())
            .unwrap_or_default();
        let Some(relative) = evidence_path(path) else {
            return;
        };
        if self.cwd.is_empty() || !is_commit(&head) || line <= 0 {
            return;
        }
        let key = format!("{head}\u{0}{relative}");
        if self.sources.contains_key(&key) {
            return;
        }
        self.sources.insert(key.clone(), None);
        let request = self.machine.request::<GitCommitFileDiffMethod>(
            GitCommitFileParams {
                cwd: self.cwd.clone(),
                sha: head,
                relative,
            },
            cx,
        );
        cx.spawn(async move |checks, cx| {
            let text = request
                .await
                .ok()
                .filter(|file| !file.binary && !file.too_large)
                .map(|file| file.current);
            let _ = checks.update(cx, |checks, cx| {
                checks.sources.insert(key, Some(text));
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle(&mut self, key: String, check: &GithubCheck, cx: &mut Context<Self>) {
        let expanded = !self.is_expanded(&key, check);
        self.rows.entry(key.clone()).or_default().expanded = Some(expanded);
        if expanded && self.rows.get(&key).is_some_and(|row| row.details.is_none()) {
            self.read_details(key, check, cx);
        }
        cx.notify();
    }

    pub fn render_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.loading {
            return div()
                .flex()
                .justify_center()
                .py(px(40.))
                .child(spinner("checks-loading", 16., theme.text_faint))
                .into_any_element();
        }
        if let (None, Some(error)) = (&self.checks, &self.error) {
            return div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(8.))
                .child(
                    div()
                        .text_step(PX_13)
                        .text_color(theme.text_tertiary)
                        .child(error.clone()),
                )
                .child(
                    div()
                        .id("checks-retry")
                        .named(Role::Button, "Retry loading checks")
                        .flex()
                        .h(px(28.))
                        .items_center()
                        .gap(px(6.))
                        .rounded(RADIUS_DESKTOP.sm)
                        .border_1()
                        .border_color(theme.stroke_strong)
                        .px(px(12.))
                        .text_step(PX_12)
                        .text_color(theme.text_secondary)
                        .reachable(minicode_outline(theme))
                        .cursor_pointer()
                        .on_click(cx.listener(|checks, _, _, cx| checks.refresh(cx)))
                        .child(Icon::new(
                            HugeIcon::RefreshCw,
                            px(14.),
                            theme.text_secondary,
                        ))
                        .child("Retry"),
                )
                .into_any_element();
        }
        let rows = self.rows();
        let counts = Counts::of(rows.iter().map(|(_, check)| check.state));
        let attention = counts.attention();
        let filter = if attention > 0 {
            self.filter
        } else {
            Filter::All
        };
        let summary = describe_counts(Counts { fail: 0, ..counts }).map(|summary| {
            let mut chars = summary.chars();
            let first = chars
                .next()
                .map(|first| first.to_uppercase().collect::<String>())
                .unwrap_or_default();
            format!("{first}{}.", chars.as_str())
        });
        let refreshing = self.refreshing;
        let hover = theme.fill_control;
        let header = div()
            .mb(px(12.))
            .flex()
            .flex_wrap()
            .min_w_0()
            .items_start()
            .justify_between()
            .gap(px(12.))
            .px(px(8.))
            .child(div().min_w_0().when(!rows.is_empty(), |title| {
                title
                    .child(
                        div()
                            .text_step(PX_18.with_leading(LEADING_SNUG))
                            .letter_spacing(px(-0.35))
                            .font_weight(FontWeight::MEDIUM)
                            .child(headline(counts)),
                    )
                    .children(summary.map(|summary| {
                        div()
                            .mt(px(4.))
                            .text_step(PX_12)
                            .text_color(theme.text_tertiary)
                            .child(summary)
                    }))
            }))
            .child(
                div()
                    .id("checks-refresh")
                    .named(Role::Button, "Refresh checks")
                    .flex()
                    .flex_none()
                    .size(px(24.))
                    .items_center()
                    .justify_center()
                    .rounded(RADIUS_DESKTOP.sm)
                    .tooltip(minicode_ui::tooltip::tooltip("Refresh checks"))
                    .when(!refreshing, |button| {
                        button
                            .cursor_pointer()
                            .reachable(minicode_outline(theme))
                            .hover(move |button| button.bg(hover))
                            .on_click(cx.listener(|checks, _, _, cx| checks.refresh(cx)))
                    })
                    .child(if refreshing {
                        spinner("checks-refreshing", 14., theme.text_tertiary)
                    } else {
                        Icon::new(HugeIcon::RefreshCw, px(14.), theme.text_tertiary)
                            .into_any_element()
                    }),
            );
        let mut body: Vec<AnyElement> = vec![header.into_any_element()];
        if self.stale && self.error.is_some() {
            body.push(
                div()
                    .px(px(8.))
                    .text_step(PX_12)
                    .text_color(theme.text_tertiary)
                    .child("Saved results may be out of date.")
                    .into_any_element(),
            );
        }
        if rows.is_empty() {
            body.push(
                div()
                    .text_step(PX_13)
                    .text_color(theme.text_tertiary)
                    .child(NO_CHECKS)
                    .into_any_element(),
            );
            return div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(8.))
                .children(body)
                .into_any_element();
        }
        body.push(self.render_filter(filter, attention, rows.len(), counts.fail > 0, theme, cx));
        for state in ORDER {
            let group = rows
                .iter()
                .filter(|(_, check)| check.state == state)
                .cloned()
                .collect::<Vec<_>>();
            let hidden = filter == Filter::Attention
                && !self.show_others
                && matches!(state, CheckState::Pass | CheckState::Skipping);
            if group.is_empty() || hidden {
                continue;
            }
            let count = group.len();
            let entries = group
                .into_iter()
                .map(|(key, check)| self.render_row(key, check, theme, cx))
                .collect::<Vec<_>>();
            body.push(
                div()
                    .child(
                        div()
                            .mb(px(6.))
                            .mt(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .text_step(PX_12)
                            .text_color(theme.text_tertiary)
                            .child(state_label(state))
                            .child(
                                div()
                                    .text_step(PX_10)
                                    .text_color(theme.text_faint)
                                    .child(count.to_string()),
                            ),
                    )
                    .child(div().flex().flex_col().gap(px(2.)).children(entries))
                    .into_any_element(),
            );
        }
        if filter == Filter::Attention && counts.pass + counts.skipping > 0 {
            let open = self.show_others;
            let ink = theme.text;
            let others = describe_counts(Counts {
                pass: counts.pass,
                skipping: counts.skipping,
                ..Counts::default()
            })
            .unwrap_or_default();
            body.push(
                div()
                    .id("checks-others")
                    .named(Role::Button, SharedString::from(others.clone()))
                    .aria_expanded(open)
                    .mt(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(theme.stroke_separator)
                    .px(px(8.))
                    .pt(px(16.))
                    .text_step(PX_11)
                    .text_color(theme.text_tertiary)
                    .cursor_pointer()
                    .reachable(minicode_outline(theme))
                    .hover(move |button| button.text_color(ink))
                    .on_click(cx.listener(|checks, _, _, cx| {
                        checks.show_others = !checks.show_others;
                        cx.notify();
                    }))
                    .child(Icon::new(
                        if open {
                            HugeIcon::ChevronDown
                        } else {
                            HugeIcon::ChevronRight
                        },
                        px(12.),
                        theme.text_tertiary,
                    ))
                    .child(others)
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(8.))
            .children(body)
            .into_any_element()
    }

    fn render_filter(
        &self,
        filter: Filter,
        attention: usize,
        total: usize,
        failures: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let option = |value: Filter, label: &'static str, count: usize, cx: &mut Context<Self>| {
            let selected = filter == value;
            let disabled = value == Filter::Attention && attention == 0;
            let ink = theme.text;
            div()
                .id(SharedString::from(format!("checks-filter-{label}")))
                .named(
                    Role::Button,
                    SharedString::from(format!("{label}: {count}")),
                )
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(RADIUS_DESKTOP.sm)
                .px(px(10.))
                .py(px(4.))
                .text_step(PX_12)
                .map(|button| {
                    if selected {
                        button.bg(theme.accent_soft).text_color(theme.text)
                    } else {
                        button.text_color(theme.text_tertiary)
                    }
                })
                .when(disabled, |button| button.opacity(0.4))
                .when(!disabled && !selected, |button| {
                    button
                        .cursor_pointer()
                        .hover(move |button| button.text_color(ink))
                })
                .when(!disabled, |button| {
                    button
                        .reachable(minicode_outline(theme))
                        .on_click(cx.listener(move |checks, _, _, cx| {
                            checks.filter = value;
                            checks.show_others = false;
                            cx.notify();
                        }))
                })
                .child(label)
                .child(
                    div()
                        .font_features(minicode_ui::text::tabular_nums())
                        .text_color(theme.text_faint)
                        .child(count.to_string()),
                )
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .rounded(RADIUS_DESKTOP.md)
                    .border_1()
                    .border_color(theme.stroke_separator)
                    .bg(theme.fill_subtle)
                    .p(px(2.))
                    .child(option(Filter::Attention, "Needs attention", attention, cx))
                    .child(option(Filter::All, "All checks", total, cx)),
            )
            .child(
                div()
                    .text_step(PX_10)
                    .text_color(theme.text_faint)
                    .child(if failures { "Failures first" } else { "" }),
            )
            .into_any_element()
    }
}
