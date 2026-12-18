use futures::channel::oneshot::Receiver;
use gpui::{
    AnyElement, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString, div,
};
use minicode_ui::{IconButton, IconButtonSize, IconButtonTone};

use super::*;

pub const ARCHIVE_SELECTED: &str = "Archive selected sessions";
pub const UNARCHIVE_SELECTED: &str = "Unarchive selected sessions";
pub const DELETE_SELECTED: &str = "Delete selected sessions";
pub const ARCHIVE_YES: &str = "Archive";
pub const DELETE_YES: &str = "Delete";
pub const KEEP: &str = "Cancel";
pub const UNDERSTOOD: &str = "OK";
pub const SCHEDULED_ARCHIVE_TITLE: &str = "Archive this scheduled session?";
pub const SCHEDULED_ARCHIVE_DETAIL: &str = "It\u{2019}s scheduled to resume when its usage limit resets. Archiving cancels the scheduled resume and moves it out of the list.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bulk {
    Archive,
    Delete,
}

impl Bulk {
    fn verb(self) -> &'static str {
        match self {
            Bulk::Archive => "archive",
            Bulk::Delete => "delete",
        }
    }
}

pub fn bulk_question(bulk: Bulk, count: usize) -> (String, String) {
    if count == 1 {
        return match bulk {
            Bulk::Archive => (
                "Archive this session?".into(),
                "It moves out of the list. Turn on the Archived filter to find it again.".into(),
            ),
            Bulk::Delete => (
                "Delete this session?".into(),
                "Its conversation is removed for good. This can\u{2019}t be undone.".into(),
            ),
        };
    }
    match bulk {
        Bulk::Archive => (
            format!("Archive {count} sessions?"),
            "They move out of the list. Turn on the Archived filter to find them again.".into(),
        ),
        Bulk::Delete => (
            format!("Delete {count} sessions?"),
            "Their conversations are removed for good. This can\u{2019}t be undone.".into(),
        ),
    }
}

pub fn bulk_refusal(bulk: Bulk, busy: usize, count: usize) -> (String, String) {
    if count == 1 {
        return (
            format!("Can\u{2019}t {} while this session is working", bulk.verb()),
            "This session is still working or waiting for your answer. Let it finish first.".into(),
        );
    }
    let (verb, them) = if busy == 1 {
        ("is", "it")
    } else {
        ("are", "them")
    };
    (
        format!("Can\u{2019}t {} while sessions are working", bulk.verb()),
        format!(
            "{busy} of {count} selected sessions {verb} still working or waiting for your answer. Leave {them} out of the selection, or let {them} finish first."
        ),
    )
}

impl Workspace {
    pub(in crate::workspace) fn picked_sessions(&self) -> Vec<String> {
        self.shown_session_ids()
            .into_iter()
            .filter(|id| self.picks.selected.contains(id))
            .collect()
    }

    pub(super) fn busy_in(&self, ids: &[String]) -> usize {
        ids.iter()
            .filter(|id| {
                self.working_selection(std::slice::from_ref(*id)).0 > 0
                    || self.summary_of(id).is_some_and(|row| row.needs_input)
            })
            .count()
    }

    pub(super) fn scheduled_in(&self, ids: &[String]) -> usize {
        ids.iter()
            .filter(|id| {
                self.summary_of(id).is_some_and(|row| {
                    row.scheduled_resume_at.is_some()
                        && row.status
                            != minicode_connection::minicode_protocol::sessions::SessionStatus::Running
                        && !row.archived
                        && row.parent_session_id.is_none()
                })
            })
            .count()
    }

