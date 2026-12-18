use std::collections::{BTreeMap, HashMap};

use gpui::{AnyElement, Context, Window};
use minicode_app_client::rules::inbox::parse_time_ms;
use minicode_app_client::rules::inbox_start::matches_linked;
use minicode_app_client::rules::linked_activity::{
    CardStatus, LinkedRow, LinkedUpdate, SEEN_KEY, UpdateCard, activity_prompt, complete_card,
    is_discussion, linked_updates, mark_seen, pending_card,
};
use minicode_connection::minicode_protocol::ForgeId;
use minicode_connection::minicode_protocol::inbox::{
    InboxThreadGet, InboxThreadParams, ItemRef, WorkItemKind as InboxWorkItemKind,
};
use minicode_connection::minicode_protocol::sessions::WorkItemKind;
use minicode_ui::theme::theme;

use super::Workspace;
use crate::inbox::update_notice::{NoticeAction, update_notice};
use crate::scope::unscoped;

#[cfg(test)]
#[path = "linked_sound_tests.rs"]
mod sound_tests;

#[derive(Default)]
pub struct LinkedActivity {
    seen: Option<BTreeMap<String, i64>>,
    updates: BTreeMap<String, LinkedUpdate>,
    cards: HashMap<String, UpdateCard>,
    fetching: HashMap<String, i64>,
    cleaning: HashMap<String, NoticeAction>,
}

impl Workspace {
    pub fn linked_update(&self, session_id: &str) -> Option<&LinkedUpdate> {
        self.linked.updates.get(session_id)
    }

    pub fn linked_card(&self, session_id: &str) -> Option<&UpdateCard> {
        self.linked.cards.get(session_id)
    }

    fn linked_seen(&mut self) -> &mut BTreeMap<String, i64> {
        let settings = &self.settings;
        self.linked.seen.get_or_insert_with(|| {
            settings
                .get(SEEN_KEY)
                .and_then(|raw| serde_json::from_str(raw).ok())
                .unwrap_or_default()
        })
    }

    pub(super) fn sync_linked_updates(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.inbox_state.clone() else {
            return;
        };
        let rows = self
            .sessions
            .rows()
            .filter(|row| unscoped(&row.id).0.is_none())
            .filter_map(|row| {
                Some(LinkedRow {
                    id: row.id.clone(),
                    linked: row.linked_work_item.clone()?,
                    archived: row.archived,
                    updated_at: row.updated_at,
                })
            })
            .collect::<Vec<_>>();
        let now = super::unix_ms();
        let consumed = state.update(cx, |state, _| state.consume_self_activity(now));
        if !consumed.is_empty() {
            for item in &consumed {
                let Some(updated_at) = parse_time_ms(&item.updated_at) else {
                    continue;
                };
                for row in rows.iter().filter(|row| matches_linked(item, &row.linked)) {
                    mark_seen(self.linked_seen(), &row.id, updated_at);
                }
            }
            self.save_linked_seen(cx);
        }
        let seen = self.linked_seen().clone();
        let snapshot = state.read(cx).snapshot();
        let items = snapshot
            .items
            .iter()
            .map(|entry| &entry.item)
            .chain(snapshot.linked_items.iter())
            .collect::<Vec<_>>();
        let updates = linked_updates(&rows, &items, |id| seen.get(id).copied().unwrap_or(0));
        if updates != self.linked.updates {
            self.linked.updates = updates;
            cx.notify();
        }
    }

