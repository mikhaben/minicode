use gpui::{AppContext, Context, Entity, Focusable, Subscription, WeakEntity, Window};
use minicode_app_client::rules::inbox_start::ask_key;
use minicode_app_client::rules::new_chat::NewChatChoice;
use minicode_app_client::rules::skills::has_native_commands;
use minicode_app_client::rules::workspace_tabs::same_project_path;
use minicode_connection::minicode_protocol::inbox::{InboxDetails, InboxDetailsParams, InboxItem};
use minicode_connection::minicode_protocol::sessions::{
    InboxAskContext, SessionCancelParams, SessionDeleteParams, SessionPresentation, SessionStatus,
    SessionsCancel, SessionsDelete,
};

use super::Workspace;
use super::inbox_surface::INBOX_NEEDS_MACHINE;
use crate::composer::{Composer, InboxDraft};
use crate::drafts::DraftKey;
use crate::new_session::{NewSession, NewSessionEvent, Start};
use crate::session_view::SessionView;
use minicode_inbox::detail::item_params;
use minicode_inbox::discussion::{Discussion, DiscussionEvent};

pub const NEEDS_PROJECT: &str = "Add a project to start a session";

#[cfg(test)]
#[path = "inbox_ask_tests.rs"]
mod tests;

pub fn ask_title(item: &InboxItem) -> String {
    format!("Ask · {}", item.title)
}

pub fn ask_presentation(item: &InboxItem, description: Option<String>) -> SessionPresentation {
    SessionPresentation {
        title: Some(ask_title(item)),
        inbox_ask: Some(InboxAskContext {
            key: ask_key(item),
            title: item.title.clone(),
            url: item.url.clone(),
            provider: item.provider,
            description,
        }),
        linked_work_item: None,
    }
}

enum AskBody {
    Draft(Entity<NewSession>),
    Live(Entity<SessionView>),
}

pub struct InboxAsk {
    project_id: String,
    session_id: Option<String>,
    body: AskBody,
    panel: WeakEntity<Discussion>,
    restarting: bool,
    _events: Subscription,
}

struct AskSeed {
    project_id: String,
    cwd: String,
    start: Option<Start>,
    presentation: SessionPresentation,
}

impl Workspace {
    pub fn inbox_ask_session(&self, item: &InboxItem) -> Option<&str> {
        self.inbox_asks.get(&ask_key(item))?.session_id.as_deref()
    }

    pub fn ask_draft(&self, item: &InboxItem) -> Option<Entity<NewSession>> {
        match &self.inbox_asks.get(&ask_key(item))?.body {
            AskBody::Draft(draft) => Some(draft.clone()),
            AskBody::Live(_) => None,
        }
    }

    pub fn ask_inbox_item(
        &mut self,
        item: &InboxItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(inbox) = self.inbox().cloned() else {
            return;
        };
        let key = ask_key(item);
        let panel = cx.new(|cx| Discussion::new(item, cx));
        let restarted = item.clone();
        let events = cx.subscribe_in(&panel, window, move |workspace, _, event, window, cx| {
            if *event == DiscussionEvent::Restart {
                workspace.restart_ask(&restarted, window, cx);
            }
        });
        self.ask_panel = Some(events);
        match self.inbox_asks.get_mut(&key) {
            Some(ask) => {
                ask.panel = panel.downgrade();
                let body = ask.body.view();
                panel.update(cx, |panel, cx| {
                    panel.set_body(body, cx);
                    if ask.restarting {
                        panel.set_busy(cx);
                    }
                });
            }
            None => self.start_ask(item, &panel, None, window, cx),
        }
        inbox.update(cx, |inbox, cx| inbox.set_discussion(item, panel, cx));
    }