    pub(super) fn single_archive_prompt(
        &self,
        ids: &[String],
        working_count: usize,
        agents: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Receiver<usize>> {
        if working_count > 0 {
            return Some(window.prompt(
                PromptLevel::Warning,
                STOP_AND_ARCHIVE_TITLE,
                Some(&working_question(agents)),
                &[STOP_AND_ARCHIVE_YES, KEEP],
                cx,
            ));
        }
        (self.scheduled_in(ids) > 0).then(|| {
            window.prompt(
                PromptLevel::Warning,
                SCHEDULED_ARCHIVE_TITLE,
                Some(SCHEDULED_ARCHIVE_DETAIL),
                &[ARCHIVE_YES, KEEP],
                cx,
            )
        })
    }

    pub(super) fn bulk_prompt(
        &self,
        ids: &[String],
        bulk: Bulk,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Receiver<usize>> {
        let busy = self.busy_in(ids);
        if busy > 0 {
            let (title, detail) = bulk_refusal(bulk, busy, ids.len());
            let notice = window.prompt(
                PromptLevel::Warning,
                &title,
                Some(&detail),
                &[UNDERSTOOD],
                cx,
            );
            cx.background_executor()
                .spawn(async move {
                    let _ = notice.await;
                })
                .detach();
            return None;
        }
        let (title, detail) = match (bulk, ids.len(), self.scheduled_in(ids)) {
            (Bulk::Archive, 1, scheduled) if scheduled > 0 => (
                SCHEDULED_ARCHIVE_TITLE.to_owned(),
                SCHEDULED_ARCHIVE_DETAIL.to_owned(),
            ),
            (Bulk::Archive, count, scheduled) if scheduled > 0 => {
                let (title, detail) = bulk_question(bulk, count);
                let note = if scheduled == 1 {
                    "One session scheduled to resume at reset will stop resuming automatically."
                        .to_owned()
                } else {
                    format!(
                        "{scheduled} sessions scheduled to resume at reset will stop resuming automatically."
                    )
                };
                (title, format!("{detail} {note}"))
            }
            _ => bulk_question(bulk, ids.len()),
        };
        let yes = match bulk {
            Bulk::Archive => ARCHIVE_YES,
            Bulk::Delete => DELETE_YES,
        };
        Some(window.prompt(
            PromptLevel::Warning,
            &title,
            Some(&detail),
            &[yes, KEEP],
            cx,
        ))
    }

    pub(in crate::workspace) fn selection_title(&self) -> Option<SharedString> {
        let picked = self.picked_sessions().len();
        (picked > 0 && !self.picks.context).then(|| format!("{picked} selected").into())
    }

    pub(in crate::workspace) fn selection_buttons(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<Vec<AnyElement>> {
        let picked = self.picked_sessions();
        if picked.is_empty() || self.picks.context {
            return None;
        }
        let archived = picked
            .iter()
            .all(|id| self.summary_of(id).is_some_and(|row| row.archived));
        let archive = IconButton::new(
            "selection-archive",
            HugeIcon::Archive,
            px(crate::rail::HEADER_BUTTON_ICON),
            if archived {
                UNARCHIVE_SELECTED
            } else {
                ARCHIVE_SELECTED
            },
        )
        .size(IconButtonSize::Medium)
        .tone(IconButtonTone::Quiet)
        .on_click(cx.listener(move |workspace, _, window, cx| {
            let ids = workspace.picked_sessions();
            workspace
                .archive_sessions_confirmed(ids, !archived, true, window, cx)
                .detach();
        }))
        .into_any_element();
        let delete = IconButton::new(
            "selection-delete",
            HugeIcon::Trash2,
            px(crate::rail::HEADER_BUTTON_ICON),
            DELETE_SELECTED,
        )
        .size(IconButtonSize::Medium)
        .tone(IconButtonTone::Quiet)
        .on_click(cx.listener(|workspace, _, window, cx| {
            let ids = workspace.picked_sessions();
            workspace
                .delete_sessions_confirmed(ids, true, window, cx)
                .detach();
        }))
        .into_any_element();
        Some(
            [archive, delete]
                .into_iter()
                .map(|button| {
                    div()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|workspace, _, _, _| workspace.press_card()),
                        )
                        .child(button)
                        .into_any_element()
                })
                .collect(),
        )
    }
}
