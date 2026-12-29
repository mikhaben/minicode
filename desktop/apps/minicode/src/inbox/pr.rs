use minicode_ui::focus::{Reachable, minicode_outline};
use std::sync::Arc;

use gpui::{
    AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, div,
    prelude::FluentBuilder, px,
};
use minicode_app_client::rules::diff::unified::{UNIFIED_CONTEXT_DEFAULT, fold_unified_lines};
use minicode_app_client::rules::git_rules::pr_diff::{
    PrDiffFile, PrDiffMetaFile, PrDiffStatus, merge_pr_diff, parse_pr_patch,
};
use minicode_app_client::rules::inbox_checks::Overall;
use minicode_connection::minicode_protocol::inbox::{
    InboxDiff, InboxDiffGet, InboxDiffParams, InboxItem, InboxKind,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::icon::Icon;

use crate::inbox::actions::{PrActions, PrActionsEvent};
use crate::inbox::checks::{PrChecks, overall_mark};
use crate::inbox::detail::{CONTENT_WIDTH, DetailEvent, InboxDetail, Read, item_params};
use crate::machine::Machine;
use minicode_source_control::changes::spinner;
use minicode_source_control::diff_view::{DiffFileModel, DiffSummary, DiffView, FileLayout};
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_10, PX_11, PX_12, PX_13, TypeScaled};