    fn start_ask(
        &mut self,
        item: &InboxItem,
        panel: &Entity<Discussion>,
        seed: Option<AskSeed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = self.machine_of(None) else {
            panel.update(cx, |panel, cx| {
                panel.set_error(INBOX_NEEDS_MACHINE.to_owned(), cx)
            });
            return;
        };
        let candidate = Some(item.project_path.clone())
            .filter(|path| !path.is_empty() && path != "~")
            .or_else(|| self.tree_root(cx));
        let project = seed
            .as_ref()
            .map(|seed| (seed.project_id.clone(), seed.cwd.clone()))
            .or_else(|| {
                candidate.and_then(|cwd| {
                    self.sessions
                        .projects()
                        .iter()
                        .find(|project| {
                            project.env.is_none() && same_project_path(&project.cwd, &cwd)
                        })
                        .map(|project| (crate::scope::unscoped(&project.id).1, project.cwd.clone()))
                })
            });
        let Some((project_id, cwd)) = project else {
            panel.update(cx, |panel, cx| {
                panel.set_error(NEEDS_PROJECT.to_owned(), cx)
            });
            return;
        };
        let name = self.local_name();
        let draft =
            cx.new(|cx| NewSession::new(machine.clone(), name, Some(project_id.clone()), cwd, cx));
        let check = Self::worktree_check(cx);
        draft.update(cx, |draft, cx| draft.check_worktrees_with(check, cx));
        let composer = draft.read(cx).composer().clone();
        let restoring = seed.is_some();
        let presentation = match seed {
            Some(seed) => {
                if let Some(start) = seed.start {
                    draft.update(cx, |draft, cx| draft.restore_model_choice(start, cx));
                }
                seed.presentation
            }
            None => ask_presentation(item, None),
        };
        composer.update(cx, |composer, cx| {
            composer.set_focus_chat_hint(false, cx);
            composer.set_inbox_draft(
                Some(InboxDraft {
                    card: None,
                    presentation,
                }),
                cx,
            )
        });
        if !restoring && item.provider.as_str() == "gitlab" {
            self.read_ask_description(item, &composer, cx);
        }
        let key = ask_key(item);
        let created = key.clone();
        let events = cx.subscribe_in(&draft, window, move |workspace, _, event, window, cx| {
            if let NewSessionEvent::Created { session_id, .. } = event {
                workspace.ask_created(&created, session_id, window, cx);
            }
        });
        panel.update(cx, |panel, cx| panel.set_body(draft.clone().into(), cx));
        window.focus(&composer.focus_handle(cx), cx);
        self.inbox_asks.insert(
            key,
            InboxAsk {
                project_id,
                session_id: None,
                body: AskBody::Draft(draft),
                panel: panel.downgrade(),
                restarting: false,
                _events: events,
            },
        );
    }

