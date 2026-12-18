use gpui::{
    AnyElement, App, Context, EventEmitter, IntoElement, Render, Role, SharedString, Window, div,
    prelude::*, px,
};
use jiff::tz::TimeZone;
use minicode_app_client::rules::collation::locale_compare;
use minicode_app_client::rules::time::{AgoStyle, format_ago};
use minicode_connection::machines::MachineId;
use minicode_minibot_logic::rules::agent_reports::session_tone;
use minicode_theme::MiniTokens;
use minicode_ui::LucideIcon;
use minicode_ui::dates::system_dates;
use minicode_ui::focus::{TracksButton, tab_stop};

use super::cells::{Size, Tone, actions, button, cell, cell_text, cells, choice, note};
use super::dialog;
use super::ui::caption;
use crate::mascot;
use crate::pressable::Pressable;
use crate::states::{Mood, PanelShape, StatePanel, rows_skeleton, shaped_state_panel};
use minicode_app_client::rules::settings::{auto_archive_choices, auto_archive_label};
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_13, TextStep, TypeScaled};

pub const NOTHING_ARCHIVED: &str = "Nothing archived";
pub const UNTITLED: &str = "Untitled";
const FACE: f32 = 36.;
const SKELETON_ROWS: usize = 2;
const CAPTION_SIZE: TextStep = PX_13;

#[derive(Clone, Debug)]
pub struct ArchivedChat {
    pub machine: MachineId,
    pub project_id: String,
    pub session_id: String,
    pub title: String,
    pub fresh: bool,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveGroup {
    pub machine: MachineId,
    pub name: String,
    pub loaded: bool,
    pub error: Option<String>,
    waiting: Vec<String>,
}

impl ArchiveGroup {
    pub fn new(machine: MachineId, name: String) -> Self {
        Self {
            machine,
            name,
            loaded: false,
            error: None,
            waiting: Vec::new(),
        }
    }

    pub fn restart(&mut self) {
        self.loaded = false;
        self.error = None;
        self.waiting.clear();
    }

    pub fn expect(&mut self, projects: Vec<String>) {
        self.loaded = projects.is_empty();
        self.waiting = projects;
    }

    pub(super) fn reconcile_projects(&mut self, projects: &[String], added: &[String]) {
        self.waiting.retain(|id| projects.contains(id));
        self.waiting.extend(added.iter().cloned());
        self.loaded = self.waiting.is_empty();
    }