pub const NO_FILE_CHANGES: &str = "No file changes";
pub const PATCH_TOO_LARGE: &str = "Patch unavailable because this change is too large";
pub const NO_TEXTUAL_DIFF: &str = "No textual diff";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrTab {
    Summary,
    Code,
    Checks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffMode {
    Hunks,
    Full,
}

fn message(text: String, theme: &Theme) -> AnyElement {
    div()
        .text_step(PX_13)
        .text_color(theme.text_tertiary)
        .child(text)
        .into_any_element()
}

pub fn shows_full_file(item: &InboxItem) -> bool {
    item.provider.as_str() == "github" && item.kind == InboxKind::Pr
}

fn is_github_pr(item: &InboxItem) -> bool {
    shows_full_file(item)
}

pub fn diff_model(file: &PrDiffFile, truncated: bool, full: bool) -> DiffFileModel {
    let label = match (&file.status, &file.previous_path) {
        (PrDiffStatus::Renamed, Some(previous)) if !previous.is_empty() => {
            format!("{previous} → {}", file.path)
        }
        _ => file.path.clone(),
    };
    let empty_message = (!file.binary && file.lines.is_empty()).then(|| {
        if truncated {
            PATCH_TOO_LARGE
        } else {
            NO_TEXTUAL_DIFF
        }
        .to_owned()
    });
    let context = if full {
        usize::MAX
    } else {
        UNIFIED_CONTEXT_DEFAULT
    };
    DiffFileModel {
        id: file.path.clone(),
        path: file.path.clone(),
        label,
        binary: file.binary,
        too_large: false,
        empty_message,
        additions: file.additions,
        deletions: file.deletions,
        blocks: Arc::new(fold_unified_lines(&file.lines, context)),
        lines: Arc::new(file.lines.clone()),
        can_stage: false,
        can_discard: false,
        can_stage_hunk: false,
    }
}

pub fn diff_models(diff: &InboxDiff, full: bool) -> Vec<DiffFileModel> {
    let meta = diff
        .files
        .iter()
        .map(|file| PrDiffMetaFile {
            path: file.path.clone(),
            additions: u64::try_from(file.additions).unwrap_or_default(),
            deletions: u64::try_from(file.deletions).unwrap_or_default(),
        })
        .collect::<Vec<_>>();
    merge_pr_diff(&meta, &parse_pr_patch(&diff.patch))
        .iter()
        .map(|file| diff_model(file, diff.truncated, full))
        .collect()
}

pub struct PrPane {
    pub tab: PrTab,
    pub mode: DiffMode,
    pub diff: Read<InboxDiff>,
    pub view: Entity<DiffView>,
    pub checks: Option<Entity<PrChecks>>,
    pub actions: Option<Entity<PrActions>>,
    diff_read: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl PrPane {
    pub fn new(item: &InboxItem, machine: Machine, cx: &mut Context<InboxDetail>) -> Option<Self> {
        if item.kind != InboxKind::Pr {
            return None;
        }
        let view = cx.new(|cx| {
            let mut view = DiffView::new();
            view.set_layout(FileLayout::Cards, cx);
            view
        });
        let mut subscriptions = Vec::new();
        let (checks, actions) =
            if is_github_pr(item) {
                let open = item.state.trim().eq_ignore_ascii_case("open");
                let checks = cx.new(|cx| {
                    PrChecks::new(
                        machine.clone(),
                        item.project_path.clone(),
                        item.repo.clone(),
                        item.number,
                        open,
                        cx,
                    )
                });
                subscriptions.push(cx.observe(&checks, |_, _, cx| cx.notify()));
                let actions = cx.new(|_| PrActions::new(machine, item.clone()));
                subscriptions.push(cx.subscribe(
                    &actions,
                    |detail, _, event: &PrActionsEvent, cx| match event {
                        PrActionsEvent::Changed(next) => {
                            detail.state.update(cx, |state, _| {
                                state
                                    .record_self_activity(next, minicode_app_core::clock::unix_ms())
                            });
                            detail.set_item(next.clone(), cx);
                            cx.emit(DetailEvent::ItemChanged(Box::new(next.clone())));
                        }
                    },
                ));
                (Some(checks), Some(actions))
            } else {
                (None, None)
            };
        Some(Self {
            tab: PrTab::Summary,
            mode: DiffMode::Hunks,
            diff: Read::default(),
            view,
            checks,
            actions,
            diff_read: None,
            _subscriptions: subscriptions,
        })
    }
}

impl InboxDetail {
    pub fn pr(&self) -> Option<&PrPane> {
        self.pr.as_ref()
    }

    pub fn select_tab(&mut self, tab: PrTab, cx: &mut Context<Self>) {
        let Some(pr) = &mut self.pr else {
            return;
        };
        let restart = tab == PrTab::Code && pr.tab != PrTab::Code;
        let first = pr
            .diff
            .data
            .as_ref()
            .and_then(|diff| diff.files.first())
            .map(|file| file.path.clone());
        pr.tab = tab;
        if tab == PrTab::Code {
            pr.view.update(cx, |view, cx| {
                if restart {
                    view.reset_review(cx);
                    if let Some(first) = first {
                        view.toggle(&first, cx);
                    }
                } else {
                    view.set_focus(None, cx);
                }
            });
        }
        let read = tab == PrTab::Code
            && pr.diff.data.is_none()
            && (pr.diff_read.is_none() || pr.diff.error.is_some());
        if read {
            self.read_diff(cx);
        }
        cx.notify();
    }

    pub fn set_diff_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        let Some(pr) = &mut self.pr else {
            return;
        };
        if pr.mode == mode {
            return;
        }
        pr.mode = mode;
        self.read_diff(cx);
    }

    pub(super) fn reload_pr(&mut self, cx: &mut Context<Self>) {
        let Some(pr) = &self.pr else {
            return;
        };
        if let Some(checks) = &pr.checks {
            checks.update(cx, |checks, cx| checks.refresh(cx));
        }
        if pr.tab == PrTab::Code || pr.diff.data.is_some() {
            self.read_diff(cx);
        }
    }

    pub(super) fn sync_pr_item(&mut self, cx: &mut Context<Self>) {
        let Some(pr) = &self.pr else {
            return;
        };
        let item = self.item.clone();
        let (base, head) = self.branch_refs();
        let open = item.state.trim().eq_ignore_ascii_case("open");
        if let Some(checks) = &pr.checks {
            checks.update(cx, |checks, _| checks.set_open(open));
        }
        if let Some(actions) = &pr.actions {
            actions.update(cx, |actions, cx| actions.set_item(item, base, head, cx));
        }
    }

    pub(super) fn read_diff(&mut self, cx: &mut Context<Self>) {
        let machine = self.state.read(cx).machine().clone();
        let full = self.full_file();
        let key = format!("{}:{full}", self.cache_key);
        let (cached, fresh) = self.state.update(cx, |state, _| {
            let fresh = self.context.panel && state.diffs.fresh(&key);
            (state.diffs.recall(&key), fresh)
        });
        if let Some(diff) = cached.clone() {
            self.take_diff(diff, full, cx);
        }
        let request = if fresh {
            Task::ready(Ok(cached.clone().expect("a fresh diff is cached")))
        } else {
            machine.request::<InboxDiffGet>(
                InboxDiffParams {
                    provider: self.item.provider,
                    item: item_params(&self.item),
                    full_context: shows_full_file(&self.item).then_some(full),
                    max_age_ms: self.context.panel.then_some(30_000),
                },
                cx,
            )
        };
        let Some(pr) = &mut self.pr else {
            return;
        };
        pr.diff.loading = cached.is_none();
        if cached.is_none() {
            pr.diff.data = None;
        }
        pr.diff.error = None;
        pr.diff_read = Some(cx.spawn(async move |detail, cx| {
            let answer = request.await;
            let _ = detail.update(cx, |detail, cx| {
                let Some(pr) = &mut detail.pr else {
                    return;
                };
                pr.diff.loading = false;
                match answer {
                    Ok(diff) => {
                        if !fresh {
                            detail
                                .state
                                .update(cx, |state, _| state.diffs.remember(key, diff.clone()));
                        }
                        detail.take_diff(diff, full, cx);
                    }
                    Err(error) if pr.diff.data.is_none() => pr.diff.error = Some(error.to_string()),
                    Err(_) => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn take_diff(&mut self, diff: InboxDiff, full: bool, cx: &mut Context<Self>) {
        let Some(pr) = &mut self.pr else {
            return;
        };
        let files = diff_models(&diff, full);
        let first = files.first().map(|file| file.id.clone());
        let summary = DiffSummary {
            file_count: Some(files.len()),
            totals: Some((
                u64::try_from(diff.additions).unwrap_or_default(),
                u64::try_from(diff.deletions).unwrap_or_default(),
            )),
            notice: None,
            truncated: diff.truncated,
        };
        pr.view.update(cx, |view, cx| {
            view.set_files(files, cx);
            view.set_summary(summary, cx);
            view.collapse_all(cx);
            if let Some(first) = first {
                view.toggle(&first, cx);
            }
        });
        pr.diff.data = Some(diff);
        pr.diff.error = None;
    }

    fn full_file(&self) -> bool {
        shows_full_file(&self.item) && self.pr.as_ref().is_some_and(|pr| pr.mode == DiffMode::Full)
    }

    pub(super) fn render_pr_actions(&self) -> Option<AnyElement> {
        let actions = self.pr.as_ref()?.actions.as_ref()?;
        Some(actions.clone().into_any_element())
    }

    pub(super) fn render_pr_tabs(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pr = self.pr.as_ref()?;
        let gitlab = self.item.provider.as_str() == "gitlab";
        let tab = |id: &'static str, label: &'static str, value: PrTab, cx: &mut Context<Self>| {
            let selected = pr.tab == value;
            let ink = theme.text;
            div()
                .id(id)
                .named(Role::Tab, label)
                .relative()
                .flex()
                .h(px(36.))
                .items_center()
                .gap(px(6.))
                .text_step(PX_12)
                .cursor_pointer()
                .map(|tab| {
                    if selected {
                        tab.text_color(theme.text)
                    } else {
                        tab.text_color(theme.text_tertiary)
                            .hover(move |tab| tab.text_color(ink))
                    }
                })
                .reachable(minicode_outline(theme))
                .on_click(cx.listener(move |detail, _, _, cx| detail.select_tab(value, cx)))
                .child(label)
                .when(selected, |tab| {
                    tab.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(2.))
                            .bg(theme.text),
                    )
                })
        };
        let checks = pr.checks.as_ref().map(|checks| {
            let (overall, description) = checks.read(cx).overall();
            let (icon, ink) = overall_mark(&overall, theme);
            let mark = match overall {
                Overall::Loading | Overall::Pending => spinner("pr-checks-tab-mark", 14., ink),
                _ => Icon::new(icon, px(14.), ink).into_any_element(),
            };
            tab("pr-tab-checks", "Checks", PrTab::Checks, cx)
                .tooltip(minicode_ui::tooltip::tooltip(format!(
                    "Checks: {description}"
                )))
                .child(
                    div()
                        .id("pr-checks-status")
                        .flex()
                        .items_center()
                        .named(
                            Role::Image,
                            SharedString::from(format!("Checks: {description}")),
                        )
                        .child(mark),
                )
                .when_some(
                    match overall {
                        Overall::Fail(failed) => Some(failed),
                        _ => None,
                    },
                    |tab, failed| {
                        tab.child(
                            div()
                                .font_features(minicode_ui::text::tabular_nums())
                                .text_color(ink)
                                .child(failed.to_string()),
                        )
                    },
                )
        });
        let mode = pr.mode;
        let toggle = (pr.tab == PrTab::Code && shows_full_file(&self.item)).then(|| {
            let option = |id: &'static str,
                          label: &'static str,
                          value: DiffMode,
                          cx: &mut Context<Self>| {
                let selected = mode == value;
                let hover = theme.text_secondary;
                div()
                    .id(id)
                    .named(Role::Button, label)
                    .rounded(RADIUS_DESKTOP.xs)
                    .px(px(10.))
                    .py(px(4.))
                    .text_step(PX_11)
                    .line_height(px(11.))
                    .cursor_pointer()
                    .map(|button| {
                        if selected {
                            button.bg(theme.fill_selected).text_color(theme.text)
                        } else {
                            button
                                .text_color(theme.text_tertiary)
                                .hover(move |button| button.text_color(hover))
                        }
                    })
                    .reachable(minicode_outline(theme))
                    .on_click(cx.listener(move |detail, _, _, cx| detail.set_diff_mode(value, cx)))
                    .child(label)
            };
            div()
                .ml_auto()
                .flex()
                .items_center()
                .rounded(RADIUS_DESKTOP.sm)
                .border_1()
                .border_color(theme.stroke_control)
                .bg(theme.fill_subtle)
                .p(px(2.))
                .child(option("diff-mode-hunks", "Hunks", DiffMode::Hunks, cx))
                .child(option("diff-mode-full", "Full file", DiffMode::Full, cx))
        });
        Some(
            div()
                .flex()
                .h(px(36.))
                .items_center()
                .gap(px(16.))
                .child(
                    div()
                        .id("pr-tabs")
                        .named(
                            Role::TabList,
                            if gitlab {
                                "Merge request sections"
                            } else {
                                "Pull request sections"
                            },
                        )
                        .flex()
                        .h_full()
                        .items_stretch()
                        .gap(px(16.))
                        .child(tab("pr-tab-summary", "Summary", PrTab::Summary, cx))
                        .child(
                            tab("pr-tab-code", "Code", PrTab::Code, cx).when_some(
                                self.context
                                    .panel
                                    .then(|| pr.diff.data.as_ref().map(|diff| diff.files.len()))
                                    .flatten()
                                    .filter(|count| *count > 0),
                                |tab, count| {
                                    tab.child(
                                        div()
                                            .rounded_full()
                                            .bg(theme.fill_control)
                                            .px(px(6.))
                                            .py(px(2.))
                                            .text_step(PX_10)
                                            .font_features(minicode_ui::text::tabular_nums())
                                            .text_color(theme.text_tertiary)
                                            .child(count.to_string()),
                                    )
                                },
                            ),
                        )
                        .children(checks),
                )
                .children(toggle)
                .into_any_element(),
        )
    }

    pub(super) fn pr_tab(&self) -> PrTab {
        self.pr.as_ref().map_or(PrTab::Summary, |pr| pr.tab)
    }

    pub(super) fn render_code(
        &self,
        labels: Option<impl IntoElement>,
        theme: &Theme,
    ) -> AnyElement {
        let Some(pr) = &self.pr else {
            return div().into_any_element();
        };
        let body = if pr.diff.loading {
            div()
                .flex()
                .justify_center()
                .py(px(40.))
                .child(spinner("pr-diff-loading", 16., theme.text_faint))
                .into_any_element()
        } else if let Some(error) = &pr.diff.error {
            message(error.clone(), theme)
        } else if pr.diff.data.is_none() {
            message(NO_FILE_CHANGES.to_owned(), theme)
        } else {
            div()
                .flex_1()
                .min_h_0()
                .child(pr.view.clone())
                .into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .mx_auto()
            .w_full()
            .max_w(px(CONTENT_WIDTH))
            .flex()
            .flex_col()
            .gap(px(20.))
            .px(px(if self.context.panel { 16. } else { 32. }))
            .py(px(20.))
            .children(labels)
            .child(body)
            .into_any_element()
    }

    pub(super) fn render_checks(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let checks = self.pr.as_ref()?.checks.as_ref()?;
        Some(checks.update(cx, |checks, cx| checks.render_body(theme, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_app_client::rules::unified_line::UnifiedLineKind;
    use minicode_connection::minicode_protocol::inbox::DiffFile;

    fn diff(patch: &str, truncated: bool) -> InboxDiff {
        InboxDiff {
            additions: 3,
            deletions: 1,
            files: vec![
                DiffFile {
                    path: "src/a.ts".into(),
                    additions: 2,
                    deletions: 1,
                },
                DiffFile {
                    path: "src/new.ts".into(),
                    additions: 1,
                    deletions: 0,
                },
            ],
            patch: patch.into(),
            truncated,
        }
    }

    const PATCH: &str = "diff --git a/src/old.ts b/src/a.ts\nsimilarity index 80%\nrename from src/old.ts\nrename to src/a.ts\n--- a/src/old.ts\n+++ b/src/a.ts\n@@ -1,9 +1,10 @@\n l1\n l2\n l3\n l4\n-old\n+new\n+more\n l6\n l7\n l8\n l9\n";

    #[test]
    fn pr_diff_models_label_renames_and_fold_context_unless_full_file() {
        let models = diff_models(&diff(PATCH, false), false);
        let renamed = models
            .iter()
            .find(|model| model.path == "src/a.ts")
            .expect("renamed file");
        assert_eq!(renamed.label, "src/old.ts → src/a.ts");
        assert_eq!(renamed.empty_message, None);
        let folded = |model: &DiffFileModel| {
            model
                .blocks
                .iter()
                .filter(|block| {
                    matches!(
                        block,
                        minicode_app_client::rules::diff::unified::UnifiedBlock::Fold { .. }
                    )
                })
                .count()
        };
        assert!(folded(renamed) > 0);
        let full = diff_models(&diff(PATCH, false), true);
        let whole = full
            .iter()
            .find(|model| model.path == "src/a.ts")
            .expect("renamed file");
        assert_eq!(folded(whole), 0);
        assert!(
            whole
                .lines
                .iter()
                .any(|line| line.kind == UnifiedLineKind::Add)
        );
    }

    #[test]
    fn files_without_lines_say_why_the_patch_is_missing() {
        let truncated = diff_models(&diff("", true), false);
        assert_eq!(truncated.len(), 2);
        assert!(
            truncated
                .iter()
                .all(|model| model.empty_message.as_deref() == Some(PATCH_TOO_LARGE))
        );
        let plain = diff_models(&diff("", false), false);
        assert!(
            plain
                .iter()
                .all(|model| model.empty_message.as_deref() == Some(NO_TEXTUAL_DIFF))
        );
    }
}
