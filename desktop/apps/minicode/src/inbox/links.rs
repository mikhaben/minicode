use gpui::{AppContext, Context, Entity, Subscription, Window};
use minicode_app_client::rules::inbox::item_key;
use minicode_app_client::rules::inbox_start::matches_linked;
use minicode_connection::minicode_protocol::inbox::InboxItem;
use minicode_connection::minicode_protocol::sessions::LinkedWorkItem;

use crate::inbox::detail::{DetailContext, DetailEvent, InboxDetail, RelatedSession};
use crate::inbox::discussion::{Discussion, DiscussionEvent};
use crate::inbox::{Inbox, InboxEvent};

pub struct DiscussionSlot {
    key: String,
    panel: Entity<Discussion>,
    _events: Subscription,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedSession {
    pub id: String,
    pub title: String,
    pub archived: bool,
    pub updated_at: i64,
    pub linked: LinkedWorkItem,
}

pub fn related_sessions(item: &InboxItem, sessions: &[LinkedSession]) -> Vec<RelatedSession> {
    let mut related = sessions
        .iter()
        .filter(|session| matches_linked(item, &session.linked))
        .collect::<Vec<_>>();
    related.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    related
        .into_iter()
        .map(|session| RelatedSession {
            id: session.id.clone(),
            title: session.title.clone(),
            archived: session.archived,
        })
        .collect()
}

impl Inbox {
    pub fn set_linked_sessions(&mut self, sessions: Vec<LinkedSession>, cx: &mut Context<Self>) {
        if self.linked_sessions == sessions {
            return;
        }
        self.linked_sessions = sessions;
        if let Some((_, detail)) = &self.detail {
            let related = related_sessions(detail.read(cx).item(), &self.linked_sessions);
            detail.update(cx, |detail, cx| detail.set_related(related, cx));
        }
    }

    pub(super) fn mount_detail(
        &mut self,
        key: String,
        item: InboxItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.clone();
        let context = DetailContext {
            panel: false,
            start: true,
            discuss: true,
            projects: self.projects.clone(),
            cwd: self.cwd.clone(),
            related: related_sessions(&item, &self.linked_sessions),
        };
        let detail = cx.new(|cx| InboxDetail::new(item, state, context, window, cx));
        self._detail_events = Some(
            cx.subscribe(&detail, |inbox, detail, event, cx| match event {
                DetailEvent::ItemChanged(next) => inbox.replace_item(next, cx),
                DetailEvent::Start(item) => cx.emit(InboxEvent::Start(item.clone())),
                DetailEvent::Discuss => {
                    let item = detail.read(cx).item().clone();
                    inbox.discussion_open = true;
                    inbox.follow_discussion(&item, cx);
                }
                DetailEvent::OpenSession(id) => cx.emit(InboxEvent::OpenSession(id.clone())),
                DetailEvent::Commented => {}
            }),
        );
        self.detail = Some((key, detail));
        self.set_checks_polling(self.polling, cx);
    }

    pub fn discussion(&self) -> Option<&Entity<Discussion>> {
        self.discussion.as_ref().map(|slot| &slot.panel)
    }

    pub(super) fn follow_discussion(&mut self, item: &InboxItem, cx: &mut Context<Self>) {
        let key = item_key(item);
        if !self.discussion_open || self.discussion.as_ref().is_some_and(|slot| slot.key == key) {
            return;
        }
        self.discussion = None;
        let inbox = cx.entity().downgrade();
        let item = Box::new(item.clone());
        cx.defer(move |cx| {
            let _ = inbox.update(cx, |_, cx| cx.emit(InboxEvent::Ask(item)));
        });
    }

    pub fn set_discussion(
        &mut self,
        item: &InboxItem,
        panel: Entity<Discussion>,
        cx: &mut Context<Self>,
    ) {
        let key = item_key(item);
        if !self.discussion_open || self.detail.as_ref().is_none_or(|(shown, _)| *shown != key) {
            return;
        }
        let events = cx.subscribe(&panel, |inbox, _, event, cx| {
            if *event == DiscussionEvent::Close {
                inbox.close_discussion(cx);
            }
        });
        self.discussion = Some(DiscussionSlot {
            key,
            panel,
            _events: events,
        });
        cx.notify();
    }

    pub fn close_discussion(&mut self, cx: &mut Context<Self>) {
        self.discussion_open = false;
        if self.discussion.take().is_some() {
            cx.notify();
        }
    }
}
