use gpui::{Context, Focusable, PromptLevel, Window};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::sessions::{
    SessionTopic, SessionTopicParams, SessionView as TopicView, SessionWindow,
};

use super::Workspace;
use crate::scope::unscoped;

pub const OPEN_AGENT_TITLE: &str = "Open agent";

pub fn unopenable(session_id: &str) -> String {
    format!("The agent's session {session_id} could not be opened.")
}

enum Placement {
    Append,
    Beside(Option<String>),
}

impl Workspace {
    pub fn open_agent(&mut self, row_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_agent_at(row_id, None, window, cx);
    }

    pub fn open_agent_at(
        &mut self,
        row_id: &str,
        block: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_agent_target(row_id, block, Placement::Append, window, cx);
    }

    pub(super) fn open_sender(
        &mut self,
        row_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.decks.session_tab(row_id).is_none()
            && let Some(other) = crate::window::workspaces(cx).into_iter().find(|other| {
                other.entity_id() != cx.entity_id()
                    && other.read(cx).decks.session_tab(row_id).is_some()
                    && other.read(cx).sessions.rows().any(|row| row.id == row_id)
            })
            && let Some(target) = crate::window::window_of(&other, cx)
            && target
                .update(cx, |_, window, cx| {
                    window.activate_window();
                    other.update(cx, |workspace, cx| {
                        workspace.show_agent(row_id, None, Placement::Beside(None), window, cx)
                    });
                })
                .is_ok()
        {
            return;
        }
        let anchor = self.decks.active_id().map(str::to_owned);
        self.open_agent_target(row_id, None, Placement::Beside(anchor), window, cx);
    }

    fn open_agent_target(
        &mut self,
        row_id: &str,
        block: Option<String>,
        placement: Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (env, session_id) = unscoped(row_id);
        let listed = self.sessions.rows().any(|row| row.id == row_id);
        if env.is_some()
            || self.views.contains_key(row_id)
            || (matches!(placement, Placement::Beside(_))
                && self.decks.session_tab(row_id).is_some())
        {
            if listed {
                self.show_agent(row_id, block.as_deref(), placement, window, cx);
            }
            return;
        }
        let Some(machine) = self.machine_of(None) else {
            say_unopenable(&session_id, window, cx);
            return;
        };
        let params = SessionTopicParams {
            session_id: session_id.clone(),
            view: TopicView::Chat,
            app: None,
            window: Some(SessionWindow { turns: 1 }),
        };
        let row_id = row_id.to_owned();
        cx.spawn_in(window, async move |workspace, cx| {
            let readable = match cx.update(|_, cx| machine.subscribe::<SessionTopic>(params, cx)) {
                Ok(Ok(mut subscription)) => loop {
                    match subscription.next().await {
                        Some(Ok(Step::Snapshot { .. })) => break true,
                        Some(Ok(Step::End { .. }) | Err(_)) | None => break false,
                        Some(Ok(_)) => {}
                    }
                },
                _ => false,
            };
            let _closed = workspace.update_in(cx, |workspace, window, cx| {
                if readable && workspace.sessions.rows().any(|row| row.id == row_id) {
                    workspace.show_agent(&row_id, block.as_deref(), placement, window, cx);
                } else {
                    say_unopenable(&session_id, window, cx);
                }
            });
        })
        .detach();
    }

    fn show_agent(
        &mut self,
        row_id: &str,
        block: Option<&str>,
        placement: Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus_sender = matches!(placement, Placement::Beside(_));
        match placement {
            Placement::Append => {
                self.decks.open_agent(row_id);
            }
            Placement::Beside(anchor) => {
                if let Some(tab) = self.decks.session_tab(row_id) {
                    let tab_id = tab.id.clone();
                    self.decks.focus_project_pane(&tab_id, row_id);
                } else {
                    let tab = self.decks.open_agent(row_id);
                    self.decks.move_beside(&tab, anchor.as_deref());
                }
            }
        }
        self.show_active(window, cx);
        if focus_sender && let Some(view) = &self.open {
            window.focus(&view.read(cx).composer().read(cx).focus_handle(cx), cx);
        }
        if let (Some(block), Some(view)) = (block, self.open.clone()) {
            view.update(cx, |view, cx| view.reveal_block(block, cx));
        }
    }
}

fn say_unopenable(session_id: &str, window: &mut Window, cx: &mut gpui::App) {
    let answer = window.prompt(
        PromptLevel::Critical,
        OPEN_AGENT_TITLE,
        Some(&unopenable(session_id)),
        &["OK"],
        cx,
    );
    cx.background_executor()
        .spawn(async move {
            let _ = answer.await;
        })
        .detach();
}