    pub fn listed(&mut self, project_id: &str) {
        self.waiting.retain(|waiting| waiting != project_id);
        self.loaded = self.waiting.is_empty();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArchiveOp {
    Restore,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct OpKey {
    pub machine: MachineId,
    pub session_id: String,
    pub op: ArchiveOp,
}

impl OpKey {
    pub fn of(chat: &ArchivedChat, op: ArchiveOp) -> Self {
        Self {
            machine: chat.machine.clone(),
            session_id: chat.session_id.clone(),
            op,
        }
    }

    fn selector(&self) -> String {
        let op = match self.op {
            ArchiveOp::Restore => "restore",
            ArchiveOp::Delete => "delete",
        };
        format!("retry-{op}-{}", self.session_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpState {
    Pending,
    Failed(String),
    Uncertain(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AfterRead {
    #[default]
    Loading,
    Ready,
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArchiveAfter {
    pub read: AfterRead,
    pub online: bool,
    pub saving: Option<Option<u32>>,
    pub save_error: Option<String>,
}

#[derive(Clone, Debug)]
pub enum ArchiveEvent {
    After {
        machine: MachineId,
        days: Option<u32>,
    },
    RetryAfter,
    Restore(ArchivedChat),
    Delete(Vec<ArchivedChat>),
    Retry {
        key: OpKey,
        command_id: String,
    },
}

pub struct Archives {
    pub machine: MachineId,
    pub days: Option<u32>,
    pub after: ArchiveAfter,
    pub groups: Vec<ArchiveGroup>,
    pub chats: Vec<ArchivedChat>,
    pub operations: std::collections::HashMap<OpKey, OpState>,
    pub error: Option<String>,
    pub dialog: Option<ArchiveDialog>,
    pub open: Option<OpenArchived>,
}

pub const WAITING: &str = "Waiting for the machine…";
pub const MAY_HAVE_COMPLETED: &str = "This action may have completed. Retry to confirm.";
pub const AFTER_TITLE: &str = "Archive finished sub-agents after";
pub const DELETE_ALL: &str = "Delete all archived";
pub const DELETE_ALL_TITLE: &str = "Delete all archived chats?";
pub const DELETE_ALL_BODY: &str = "They’re gone for good. This can’t be undone.";
pub const DELETE_ALL_YES: &str = "Delete all";
pub const DELETE_TITLE: &str = "Delete archived conversations?";
pub const DELETE_BODY: &str =
    "This permanently deletes the captured conversations and their attached descendants";
pub const DELETE_YES: &str = "Delete";

#[derive(Clone, Debug)]
pub enum ArchiveDialog {
    After,
    Delete(Vec<ArchivedChat>),
    DeleteAll(Vec<ArchivedChat>),
}

impl EventEmitter<ArchiveEvent> for Archives {}

pub type OpenArchived = std::rc::Rc<dyn Fn(&ArchivedChat, &mut Window, &mut App)>;

impl Archives {
    pub fn new(machine: MachineId, name: String, days: Option<u32>) -> Self {
        Self {
            groups: vec![ArchiveGroup::new(machine.clone(), name)],
            machine,
            days,
            after: ArchiveAfter::default(),
            chats: Vec::new(),
            operations: Default::default(),
            error: None,
            dialog: None,
            open: None,
        }
    }

    fn machine_name(&self) -> String {
        self.groups
            .iter()
            .find(|group| group.machine == self.machine)
            .map_or_else(|| self.machine.0.clone(), |group| group.name.clone())
    }

    pub fn after_note(&self) -> Option<String> {
        let name = self.machine_name();
        match &self.after.read {
            _ if self.after.saving.is_some() => Some("Saving…".to_owned()),
            AfterRead::Failed(message) => Some(message.clone()),
            _ if !self.after.online => Some(format!("{name} is offline")),
            AfterRead::Loading => Some("Loading…".to_owned()),
            AfterRead::Ready => None,
        }
    }

    fn after_row(&self, look: &MiniTokens, cx: &mut Context<Self>) -> AnyElement {
        let after = &self.after;
        let value = after.saving.unwrap_or(self.days);
        let known = after.saving.is_some() || after.read == AfterRead::Ready;
        let editable = after.online && after.saving.is_none() && after.read == AfterRead::Ready;
        let mut row = cell("archive-after", look).child(cell_text(
            AFTER_TITLE,
            self.after_note().map(SharedString::from),
            look,
        ));
        if matches!(after.read, AfterRead::Failed(_)) {
            row = row.child(
                button(
                    "archive-after-retry",
                    "Retry",
                    None,
                    (Tone::Quiet, Size::Small),
                    true,
                    look,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(ArchiveEvent::RetryAfter))),
            );
        }
        if editable {
            row = row.child(
                choice(
                    "archive-after-choice",
                    format!("{AFTER_TITLE}: {}", auto_archive_label(value)),
                    auto_archive_label(value),
                    true,
                    look,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.dialog = Some(ArchiveDialog::After);
                    cx.notify();
                })),
            );
        } else if known {
            row = row.child(
                div()
                    .id("archive-after-value")
                    .debug_selector(|| "archive-after-value".to_owned())
                    .flex_none()
                    .text_color(look.ink)
                    .child(auto_archive_label(value)),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(cells([row], look))
            .children(after.save_error.as_ref().map(|error| {
                note(format!("Not saved: {error}"), look)
                    .id("archive-after-error")
                    .debug_selector(|| "archive-after-error".to_owned())
            }))
            .into_any_element()
    }

    fn outcome(
        &self,
        key: &OpKey,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let line = |text: String, color| {
            div()
                .px_2()
                .text_step(CAPTION_SIZE)
                .text_color(color)
                .child(text)
        };
        Some(match self.operations.get(key)? {
            OpState::Pending => line(WAITING.to_owned(), look.ink3).into_any_element(),
            OpState::Failed(message) => line(message.clone(), look.attn).into_any_element(),
            OpState::Uncertain(command_id) => {
                let retry = ArchiveEvent::Retry {
                    key: key.clone(),
                    command_id: command_id.clone(),
                };
                line(MAY_HAVE_COMPLETED.to_owned(), look.attn)
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        button(
                            key.selector(),
                            "Retry action",
                            None,
                            (Tone::Quiet, Size::Small),
                            true,
                            look,
                        )
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(retry.clone()))),
                    )
                    .into_any_element()
            }
        })
    }

    fn outcomes(
        &self,
        chat_keys: &[OpKey],
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        chat_keys
            .iter()
            .filter_map(|key| self.outcome(key, look, cx))
            .collect()
    }

    pub fn group_mut(&mut self, machine: &MachineId) -> Option<&mut ArchiveGroup> {
        self.groups
            .iter_mut()
            .find(|group| group.machine == *machine)
    }

    fn rows<'a>(&'a self, machine: &'a MachineId) -> impl Iterator<Item = &'a ArchivedChat> {
        self.chats
            .iter()
            .filter(move |chat| chat.machine == *machine)
    }

    fn group(
        &self,
        group: &ArchiveGroup,
        look: &MiniTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows: Vec<ArchivedChat> = self.rows(&group.machine).cloned().collect();
        let now = jiff::Timestamp::now().as_millisecond();
        let tz = TimeZone::system();
        let text = system_dates();
        let machine = group.machine.0.clone();
        let mut section = div()
            .id(format!("archives-{machine}"))
            .debug_selector(move || format!("archives-{machine}"))
            .flex()
            .flex_col()
            .gap_2()
            .child(caption(group.name.clone(), look))
            .children(group.error.clone().map(|error| note(error, look)));
        if !group.loaded {
            section = section.child(rows_skeleton(
                look,
                "archives-loading",
                format!("Loading archives on {}", group.name),
                SKELETON_ROWS,
            ));
        } else if rows.is_empty() {
            section = section.child(nothing_archived(look, true));
        }
        let mut cells_rows = Vec::new();
        for chat in &rows {
            let keys = [
                OpKey::of(chat, ArchiveOp::Restore),
                OpKey::of(chat, ArchiveOp::Delete),
            ];
            let outcomes = self.outcomes(&keys, look, cx);
            let restore = chat.clone();
            let delete = chat.clone();
            let title = if chat.title.is_empty() {
                UNTITLED.to_owned()
            } else {
                chat.title.clone()
            };
            let hover =
                SharedString::from(format!("archived-{}-{}", chat.machine.0, chat.session_id));
            let restore_focus = tab_stop(
                format!("restore-{}-{}", chat.machine.0, chat.session_id),
                window,
                cx,
            );
            let delete_focus = tab_stop(
                format!("delete-{}-{}", chat.machine.0, chat.session_id),
                window,
                cx,
            );
            let open_id = format!("open-{}-{}", chat.machine.0, chat.session_id);
            let open_focus = tab_stop(open_id.clone(), window, cx);
            let focused = open_focus.is_focused(window)
                || restore_focus.is_focused(window)
                || delete_focus.is_focused(window);
            let open = self.open.clone();
            let opened = chat.clone();
            cells_rows.push(
                cell(hover.clone(), look)
                    .group(hover.clone())
                    .flex_wrap()
                    .child(mascot::task_face(
                        session_tone(&chat.session_id),
                        px(FACE),
                        look,
                    ))
                    .child(
                        div()
                            .id(SharedString::from(open_id.clone()))
                            .debug_selector(move || open_id.clone())
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .named(Role::Button, title.clone())
                            .pressable(look)
                            .track_button(&open_focus)
                            .on_click(move |_, window, cx| {
                                if let Some(open) = &open {
                                    open(&opened, window, cx);
                                }
                            })
                            .child(cell_text(
                                title,
                                Some(
                                    format_ago(chat.updated_at, now, AgoStyle::Worded, &tz, &*text)
                                        .into(),
                                ),
                                look,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .opacity(if focused { 1. } else { 0. })
                            .group_hover(hover, |acts| acts.opacity(1.))
                            .child(
                                button(
                                    format!("restore-{}-{}", chat.machine.0, chat.session_id),
                                    "Restore",
                                    None,
                                    (Tone::Quiet, Size::Small),
                                    chat.fresh,
                                    look,
                                )
                                .when(chat.fresh, |button| button.track_button(&restore_focus))
                                .on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        if restore.fresh {
                                            cx.emit(ArchiveEvent::Restore(restore.clone()));
                                        }
                                    },
                                )),
                            )
                            .child(
                                button(
                                    format!("delete-{}-{}", chat.machine.0, chat.session_id),
                                    "Delete",
                                    None,
                                    (Tone::Ghost, Size::Small),
                                    chat.fresh,
                                    look,
                                )
                                .when(chat.fresh, |button| button.track_button(&delete_focus))
                                .children(minicode_ui::locator::locator(
                                    cx,
                                    minicode_ui::locator::Target::Press,
                                    Some(
                                        format!("delete-{}-{}", chat.machine.0, chat.session_id)
                                            .into(),
                                    ),
                                    "Delete".into(),
                                ))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if delete.fresh {
                                            this.dialog =
                                                Some(ArchiveDialog::Delete(vec![delete.clone()]));
                                            cx.notify();
                                        }
                                    },
                                )),
                            ),
                    )
                    .when(!outcomes.is_empty(), |row| {
                        row.child(div().w_full().flex().flex_col().children(outcomes))
                    }),
            );
        }
        if !cells_rows.is_empty() {
            section = section.child(cells(cells_rows, look));
        }
        let mut gone: Vec<OpKey> = self
            .operations
            .keys()
            .filter(|key| {
                key.machine == group.machine
                    && !rows.iter().any(|chat| chat.session_id == key.session_id)
            })
            .cloned()
            .collect();
        gone.sort_by(|a, b| locale_compare(&a.session_id, &b.session_id));
        section = section.children(self.outcomes(&gone, look, cx));
        if rows.len() > 1 {
            let all = rows.clone();
            let fresh = rows.iter().all(|chat| chat.fresh);
            section = section.child(
                actions().child(
                    button(
                        format!("delete-all-archived-{}", group.machine.0),
                        DELETE_ALL,
                        None,
                        (Tone::Danger, Size::Small),
                        fresh,
                        look,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if all.iter().all(|chat| chat.fresh) {
                            this.dialog = Some(ArchiveDialog::DeleteAll(all.clone()));
                            cx.notify();
                        }
                    })),
                ),
            );
        }
        section.into_any_element()
    }

    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.dialog.take().is_some();
        cx.notify();
        open
    }

    fn dialog_view(
        &self,
        look: &MiniTokens,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let card = match self.dialog.as_ref()? {
            ArchiveDialog::After => {
                let value = self.after.saving.unwrap_or(self.days);
                let choices = auto_archive_choices(value);
                let picks = choices
                    .iter()
                    .map(|days| dialog::Pick {
                        id: format!("archive-after-{days:?}").into(),
                        label: auto_archive_label(*days).into(),
                        note: None,
                        selected: *days == value,
                    })
                    .collect();
                let entity = cx.entity();
                dialog::choice(
                    "archive-after-dialog",
                    AFTER_TITLE,
                    picks,
                    look,
                    std::rc::Rc::new(move |index, _, cx| {
                        let days = choices[index];
                        entity.update(cx, |this, cx| {
                            this.dialog = None;
                            if days != value {
                                cx.emit(ArchiveEvent::After {
                                    machine: this.machine.clone(),
                                    days,
                                });
                            }
                            cx.notify();
                        });
                    }),
                    cx.listener(|this, _, _, cx| {
                        this.dismiss_dialog(cx);
                    }),
                )
            }
            ArchiveDialog::Delete(chats) | ArchiveDialog::DeleteAll(chats) => {
                let all = matches!(self.dialog, Some(ArchiveDialog::DeleteAll(_)));
                let machine = chats
                    .first()
                    .and_then(|chat| {
                        self.groups
                            .iter()
                            .find(|group| group.machine == chat.machine)
                    })
                    .map_or_else(|| self.machine_name(), |group| group.name.clone());
                let confirm = if all {
                    dialog::Confirm {
                        title: DELETE_ALL_TITLE.into(),
                        body: DELETE_ALL_BODY.into(),
                        yes: DELETE_ALL_YES.into(),
                        danger: true,
                        error: None,
                    }
                } else {
                    dialog::Confirm {
                        title: DELETE_TITLE.into(),
                        body: format!("{DELETE_BODY} on {machine}."),
                        yes: DELETE_YES.into(),
                        danger: true,
                        error: None,
                    }
                };
                dialog::confirm(
                    dialog::Ids {
                        card: "delete-archives-dialog",
                        cancel: "cancel-delete-archives",
                        yes: "confirm-delete-archives",
                    },
                    &confirm,
                    look,
                    cx.listener(|this, _, _, cx| {
                        this.dismiss_dialog(cx);
                    }),
                    cx.listener(|this, _, _, cx| {
                        if let Some(
                            ArchiveDialog::Delete(chats) | ArchiveDialog::DeleteAll(chats),
                        ) = this.dialog.take()
                        {
                            cx.emit(ArchiveEvent::Delete(chats));
                        }
                        cx.notify();
                    }),
                )
            }
        };
        let entity = cx.entity();
        Some(dialog::layer(card, look, window, cx, move |_, cx| {
            entity.update(cx, |this, cx| {
                this.dismiss_dialog(cx);
            })
        }))
    }
}