    pub(super) fn reveal_linked_update(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let Some(update) = self.linked.updates.get(session_id).cloned() else {
            return;
        };
        if self.linked.cards.get(session_id).is_some_and(|card| {
            card.updated_at == update.updated_at && card.status != CardStatus::Error
        }) || self.linked.fetching.get(session_id) == Some(&update.updated_at)
        {
            return;
        }
        let (Some(row), Some(state)) = (self.summary_of(session_id), self.inbox_state.clone())
        else {
            return;
        };
        let Some(linked) = row.linked_work_item else {
            return;
        };
        let pending = pending_card(&update);
        self.linked
            .fetching
            .insert(session_id.to_owned(), pending.updated_at);
        self.linked.cards.remove(session_id);
        let request = state.read(cx).machine().request::<InboxThreadGet>(
            InboxThreadParams {
                provider: ForgeId::new("github"),
                item: ItemRef {
                    cwd: Some(row.cwd.clone()),
                    repo: Some(linked.repo.clone()),
                    kind: Some(if linked.kind == WorkItemKind::Pr {
                        InboxWorkItemKind::Pr
                    } else {
                        InboxWorkItemKind::Issue
                    }),
                    number: Some(linked.number),
                },
                force: Some(true),
                max_age_ms: None,
            },
            cx,
        );
        let session = session_id.to_owned();
        cx.spawn(async move |workspace, cx| {
            let thread = request.await;
            let _ = workspace.update(cx, |workspace, cx| {
                if workspace.linked.fetching.get(&session) != Some(&pending.updated_at) {
                    return;
                }
                workspace.linked.fetching.remove(&session);
                if workspace
                    .linked
                    .updates
                    .get(&session)
                    .map(|update| update.updated_at)
                    != Some(pending.updated_at)
                {
                    return;
                }
                let card = match thread {
                    Ok(thread) => complete_card(&pending, &thread),
                    Err(_) => UpdateCard {
                        status: CardStatus::Error,
                        ..pending
                    },
                };
                workspace.linked.cards.insert(session, card);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn dismiss_notices_for_continued_session(
        &mut self,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_continued_reminder(session_id, window, cx);
        if self.linked.cards.contains_key(session_id) {
            self.acknowledge_linked(session_id, cx);
            self.linked.cards.remove(session_id);
            cx.notify();
        }
    }

    fn acknowledge_linked(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let Some(updated_at) = self
            .linked
            .cards
            .get(session_id)
            .map(|card| card.updated_at)
        else {
            return;
        };
        self.mark_linked_seen(session_id, updated_at, cx);
    }

    fn mark_linked_seen(&mut self, session_id: &str, updated_at: i64, cx: &mut Context<Self>) {
        mark_seen(self.linked_seen(), session_id, updated_at);
        self.save_linked_seen(cx);
        self.sync_linked_updates(cx);
    }

    fn save_linked_seen(&mut self, cx: &mut Context<Self>) {
        let raw = serde_json::to_string(self.linked_seen()).unwrap_or_default();
        let saved = self.settings.set(SEEN_KEY, &raw);
        self.device_saved(saved, cx);
    }

    pub fn linked_notice_action(
        &mut self,
        session_id: &str,
        action: NoticeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = self.linked.cards.get(session_id).cloned() else {
            return;
        };
        if matches!(action, NoticeAction::Archive | NoticeAction::Delete) {
            self.clean_up_linked(session_id, card.updated_at, action, window, cx);
            return;
        }
        self.acknowledge_linked(session_id, cx);
        match action {
            NoticeAction::Dismiss => {
                self.linked.cards.remove(session_id);
            }
            NoticeAction::OpenItem => cx.open_url(&card.url),
            NoticeAction::OpenEntry(index) => {
                if let Some(entry) = card
                    .entries
                    .get(index)
                    .filter(|entry| !entry.url.is_empty())
                {
                    cx.open_url(&entry.url);
                }
            }
            NoticeAction::Agent => self.add_to_chat(&activity_prompt(&card), window, cx),
            NoticeAction::Open => {
                let linked = self
                    .summary_of(session_id)
                    .and_then(|row| row.linked_work_item);
                match linked.filter(|_| is_discussion(&card)) {
                    Some(linked) => self.open_work_item(&linked, session_id, window, cx),
                    None => {
                        let url = card
                            .entries
                            .first()
                            .map(|entry| entry.url.as_str())
                            .filter(|url| !url.is_empty())
                            .unwrap_or(&card.url);
                        cx.open_url(url);
                    }
                }
            }
            NoticeAction::Archive | NoticeAction::Delete => {}
        }
        cx.notify();
    }

    fn clean_up_linked(
        &mut self,
        session_id: &str,
        updated_at: i64,
        action: NoticeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.linked.cleaning.contains_key(session_id) {
            return;
        }
        self.linked.cleaning.insert(session_id.to_owned(), action);
        let ids = vec![session_id.to_owned()];
        let finished = if action == NoticeAction::Archive {
            self.archive_sessions_finished(ids, true, window, cx)
        } else {
            self.delete_sessions_finished(ids, window, cx)
        };
        let session = session_id.to_owned();
        cx.spawn(async move |workspace, cx| {
            let done = finished.await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.linked.cleaning.remove(&session);
                if done {
                    workspace.mark_linked_seen(&session, updated_at, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn linked_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.decks.active_session()?.to_owned();
        let card = self.linked.cards.get(&session)?.clone();
        let cleaning = self.linked.cleaning.get(&session).copied();
        let theme = *theme(cx);
        let notice = update_notice(&session, &card, cleaning, super::unix_ms(), &theme, cx);
        if card.status == CardStatus::Ready {
            cx.defer(move |cx| {
                crate::notifications::host::announce_linked_activity(&session, &card, cx);
            });
        }
        notice
    }
}
