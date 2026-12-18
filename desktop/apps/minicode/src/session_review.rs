use gpui::{
    App, Context, FontWeight, IntoElement, ParentElement, Render, SharedString, Styled, WeakEntity,
    Window, div, prelude::*, px,
};
use minicode_connection::minicode_protocol::checkpoints::{
    CheckpointFile, CheckpointSelection, CheckpointStatus, CheckpointsKeep, CheckpointsUndo,
    FileSource, UndoBlock,
};
use minicode_connection::minicode_protocol::sessions::HostSession;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::file_icon::file_type_icon;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;

use crate::machine::Machine;
use crate::session_view::{SessionEvent, SessionView};
use crate::source_control::diff_view::grouped;
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};

const SHOWN_FILES: usize = 3;
const SHELL_X: f32 = 16.;
const SHELL_TOP: f32 = 4.;
const SHELL_BOTTOM: f32 = 8.;
const HEAD_GAP: f32 = 10.;
const HEAD_X: f32 = 12.;
const HEAD_Y: f32 = 10.;
const BADGE: f32 = 32.;
const BADGE_ICON: f32 = 16.;
const TITLE_TEXT: TextStep = PX_12;
const SMALL_TEXT: TextStep = PX_11;
const COUNTS_GAP: f32 = 6.;
const COUNTS_LIFT: f32 = 2.;
const BUTTON_HEIGHT: f32 = 28.;
const BUTTON_X: f32 = 10.;
const BUTTON_GAP: f32 = 2.;
const DISABLED: f32 = 0.35;
const LIST_Y: f32 = 4.;
const LIST_MAX: f32 = 256.;
const ROW_HEIGHT: f32 = 32.;
const ROW_GAP: f32 = 8.;
const ROW_X: f32 = 12.;
const FILE_ICON: f32 = 15.;
const PATH_TEXT: TextStep = PX_12;
const TOGGLE_GAP: f32 = 6.;
const TOGGLE_ICON: f32 = 14.;
const TAG_ALPHA: f32 = 0.8;
const FOLDER_SHRINK: f32 = 100.;
const UNDO_LOCKED: &str = "Undo is unavailable while another session is running in this project";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Keep,
    Undo,
}

pub fn undo_block_reason(file: &CheckpointFile) -> String {
    let relative = &file.relative;
    match file.undo_block {
        Some(UndoBlock::EditedOutside) => {
            format!("{relative} was edited outside this session between its edits")
        }
        Some(UndoBlock::ChangedOutside) => {
            format!("{relative} was edited after this session's last edit")
        }
        Some(UndoBlock::OtherSession) => {
            format!("another session's changes to {relative} are still under review")
        }
        Some(UndoBlock::InProgress) => format!("an edit of {relative} is still running"),
        Some(UndoBlock::ReviewOnly) => {
            format!("{relative} changed during the turn without an edit tool")
        }
        Some(UndoBlock::SharedWindow) => {
            "another session worked in this folder during the same turn".to_owned()
        }
        Some(UndoBlock::Unwatched) => {
            format!("{relative} was edited without a recorded original")
        }
        Some(UndoBlock::NoReceipt) => {
            format!("the agent didn't report what it wrote to {relative}")
        }
        Some(UndoBlock::NotSnapshotted) => format!("{relative} has no recorded original"),
        Some(UndoBlock::UnsupportedFs) => {
            format!("this file system can't swap {relative} atomically")
        }
        Some(UndoBlock::Unknown) | None => format!("{relative} can't be restored"),
    }
}

pub fn review_tag(file: &CheckpointFile) -> Option<&'static str> {
    if file.source == FileSource::Turn {
        Some("During turn")
    } else if file.edited_outside {
        Some("Edited outside")
    } else if file.changed_outside {
        Some("Edited since")
    } else if file.source == FileSource::Unwatched || file.undo_block == Some(UndoBlock::Unwatched)
    {
        Some("Capture incomplete")
    } else if matches!(
        file.undo_block,
        Some(UndoBlock::NoReceipt | UndoBlock::UnsupportedFs)
    ) {
        Some("Not undoable")
    } else {
        None
    }
}

