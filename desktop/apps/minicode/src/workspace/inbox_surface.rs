use gpui::{AppContext, Context, Entity, Focusable, Window};
use minicode_app_client::rules::inbox_start::{composer_card, linked_work_item, start_title};
use minicode_app_client::rules::labels::session_display_title;
use minicode_connection::minicode_protocol::inbox::InboxItem;
use minicode_connection::minicode_protocol::sessions::{LinkedWorkItem, SessionPresentation};

use super::Workspace;
use crate::composer::InboxDraft;
use crate::inbox::links::LinkedSession;
use crate::inbox::{Inbox, InboxEvent, Saved, project_rows};
use crate::settings::view::InboxTarget;
use minicode_app_client::rules::inbox::InboxSource;

pub const INBOX_SETTINGS: &str = "inbox";
pub const INBOX_NEEDS_MACHINE: &str = "The Inbox needs this Mac's Minicode service";

impl Workspace {
    pub fn inbox(&self) -> Option<&Entity<Inbox>> {
        self.inbox.as_ref().map(|(inbox, _)| inbox)
    }

    pub(crate) fn inbox_shown(&self, id: gpui::EntityId) -> bool {
        self.settings_view.is_none() && self.inbox().is_some_and(|inbox| inbox.entity_id() == id)
    }

    pub fn open_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_view = None;
        self.notes.open = false;
        self.leave_automations();
        self.close_jobs();
        if let Some(inbox) = self.inbox() {
            window.focus(&inbox.focus_handle(cx), cx);
            cx.notify();
            return;
        }
        self.ensure_inbox_state(cx);
        let Some(state) = self.inbox_state.clone() else {
            self.report(INBOX_NEEDS_MACHINE.to_owned());
            cx.notify();
            return;
        };
        let projects = project_rows(
            self.picker_projects(None)
                .into_iter()
                .map(|project| (project.path, project.mark)),
        );
        let cwd = self.tree_root(cx).unwrap_or_default();
        let saved = Saved::read(|key| self.settings.get(key).map(str::to_owned));
        let inbox = cx.new(|cx| Inbox::new(state, projects, cwd, saved, cx));
        let workspace = cx.entity();
        inbox.update(cx, |inbox, cx| {
            inbox.bind_visibility(&workspace, window, cx)
        });
        let events = cx.subscribe_in(
            &inbox,
            window,
            |workspace, _, event: &InboxEvent, window, cx| match event {
                InboxEvent::Close => workspace.close_inbox(cx),
                InboxEvent::Remember { key, value } => {
                    let saved = workspace.settings.set(key, value);
                    workspace.device_saved(saved, cx);
                }
                InboxEvent::OpenIntegrations(source) => workspace.open_inbox_target(
                    match source {
                        InboxSource::Github => InboxTarget::Github,
                        InboxSource::Gitlab => InboxTarget::Gitlab,
                    },
                    window,
                    cx,
                ),
                InboxEvent::Start(item) => workspace.start_inbox_item(item, window, cx),
                InboxEvent::Ask(item) => workspace.ask_inbox_item(item, window, cx),
                InboxEvent::OpenSession(id) => workspace.open_inbox_session(id, window, cx),
            },
        );
        window.focus(&inbox.focus_handle(cx), cx);
        self.inbox = Some((inbox, events));
        self.sync_inbox_links(cx);
        cx.notify();
    }

    pub fn start_inbox_item(
        &mut self,
        item: &InboxItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.machine.is_none() {
            self.report(INBOX_NEEDS_MACHINE.to_owned());
            cx.notify();
            return;
        }
        let project = (!item.project_path.is_empty()).then(|| item.project_path.clone());
        let Some(draft) = self.fresh_session(project, window, cx) else {
            return;
        };
        let start = InboxDraft {
            card: Some(composer_card(item)),
            presentation: SessionPresentation {
                title: Some(start_title(item)),
                inbox_ask: None,
                linked_work_item: linked_work_item(item),
            },
        };
        let composer = draft.read(cx).composer().clone();
        composer.update(cx, |composer, cx| composer.set_inbox_draft(Some(start), cx));
    }

    pub(super) fn sync_inbox(&mut self, cx: &mut Context<Self>) {
        self.ensure_inbox_state(cx);
        self.sync_linked_updates(cx);
        self.sync_inbox_links(cx);
    }

    fn sync_inbox_links(&mut self, cx: &mut Context<Self>) {
        let Some(inbox) = self.inbox().cloned() else {
            return;
        };
        let linked = self
            .sessions
            .rows()
            .filter_map(|row| {
                Some(LinkedSession {
                    id: row.id.clone(),
                    title: session_display_title(&row.title, &row.harness).to_owned(),
                    archived: row.archived,
                    updated_at: row.updated_at,
                    linked: row.linked_work_item.clone()?,
                })
            })
            .collect();
        inbox.update(cx, |inbox, cx| inbox.set_linked_sessions(linked, cx));
    }

    pub fn reveal_in_inbox(
        &mut self,
        target: Option<LinkedWorkItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_inbox(window, cx);
        if let (Some(target), Some(inbox)) = (target, self.inbox().cloned()) {
            inbox.update(cx, |inbox, cx| inbox.reveal(target, cx));
        }
    }

    pub fn open_inbox_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_inbox_target(InboxTarget::Notifications, window, cx);
    }

    fn open_inbox_target(
        &mut self,
        target: InboxTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings(window, cx);
        if let Some(view) = self.settings_view.clone() {
            view.update(cx, |view, cx| view.select_inbox(target, cx));
        }
    }

    pub fn close_inbox(&mut self, cx: &mut Context<Self>) {
        if self.inbox.take().is_some() {
            cx.notify();
        }
    }
}
