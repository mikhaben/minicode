use std::collections::HashSet;

use gpui::{AnyElement, AppContext, Context, Entity, IntoElement, Subscription, Window};
use minicode_connection::minicode_protocol::sessions::LinkedWorkItem;

use super::Workspace;
use crate::inbox::linked_panel::{LinkedPanel, LinkedPanelEvent};
use crate::inbox::state::InboxState;
use crate::scope::unscoped;

#[cfg(test)]
#[path = "../inbox/panel_tests.rs"]
pub(crate) mod tests;

pub struct LinkedPanelSurface {
    session: String,
    panel: Entity<LinkedPanel>,
    _events: Subscription,
    _visibility: Subscription,
    _escape: Subscription,
}

impl Workspace {
    pub fn linked_panel(&self, session_id: &str) -> Option<&Entity<LinkedPanel>> {
        self.linked_panels
            .iter()
            .find(|surface| surface.session == session_id)
            .map(|surface| &surface.panel)
    }

    pub(super) fn inbox_state_of(
        &mut self,
        env: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<Entity<InboxState>> {
        if let Some(env) = env {
            let machine = self.machine_of(Some(env))?;
            if let Some(state) = self
                .remote_inbox_states
                .get(env)
                .filter(|state| state.read(cx).machine().id == machine.id)
            {
                return Some(state.clone());
            }
            let state = cx.new(|cx| InboxState::new(machine, cx));
            self.remote_inbox_states
                .insert(env.to_owned(), state.clone());
            return Some(state);
        }
        self.ensure_inbox_state(cx);
        self.inbox_state.clone()
    }

    pub fn open_work_item(
        &mut self,
        item: &LinkedWorkItem,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.summary_of(session_id) else {
            return;
        };
        let (env, _) = unscoped(session_id);
        let Some(state) = self.inbox_state_of(env.as_deref(), cx) else {
            return;
        };
        self.close_inbox(cx);
        self.notes.open = false;
        self.leave_automations();
        self.close_jobs();
        self.open_clicked(&row, window.modifiers(), window, cx);
        let open: HashSet<&str> = self
            .decks
            .tabs()
            .iter()
            .map(|tab| tab.content_id.as_str())
            .collect();
        self.linked_panels.retain(|surface| {
            surface.session != session_id && open.contains(surface.session.as_str())
        });
        let target = item.clone();
        let cwd = row.cwd.clone();
        let panel = cx.new(|cx| LinkedPanel::new(target, cwd, state, window, cx));
        let session = session_id.to_owned();
        let events = cx.subscribe_in(
            &panel,
            window,
            move |workspace, _, event: &LinkedPanelEvent, window, cx| {
                workspace.close_linked_panel(&session, cx);
                if let LinkedPanelEvent::OpenSession(id) = event {
                    workspace.open_inbox_session(id, window, cx);
                }
            },
        );
        let visible_session = session_id.to_owned();
        let visible_panel = panel.clone();
        let visibility = cx.observe(&cx.entity(), move |workspace, _, cx| {
            let visible = workspace.deck_shown()
                && workspace.settings_view.is_none()
                && workspace.decks.active_session() == Some(visible_session.as_str());
            visible_panel.update(cx, |panel, cx| panel.set_visible(visible, cx));
        });
        let attached = window.window_handle();
        let escape_session = session_id.to_owned();
        let escape = cx.observe_keystrokes(move |workspace, event, window, cx| {
            if event.keystroke.key == "escape"
                && !event.keystroke.modifiers.modified()
                && event.action.is_none()
                && window.window_handle() == attached
                && workspace.deck_shown()
                && workspace.settings_view.is_none()
                && workspace.overlays.read(cx).top().is_none()
                && workspace.decks.active_session() == Some(escape_session.as_str())
            {
                if let Some(view) = &workspace.open {
                    let composer = view.read(cx).composer().clone();
                    composer.update(cx, |composer, cx| composer.disarm_escape_stop(cx));
                }
                workspace.close_linked_panel(&escape_session, cx);
            }
        });
        self.linked_panels.push(LinkedPanelSurface {
            session: session_id.to_owned(),
            panel,
            _events: events,
            _visibility: visibility,
            _escape: escape,
        });
        cx.notify();
    }

    pub(super) fn prune_linked_panels(&mut self) {
        if self.linked_panels.is_empty() {
            return;
        }
        let open: HashSet<&str> = self
            .decks
            .tabs()
            .iter()
            .map(|tab| tab.content_id.as_str())
            .collect();
        self.linked_panels
            .retain(|surface| open.contains(surface.session.as_str()));
    }

    pub fn close_linked_panel(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let before = self.linked_panels.len();
        self.linked_panels
            .retain(|surface| surface.session != session_id);
        if self.linked_panels.len() != before {
            cx.notify();
        }
    }

    pub fn open_inbox_session(
        &mut self,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.summary_of(session_id) else {
            return;
        };
        self.close_inbox(cx);
        self.notes.open = false;
        self.leave_automations();
        self.close_jobs();
        self.open_clicked(&row, window.modifiers(), window, cx);
    }

    pub(super) fn active_linked_panel(&self) -> Option<AnyElement> {
        let session = self.decks.active_session()?;
        self.linked_panel(session)
            .map(|panel| panel.clone().into_any_element())
    }
}