pub fn undo_title(files: &[CheckpointFile], undo_locked: bool) -> String {
    if undo_locked {
        return UNDO_LOCKED.to_owned();
    }
    match files.iter().find(|file| !file.undoable) {
        Some(blocked) => format!("Undo is unavailable: {}", undo_block_reason(blocked)),
        None => "Undo all session changes".to_owned(),
    }
}

pub fn changed_title(count: usize) -> String {
    format!(
        "Changed {count} {}",
        if count == 1 { "file" } else { "files" }
    )
}

pub fn more_label(expanded: bool, hidden: usize) -> String {
    if expanded {
        "Show fewer files".to_owned()
    } else {
        format!(
            "Show {hidden} more {}",
            if hidden == 1 { "file" } else { "files" }
        )
    }
}

pub(crate) fn docked_shell() -> gpui::Div {
    div().px(px(SHELL_X)).pt(px(SHELL_TOP)).pb(px(SHELL_BOTTOM))
}

pub(crate) fn docked_card(theme: &Theme) -> gpui::Div {
    div()
        .overflow_hidden()
        .rounded(RADIUS_DESKTOP.xl)
        .border_1()
        .border_color(theme.stroke_control)
        .bg(theme.fill_subtle)
}

pub(crate) fn docked_slot(cards: impl IntoIterator<Item = gpui::AnyElement>) -> gpui::AnyElement {
    div()
        .debug_selector(|| "session-docked".to_owned())
        .flex()
        .flex_col()
        .children(cards)
        .into_any_element()
}

pub fn work_cwd(host: &HostSession) -> &str {
    host.session
        .worktree_cwd
        .as_deref()
        .unwrap_or(&host.session.cwd)
}

pub struct SessionReview {
    view: WeakEntity<SessionView>,
    machine: Machine,
    session_id: String,
    cwd: String,
    shown: bool,
    busy: bool,
    status: Option<CheckpointStatus>,
    expanded: bool,
    acting: Option<Act>,
    error: Option<String>,
    undo_locked: bool,
}

impl SessionReview {
    pub fn new(
        view: WeakEntity<SessionView>,
        machine: Machine,
        session_id: String,
        shown: bool,
    ) -> SessionReview {
        SessionReview {
            view,
            machine,
            session_id,
            cwd: String::new(),
            shown,
            busy: false,
            status: None,
            expanded: false,
            acting: None,
            error: None,
            undo_locked: false,
        }
    }

    pub fn set_undo_locked(&mut self, locked: bool, cx: &mut Context<SessionReview>) {
        if self.undo_locked != locked {
            self.undo_locked = locked;
            cx.notify();
        }
    }

    pub fn cwd(&self) -> &str {
        &self.cwd
    }

    pub fn sync(&mut self, host: &HostSession, cx: &mut Context<SessionReview>) {
        let busy = host.session.busy;
        let cwd = work_cwd(host).to_owned();
        let status = (!busy && !host.session.worktree_removed)
            .then(|| host.checkpoint.clone())
            .flatten();
        if (busy, &cwd, &status) == (self.busy, &self.cwd, &self.status) {
            return;
        }
        self.busy = busy;
        self.cwd = cwd;
        self.status = status;
        if self.files().len() <= SHOWN_FILES {
            self.expanded = false;
        }
        cx.notify();
    }

    fn files(&self) -> &[CheckpointFile] {
        self.status
            .as_ref()
            .map_or(&[][..], |status| status.files.as_slice())
    }

    pub(crate) fn refreshed(&mut self, status: CheckpointStatus, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.status = Some(status);
        if self.files().len() <= SHOWN_FILES {
            self.expanded = false;
        }
        cx.notify();
    }