    fn read_ask_description(
        &mut self,
        item: &InboxItem,
        composer: &Entity<Composer>,
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = self.machine_of(None) else {
            return;
        };
        let request = machine.request::<InboxDetails>(
            InboxDetailsParams {
                provider: item.provider,
                item: item_params(item),
                max_age_ms: None,
            },
            cx,
        );
        let item = item.clone();
        let composer = composer.downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(details) = request.await else {
                return;
            };
            let presentation = ask_presentation(&item, Some(details.body));
            let _ = composer.update(cx, |composer, cx| {
                if let Some(draft) = composer.inbox_draft().cloned() {
                    composer.set_inbox_draft(
                        Some(InboxDraft {
                            presentation,
                            ..draft
                        }),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    fn ask_created(
        &mut self,
        key: &str,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = self.machine_of(None) else {
            return;
        };
        let Some(environment_id) = self.environment_id.clone() else {
            return;
        };
        let Some(ask) = self.inbox_asks.get_mut(key) else {
            return;
        };
        let AskBody::Draft(draft) = &ask.body else {
            return;
        };
        let native = draft
            .read(cx)
            .start()
            .is_some_and(|start| has_native_commands(&start.choice.harness));
        let draft_key = DraftKey {
            environment_id,
            session_id: session_id.to_owned(),
        };
        let clock = self.clock.clone();
        let composer = cx.new(|cx| {
            let mut composer = Composer::new(None, native, machine.clone(), cx);
            composer.set_focus_chat_hint(false, cx);
            composer
        });
        let view = cx.new(|cx| {
            SessionView::new(
                draft_key,
                session_id.to_owned(),
                composer.clone(),
                machine,
                clock,
                cx,
            )
        });
        let (follow_up, undo_send) = (self.settings.follow_up(), self.settings.undo_send());
        view.update(cx, |view, _| {
            view.set_follow_up(follow_up);
            view.set_undo_send(undo_send);
        });
        let events = cx.subscribe_in(&view, window, |workspace, _, event, window, cx| {
            workspace.session_event(event, window, cx)
        });
        ask.session_id = Some(session_id.to_owned());
        ask.body = AskBody::Live(view.clone());
        ask._events = events;
        if let Some(panel) = ask.panel.upgrade() {
            panel.update(cx, |panel, cx| panel.set_body(view.into(), cx));
            window.focus(&composer.focus_handle(cx), cx);
        }
    }

    fn restart_ask(&mut self, item: &InboxItem, window: &mut Window, cx: &mut Context<Self>) {
        let key = ask_key(item);
        let Some(ask) = self.inbox_asks.get(&key) else {
            return;
        };
        let Some(panel) = ask.panel.upgrade() else {
            return;
        };
        if ask.restarting {
            return;
        }
        let (seed, run_id) = match &ask.body {
            AskBody::Draft(draft) => {
                let draft = draft.read(cx);
                (
                    AskSeed {
                        project_id: ask.project_id.clone(),
                        cwd: draft.cwd().to_owned(),
                        start: draft.start().cloned(),
                        presentation: draft
                            .composer()
                            .read(cx)
                            .inbox_draft()
                            .map(|draft| draft.presentation.clone())
                            .unwrap_or_else(|| ask_presentation(item, None)),
                    },
                    None,
                )
            }
            AskBody::Live(view) => {
                let Some(host) = view.read(cx).live().value() else {
                    panel.update(cx, |panel, cx| {
                        panel.set_error(
                            "Wait for the conversation to load before restarting.".into(),
                            cx,
                        )
                    });
                    return;
                };
                (
                    AskSeed {
                        project_id: host.project_id.clone(),
                        cwd: host.session.cwd.clone(),
                        start: Some(Start {
                            choice: NewChatChoice {
                                harness: host.session.harness,
                                model: host.session.model.clone(),
                                model_settings: host.session.model_settings.clone(),
                            },
                            access: host.session.runtime_mode,
                        }),
                        presentation: SessionPresentation {
                            title: Some(host.session.title.clone()),
                            inbox_ask: host.session.inbox_ask.clone(),
                            linked_work_item: None,
                        },
                    },
                    (host.status == SessionStatus::Running)
                        .then(|| host.run_id.clone())
                        .flatten(),
                )
            }
        };
        let Some(session_id) = ask.session_id.clone() else {
            self.inbox_asks.remove(&key);
            self.start_ask(item, &panel, Some(seed), window, cx);
            return;
        };
        let Some(machine) = self.machine_of(None) else {
            panel.update(cx, |panel, cx| {
                panel.set_error(INBOX_NEEDS_MACHINE.to_owned(), cx)
            });
            return;
        };
        let cancel = run_id.map(|run_id| {
            machine.request::<SessionsCancel>(
                SessionCancelParams {
                    session_id: session_id.clone(),
                    run_id: Some(run_id),
                    agents: None,
                    app: None,
                },
                cx,
            )
        });
        self.inbox_asks
            .get_mut(&key)
            .expect("Ask exists")
            .restarting = true;
        let item = item.clone();
        cx.spawn_in(window, async move |workspace, cx| {
            let stopped = match cancel {
                Some(cancel) => cancel.await.map(|_| ()).map_err(|error| error.to_string()),
                None => Ok(()),
            };
            let deleted =
                match stopped {
                    Ok(()) => {
                        let Ok(request) = cx.update(|_, cx| {
                            machine.request::<SessionsDelete>(
                                SessionDeleteParams {
                                    project_id: seed.project_id.clone(),
                                    session_id,
                                    app: None,
                                },
                                cx,
                            )
                        }) else {
                            return;
                        };
                        match request.await {
                            Ok(result) if result.deleted => Ok(()),
                            Ok(_) => Err("The conversation was not deleted. Try restarting again."
                                .to_owned()),
                            Err(error) => Err(error.to_string()),
                        }
                    }
                    Err(error) => Err(error),
                };
            let _ = workspace.update_in(cx, |workspace, window, cx| match deleted {
                Ok(_) => {
                    let panel = workspace
                        .inbox_asks
                        .remove(&key)
                        .and_then(|ask| ask.panel.upgrade())
                        .unwrap_or(panel);
                    workspace.start_ask(&item, &panel, Some(seed), window, cx);
                }
                Err(error) => {
                    if let Some(ask) = workspace.inbox_asks.get_mut(&key) {
                        ask.restarting = false;
                        if let Some(panel) = ask.panel.upgrade() {
                            panel.update(cx, |panel, cx| panel.set_error(error, cx));
                        }
                    }
                }
            });
        })
        .detach();
    }
}

impl AskBody {
    fn view(&self) -> gpui::AnyView {
        match self {
            Self::Draft(draft) => draft.clone().into(),
            Self::Live(view) => view.clone().into(),
        }
    }
}