fn nothing_archived(look: &MiniTokens, compact: bool) -> AnyElement {
    shaped_state_panel(
        look,
        StatePanel {
            mood: Mood::Empty,
            title: NOTHING_ARCHIVED.to_owned(),
            detail: None,
            badge: Some(LucideIcon::Archive),
            action: None,
            secondary: None,
        },
        PanelShape {
            compact,
            surface: compact,
            ..PanelShape::default()
        },
    )
}

impl Render for Archives {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx).clone();
        let after = self.after_row(&look, cx);
        let mut page = div().flex().flex_col().gap_6().child(after);
        let lone_empty = matches!(self.groups.as_slice(), [group]
            if group.loaded && group.error.is_none() && self.rows(&group.machine).next().is_none());
        if lone_empty {
            page = page.child(nothing_archived(&look, false));
        } else if !self.groups.is_empty() {
            let groups = self.groups.clone();
            let sections: Vec<AnyElement> = groups
                .iter()
                .map(|group| self.group(group, &look, window, cx))
                .collect();
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(caption("Archived", &look).mb(px(-8.)))
                    .children(sections),
            );
        }
        let overlay = self.dialog_view(&look, window, cx);
        page.children(self.error.as_ref().map(|error| note(error.clone(), &look)))
            .children(overlay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archived_page(open: Option<OpenArchived>) -> Archives {
        let mut page = Archives::new(MachineId::local(), "Atlas".into(), None);
        page.groups[0].loaded = true;
        page.open = open;
        page.chats.push(ArchivedChat {
            machine: MachineId::local(),
            project_id: "project".into(),
            session_id: "chat".into(),
            title: "Synthetic chat".into(),
            fresh: true,
            updated_at: NOW,
        });
        page
    }

    #[gpui::test]
    fn clicking_an_archived_chat_opens_that_chat(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(minicode_theme::minibot_tokens(
                minicode_theme::MiniMode::Night,
            ))
        });
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = opened.clone();
        let open: OpenArchived = std::rc::Rc::new(move |chat, _, _| {
            seen.borrow_mut()
                .push((chat.machine.clone(), chat.session_id.clone()))
        });
        let (_, cx) = cx.add_window_view(|_, _| archived_page(Some(open)));
        let title: &'static str = format!("open-{}-chat", MachineId::local().0).leak();
        let bounds = cx.debug_bounds(title).expect("the chat's title is drawn");
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(*opened.borrow(), [(MachineId::local(), "chat".to_owned())]);
    }

    #[gpui::test]
    fn keyboard_focus_reveals_both_archive_actions(cx: &mut gpui::TestAppContext) {
        let look = minicode_theme::minibot_tokens(minicode_theme::MiniMode::Night);
        cx.update(|cx| cx.set_global(look.clone()));
        let (_, cx) = cx.add_window_view(|window, _| {
            window.activate_window();
            archived_page(None)
        });
        cx.simulate_a11y_activation();
        cx.run_until_parked();
        let visible = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, _| {
                window.painted_quads().iter().any(|quad| {
                    quad.background
                        .as_solid()
                        .is_some_and(|fill| fill == look.sunk)
                })
            })
        };
        assert!(!visible(cx), "actions start hidden without hover or focus");
        for name in ["Synthetic chat", "Restore", "Delete"] {
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked();
            cx.update(|window, _| {
                assert_eq!(
                    minicode_ui::a11y::Tree::read(window)
                        .expect("tree")
                        .focused(),
                    Some(minicode_ui::a11y::Control::new("Button", name))
                )
            });
            assert!(visible(cx), "{name} focus reveals the row actions");
        }
        cx.update(|window, cx| window.blur(cx));
        cx.run_until_parked();
        assert!(!visible(cx), "actions hide after focus leaves");
    }

    struct Days;

    impl minicode_app_client::rules::time::DateText for Days {
        fn date(&self, day: jiff::civil::Date, with_year: bool) -> String {
            format!(
                "{}-{}{}",
                day.month(),
                day.day(),
                if with_year { "+y" } else { "" }
            )
        }
        fn weekday(&self, _: jiff::civil::Date, _: bool) -> String {
            String::new()
        }
        fn clock(
            &self,
            _: jiff::civil::Time,
            _: minicode_app_client::rules::time::ClockFormat,
        ) -> String {
            String::new()
        }
        fn date_time(&self, _: jiff::civil::DateTime) -> String {
            String::new()
        }
    }

    const NOW: i64 = 1_800_000_000_000;
    const MINUTE_MS: i64 = 60_000;
    const DAY_MINUTES: i64 = 24 * 60;

    fn label(ago_minutes: i64) -> String {
        format_ago(
            NOW - ago_minutes * MINUTE_MS,
            NOW,
            AgoStyle::Worded,
            &TimeZone::UTC,
            &Days,
        )
    }

    #[test]
    fn updated_reads_as_reacts_updated_label() {
        assert_eq!(label(0), "Just now");
        assert_eq!(label(1), "1 min ago");
        assert_eq!(label(59), "59 min ago");
        assert_eq!(label(60), "1 h ago");
        assert_eq!(label(DAY_MINUTES - 1), "23 h ago");
        assert_eq!(label(DAY_MINUTES), "Yesterday");
        assert_eq!(label(2 * DAY_MINUTES - 1), "Yesterday");
        assert_eq!(
            label(2 * DAY_MINUTES),
            "1-13",
            "a short date without the year"
        );
    }
}