    fn run(&mut self, act: Act, cx: &mut Context<SessionReview>) {
        if self.acting.is_some() {
            return;
        }
        self.acting = Some(act);
        self.error = None;
        let params = CheckpointSelection {
            session_id: self.session_id.clone(),
            cwd: self.cwd.clone(),
            relative: None,
            expected_revision: self
                .status
                .as_ref()
                .map(|status| status.revision.clone())
                .filter(|revision| !revision.is_empty()),
            app: None,
        };
        let request = match act {
            Act::Keep => self.machine.request::<CheckpointsKeep>(params, cx),
            Act::Undo => self.machine.request::<CheckpointsUndo>(params, cx),
        };
        cx.notify();
        cx.spawn(async move |review, cx| {
            let outcome = request.await;
            let _gone = review.update(cx, |review, cx| {
                review.acting = None;
                match outcome {
                    Ok(status) => review.status = Some(status),
                    Err(error) => review.error = Some(error.to_string()),
                }
                crate::source_control::resource::refresh(&review.machine, &review.cwd, false, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn open_diff(&self, path: Option<String>, cx: &mut Context<SessionReview>) {
        let cwd = self.cwd.clone();
        let _gone = self.view.update(cx, |_, cx| {
            cx.emit(SessionEvent::OpenSessionChanges { cwd, path })
        });
    }
}

fn button(
    id: &'static str,
    label: &'static str,
    title: String,
    enabled: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let (hover, ink) = (theme.fill_hover, theme.text);
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .named(gpui::Role::Button, label)
        .flex()
        .items_center()
        .h(px(BUTTON_HEIGHT))
        .px(px(BUTTON_X))
        .rounded(RADIUS_DESKTOP.sm)
        .text_step(SMALL_TEXT)
        .text_color(theme.text_tertiary)
        .tooltip(tooltip(title))
        .child(label)
        .when(!enabled, |button| button.opacity(DISABLED))
        .when(enabled, move |button| {
            button
                .reachable(minicode_outline(theme))
                .cursor_pointer()
                .hover(move |button| button.bg(hover).text_color(ink))
        })
}

pub fn change_label(file: &CheckpointFile) -> String {
    let name = file.relative.rsplit('/').next().unwrap_or(&file.relative);
    let folder = &file.relative[..file.relative.len() - name.len()];
    [folder, name, review_tag(file).unwrap_or_default()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .chain([
            format!("+{}", grouped(file.additions)),
            format!("-{}", grouped(file.deletions)),
        ])
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn change_path(relative: &str, theme: &Theme, cx: &App) -> impl IntoElement + use<> {
    let family = mono_family(cx);
    let name = relative.rsplit('/').next().unwrap_or(relative).to_owned();
    let folder = relative[..relative.len() - name.len()].to_owned();
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .font_family(family)
        .text_step(PATH_TEXT)
        .when(!folder.is_empty(), |path| {
            path.child(
                div()
                    .min_w_0()
                    .flex_shrink(FOLDER_SHRINK)
                    .truncate()
                    .text_color(theme.text_faint)
                    .child(folder),
            )
        })
        .child(div().min_w_0().flex_none().truncate().child(name))
}

pub(crate) fn diff_counts(file: &CheckpointFile, theme: &Theme) -> impl IntoElement + use<> {
    let tag = review_tag(file);
    let blocked = (!file.undoable).then(|| undo_block_reason(file));
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(ROW_GAP))
        .text_step(SMALL_TEXT)
        .font_weight(FontWeight::SEMIBOLD)
        .children(tag.map(|tag| {
            let tagged = div()
                .id(SharedString::from(format!("review-tag-{}", file.relative)))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.needs.opacity(TAG_ALPHA))
                .child(tag);
            match blocked {
                Some(reason) => tagged.tooltip(tooltip(reason)),
                None => tagged,
            }
        }))
        .child(
            div()
                .text_color(theme.done)
                .child(format!("+{}", grouped(file.additions))),
        )
        .child(
            div()
                .text_color(theme.failed)
                .child(format!("-{}", grouped(file.deletions))),
        )
}

impl Render for SessionReview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let error = self.error.clone().map(|error| {
            div()
                .id("session-review-error")
                .role(gpui::Role::Alert)
                .text_step(TITLE_TEXT)
                .text_color(theme.failed)
                .child(error)
        });
        if !self.shown
            || self.busy
            || cx
                .try_global::<crate::settings::appearance::Preferences>()
                .is_some_and(|prefs| !prefs.show_changes_card)
        {
            return div().into_any_element();
        }
        let files = self.files().to_vec();
        if files.is_empty() {
            return match error {
                Some(error) => div()
                    .px(px(SHELL_X))
                    .py(px(SHELL_BOTTOM))
                    .child(error)
                    .into_any_element(),
                None => div().into_any_element(),
            };
        }
        let enabled = self.acting.is_none();
        let undo_locked = self.undo_locked;
        let can_undo = !undo_locked && files.iter().all(|file| file.undoable);
        let (additions, deletions) = files.iter().fold((0, 0), |(a, d), file| {
            (a + file.additions, d + file.deletions)
        });
        let visible = if self.expanded {
            files.as_slice()
        } else {
            &files[..files.len().min(SHOWN_FILES)]
        };
        let hidden = files.len() - visible.len();
        let rows = visible.iter().map(|file| {
            let path = file.path.clone();
            let (hover, ink) = (theme.fill_subtle, theme.text);
            div()
                .id(SharedString::from(format!("review-file-{}", file.relative)))
                .debug_selector({
                    let selector = format!("review-file-{}", file.relative);
                    move || selector.clone()
                })
                .named(gpui::Role::Button, change_label(file))
                .reachable(minicode_outline(&theme))
                .flex()
                .h(px(ROW_HEIGHT))
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(ROW_GAP))
                .px(px(ROW_X))
                .text_color(theme.text_tertiary)
                .cursor_pointer()
                .hover(move |row| row.bg(hover).text_color(ink))
                .tooltip(tooltip(file.relative.clone()))
                .on_click(
                    cx.listener(move |review, _, _, cx| review.open_diff(Some(path.clone()), cx)),
                )
                .child(file_type_icon(
                    file.relative.rsplit('/').next().unwrap_or(&file.relative),
                    px(FILE_ICON),
                ))
                .child(change_path(&file.relative, &theme, cx))
                .child(diff_counts(file, &theme))
        });
        let review = {
            let (hover, ink) = (theme.fill_selected, theme.text);
            div()
                .id("session-review-review")
                .debug_selector(|| "session-review-review".to_owned())
                .named(gpui::Role::Button, "Review")
                .reachable(minicode_outline(&theme))
                .flex()
                .items_center()
                .h(px(BUTTON_HEIGHT))
                .px(px(BUTTON_X))
                .rounded(RADIUS_DESKTOP.sm)
                .border_1()
                .border_color(theme.stroke_control)
                .bg(theme.fill_hover)
                .text_step(SMALL_TEXT)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_secondary)
                .cursor_pointer()
                .hover(move |button| button.bg(hover).text_color(ink))
                .tooltip(tooltip("Review changes"))
                .on_click(cx.listener(|review, _, _, cx| review.open_diff(None, cx)))
                .child("Review")
        };
        let toggle = (files.len() > SHOWN_FILES).then(|| {
            let (hover, ink) = (theme.fill_subtle, theme.text_secondary);
            div()
                .id("session-review-more")
                .named(gpui::Role::Button, more_label(self.expanded, hidden))
                .reachable(minicode_outline(&theme))
                .aria_expanded(self.expanded)
                .debug_selector(|| "session-review-more".to_owned())
                .flex()
                .h(px(ROW_HEIGHT))
                .w_full()
                .items_center()
                .gap(px(TOGGLE_GAP))
                .border_t_1()
                .border_color(theme.stroke_separator)
                .px(px(ROW_X))
                .text_step(SMALL_TEXT)
                .text_color(theme.text_tertiary)
                .cursor_pointer()
                .hover(move |row| row.bg(hover).text_color(ink))
                .on_click(cx.listener(|review, _, _, cx| {
                    review.expanded = !review.expanded;
                    cx.notify();
                }))
                .child(Icon::new(
                    if self.expanded {
                        HugeIcon::ChevronDown
                    } else {
                        HugeIcon::ChevronRight
                    },
                    px(TOGGLE_ICON),
                    theme.text_tertiary,
                ))
                .child(more_label(self.expanded, hidden))
        });
        docked_shell()
            .debug_selector(|| "session-review".to_owned())
            .children(error.map(|error| error.pb(px(SHELL_BOTTOM))))
            .child(
                docked_card(&theme)
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(HEAD_GAP))
                            .px(px(HEAD_X))
                            .py(px(HEAD_Y))
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(px(BADGE))
                                    .rounded(RADIUS_DESKTOP.md)
                                    .bg(theme.fill_hover)
                                    .child(Icon::new(
                                        HugeIcon::FileDiff,
                                        px(BADGE_ICON),
                                        theme.text_tertiary,
                                    )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_step(TITLE_TEXT)
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_secondary)
                                            .child(changed_title(files.len())),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(COUNTS_GAP))
                                            .mt(px(-COUNTS_LIFT))
                                            .text_step(SMALL_TEXT)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(
                                                div()
                                                    .text_color(theme.done)
                                                    .child(format!("+{}", grouped(additions))),
                                            )
                                            .child(
                                                div()
                                                    .text_color(theme.failed)
                                                    .child(format!("-{}", grouped(deletions))),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(px(BUTTON_GAP))
                                    .child(
                                        button(
                                            "session-review-undo",
                                            "Undo",
                                            undo_title(&files, undo_locked),
                                            enabled && can_undo,
                                            &theme,
                                        )
                                        .when(
                                            enabled && can_undo,
                                            |button| {
                                                button.on_click(cx.listener(|review, _, _, cx| {
                                                    review.run(Act::Undo, cx)
                                                }))
                                            },
                                        ),
                                    )
                                    .child(
                                        button(
                                            "session-review-keep",
                                            "Keep",
                                            "Keep all session changes and dismiss this card"
                                                .to_owned(),
                                            enabled,
                                            &theme,
                                        )
                                        .when(
                                            enabled,
                                            |button| {
                                                button.on_click(cx.listener(|review, _, _, cx| {
                                                    review.run(Act::Keep, cx)
                                                }))
                                            },
                                        ),
                                    )
                                    .child(review),
                            ),
                    )
                    .child(
                        div()
                            .id("session-review-files")
                            .border_t_1()
                            .border_color(theme.stroke_separator)
                            .py(px(LIST_Y))
                            .when(self.expanded, |list| {
                                list.max_h(px(LIST_MAX)).overflow_y_scroll()
                            })
                            .children(rows),
                    )
                    .children(toggle),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn file(fields: serde_json::Value) -> CheckpointFile {
        let mut base = json!({ "path": "/p/src/app.rs", "relative": "src/app.rs", "status": "modified",
            "additions": 1200, "deletions": 3, "exact": true, "undoable": true });
        for (key, value) in fields.as_object().expect("fields") {
            base[key] = value.clone();
        }
        serde_json::from_value(base).expect("a synthetic checkpoint file")
    }

    #[test]
    fn a_changed_file_is_named_by_the_words_its_row_draws() {
        let nested = file(json!({ "relative": "src/main.ts", "additions": 1, "deletions": 1 }));
        assert_eq!(change_label(&nested), "src/ main.ts +1 -1");
        let outside = file(json!({
            "relative": "README.md",
            "additions": 2,
            "deletions": 2,
            "editedOutside": true,
        }));
        assert_eq!(change_label(&outside), "README.md Edited outside +2 -2");
        let large = file(json!({ "relative": "a/b/c.rs", "additions": 1200, "deletions": 0 }));
        assert_eq!(change_label(&large), "a/b/ c.rs +1,200 -0");
    }

    #[test]
    fn undo_names_the_first_file_that_blocks_it_or_the_lock() {
        let clean = file(json!({}));
        let blocked =
            file(json!({ "relative": "b.rs", "undoable": false, "undoBlock": "changed_outside" }));
        assert_eq!(
            undo_title(std::slice::from_ref(&clean), false),
            "Undo all session changes"
        );
        assert_eq!(
            undo_title(&[clean.clone(), blocked], false),
            "Undo is unavailable: b.rs was edited after this session's last edit"
        );
        assert_eq!(undo_title(&[clean], true), UNDO_LOCKED);
    }

    #[test]
    fn a_files_tag_says_what_limits_its_review_in_reacts_order() {
        assert_eq!(review_tag(&file(json!({}))), None);
        assert_eq!(
            review_tag(&file(json!({ "source": "turn", "editedOutside": true }))),
            Some("During turn"),
            "a turn-wide change outranks an outside edit"
        );
        assert_eq!(
            review_tag(&file(json!({ "changedOutside": true }))),
            Some("Edited since")
        );
        assert_eq!(
            review_tag(&file(
                json!({ "undoable": false, "undoBlock": "unwatched" })
            )),
            Some("Capture incomplete")
        );
        assert_eq!(
            review_tag(&file(
                json!({ "undoable": false, "undoBlock": "no_receipt" })
            )),
            Some("Not undoable")
        );
    }

    fn host(busy: bool, files: Vec<CheckpointFile>) -> HostSession {
        let mut value = serde_json::from_value::<HostSession>(json!({
            "projectId": "p1", "app": "minicode", "revision": 1, "status": "idle",
            "createdAt": 1, "updatedAt": 1,
            "session": { "id": "s-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
                "runtimeMode": "supervised", "title": "Edit", "cwd": "/p", "busy": busy, "blocks": [] },
        }))
        .expect("a synthetic session");
        value.checkpoint = Some(CheckpointStatus {
            files,
            revision: "r1".into(),
            ..CheckpointStatus::default()
        });
        value
    }

    #[gpui::test]
    fn the_changes_cards_actions_work_from_keyboard_focus(cx: &mut gpui::TestAppContext) {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.update(|cx| cx.set_global(theme));
        let runtime = minicode_connection::runtime().expect("test runtime");
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        let (review, cx) = cx.add_window_view(|_, _| {
            SessionReview::new(
                WeakEntity::new_invalid(),
                Machine {
                    machines,
                    id: minicode_connection::machines::MachineId("atlas".into()),
                },
                "s-1".into(),
                true,
            )
        });
        let files = ["a.rs", "b.rs", "c.rs", "d.rs"]
            .into_iter()
            .map(|relative| file(json!({"relative":relative, "path":format!("/p/{relative}")})))
            .collect();
        review.update(cx, |review, cx| review.sync(&host(false, files), cx));
        cx.update(|window, _| window.activate_window());
        cx.simulate_a11y_activation();
        let tab_to = |cx: &mut gpui::VisualTestContext, label: &str| {
            for _ in 0..30 {
                cx.update(|window, cx| {
                    window.focus_next(cx);
                    window.refresh();
                });
                cx.run_until_parked();
                if cx
                    .update(|window, _| minicode_ui::a11y::Tree::read(window))
                    .and_then(|tree| tree.focused())
                    .is_some_and(|control| control.name == label)
                {
                    return;
                }
            }
            panic!("Tab never reaches {label}");
        };
        let press = |cx: &mut gpui::VisualTestContext| {
            cx.simulate_keystrokes("enter");
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse("enter").expect("key"),
            });
            cx.run_until_parked();
        };
        tab_to(cx, "Show 1 more file");
        press(cx);
        assert!(cx.debug_bounds("review-file-d.rs").is_some());
        tab_to(cx, "Show fewer files");
        press(cx);
        assert!(cx.debug_bounds("review-file-d.rs").is_none());
        tab_to(cx, "Review");
        tab_to(
            cx,
            &change_label(&file(json!({"relative":"a.rs", "path":"/p/a.rs"}))),
        );
        for label in ["Keep", "Undo"] {
            tab_to(cx, label);
            review.update(cx, |review, _| review.error = None);
            press(cx);
            assert!(
                review.read_with(cx, |review, _| review.error.is_some()),
                "{label} attempts the checkpoint command"
            );
        }
    }

    #[gpui::test]
    fn the_card_folds_after_three_files_and_hides_while_a_turn_runs(cx: &mut gpui::TestAppContext) {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.update(|cx| cx.set_global(theme));
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        let (review, cx) = cx.add_window_view(move |_, _| {
            SessionReview::new(
                WeakEntity::new_invalid(),
                Machine {
                    machines,
                    id: minicode_connection::machines::MachineId("atlas".into()),
                },
                "s-1".into(),
                true,
            )
        });
        let files: Vec<CheckpointFile> = ["a.rs", "b.rs", "c.rs", "d.rs"]
            .into_iter()
            .map(|relative| file(json!({ "relative": relative, "path": format!("/p/{relative}") })))
            .collect();
        review.update(cx, |review, cx| {
            review.sync(&host(false, files.clone()), cx)
        });
        cx.run_until_parked();
        let drawn = |cx: &mut gpui::VisualTestContext| {
            [
                "review-file-a.rs",
                "review-file-b.rs",
                "review-file-c.rs",
                "review-file-d.rs",
            ]
            .into_iter()
            .filter(|selector| cx.debug_bounds(selector).is_some())
            .count()
        };
        assert_eq!(drawn(cx), 3, "three files show before the fold");
        assert!(cx.debug_bounds("session-review-more").is_some());
        review.update(cx, |review, cx| {
            review.expanded = true;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(drawn(cx), 4);
        review.update(cx, |review, cx| review.sync(&host(true, files), cx));
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("session-review").is_none(),
            "the card waits for the turn to settle"
        );
    }

    #[test]
    fn the_card_counts_files_and_what_the_fold_hides() {
        assert_eq!(changed_title(1), "Changed 1 file");
        assert_eq!(changed_title(4), "Changed 4 files");
        assert_eq!(more_label(false, 1), "Show 1 more file");
        assert_eq!(more_label(false, 3), "Show 3 more files");
        assert_eq!(more_label(true, 0), "Show fewer files");
        assert_eq!(grouped(1200), "1,200");
    }

    #[gpui::test]
    fn hiding_the_changes_card_keeps_its_review_available_when_shown_again(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::device::DeviceSettings;
        use crate::settings::appearance::Preferences;
        assert!(
            serde_json::from_str::<Preferences>("{}")
                .expect("missing display choice")
                .show_changes_card
        );
        let root = tempfile::tempdir().expect("synthetic display preferences");
        let prefs = Preferences {
            show_changes_card: false,
            ..Preferences::default()
        };
        prefs
            .save(&mut DeviceSettings::load(root.path()))
            .expect("save hidden card");
        cx.update(|cx| {
            Preferences::load(&DeviceSettings::load(root.path()))
                .expect("reload hidden card")
                .apply(cx)
        });
        let runtime = minicode_connection::runtime().expect("synthetic connection runtime");
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        let (review, cx) = cx.add_window_view(|_, _| {
            SessionReview::new(
                WeakEntity::new_invalid(),
                Machine {
                    machines,
                    id: minicode_connection::machines::MachineId("synthetic".into()),
                },
                "s-1".into(),
                true,
            )
        });
        review.update(cx, |review, cx| {
            review.sync(&host(false, vec![file(json!({}))]), cx)
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("session-review").is_none(),
            "the saved display choice hides the card"
        );
        assert_eq!(review.read_with(cx, |review, _| review.files().len()), 1);
        let prefs = Preferences {
            show_changes_card: true,
            ..prefs
        };
        prefs
            .save(&mut DeviceSettings::load(root.path()))
            .expect("show card");
        cx.update(|_, cx| {
            Preferences::load(&DeviceSettings::load(root.path()))
                .expect("reload visible card")
                .apply(cx)
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("session-review").is_some(),
            "showing the card restores the existing review without a feed event"
        );
    }
}
