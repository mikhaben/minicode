use super::*;
use gpui::App;
use minicode_app_client::rules::workspace_tabs::{
    ProjectReturnDecision, TabSession, plan_project_return, reconcile_project_return,
};

impl Workspace {
    pub(crate) fn select_project(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_project(Some(path), window, cx);
        self.return_to_project(path, window, cx);
    }

    fn reusable_project_draft(&self, id: &str, cx: &App) -> bool {
        if unscoped(id).0.is_some()
            || self
                .new_sessions
                .get(id)
                .is_some_and(|(draft, _)| host_path(draft.read(cx).cwd()).0.is_some())
        {
            return false;
        }
        self.retargetable_chat(id, cx)
    }

    fn retargetable_chat(&self, id: &str, cx: &App) -> bool {
        if let Some((draft, _)) = self.new_sessions.get(id) {
            let draft = draft.read(cx);
            return draft.can_retarget_project();
        }
        self.views.get(id).is_some_and(|(view, _)| {
            let view = view.read(cx);
            view.outgoing().is_empty()
                && !view.composer().read(cx).is_busy()
                && view.live().value().is_some_and(|host| {
                    !host.session.busy
                        && !host.session.blocks.iter().any(|block| {
                            matches!(
                                block.as_ref(),
                                minicode_connection::minicode_protocol::sessions::Block::User(_)
                            )
                        })
                })
        })
    }

    pub(super) fn project_tab_sessions(&self, cx: &App) -> Vec<TabSession> {
        let mut sessions = self.tab_sessions();
        sessions.extend(self.new_sessions.iter().map(|(id, (draft, _))| TabSession {
            id: id.clone(),
            cwd: draft.read(cx).cwd().to_owned(),
            worktree_cwd: None,
        }));
        sessions
    }

    pub(super) fn remember_project_pane(&mut self, cx: &App) {
        if self.decks.active_id().is_none() {
            return;
        }
        self.project_return = reconcile_project_return(
            &self.project_return,
            self.decks.tabs(),
            &self.project_tab_sessions(cx),
            self.decks.active_id().unwrap_or_default(),
        );
    }

    pub(super) fn open_project_run(
        &mut self,
        projects: Vec<(String, String)>,
        into: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.decks.active_id().unwrap_or_default().to_owned();
        let seed_id = self.decks.active().map(|tab| tab.focused_id.as_str());
        let seed = seed_id.and_then(|id| {
            if let Some((draft, _)) = self.new_sessions.get(id) {
                draft.read(cx).preferred_start().cloned()
            } else {
                self.sessions
                    .rows()
                    .find(|row| row.id == id)
                    .map(|row| crate::new_session::Start {
                        choice: minicode_app_client::rules::new_chat::NewChatChoice {
                            harness: row.harness,
                            model: row.model.clone(),
                            model_settings: row.model_settings.clone(),
                        },
                        access: row.runtime_mode,
                    })
            }
        });
        let mut beside = self.decks.active_id().map(str::to_owned);
        let memory = self.project_return.clone();
        let mut reused = false;
        for (project_id, cwd) in projects {
            let into = (!reused)
                .then_some(into.as_ref())
                .flatten()
                .filter(|id| self.retargetable_chat(id, cx));
            let decision = match into {
                Some(id) => ProjectReturnDecision::ReuseBlank {
                    session_id: id.clone(),
                },
                None => plan_project_return(
                    &memory,
                    self.decks.tabs(),
                    &self.project_tab_sessions(cx),
                    &active,
                    &cwd,
                    |id| !reused && self.reusable_project_draft(id, cx),
                ),
            };
            match decision {
                ProjectReturnDecision::Keep => {}
                ProjectReturnDecision::Activate { tab_id, pane_id } => {
                    self.decks.focus_project_pane(&tab_id, &pane_id);
                }
                ProjectReturnDecision::ReuseBlank { session_id } => {
                    reused = true;
                    let target_env = unscoped(&project_id).0;
                    let previous = self
                        .new_sessions
                        .get(&session_id)
                        .map(|(draft, _)| draft.clone());
                    if let Some(draft) = previous
                        .as_ref()
                        .filter(|draft| host_path(draft.read(cx).cwd()).0 == target_env)
                    {
                        draft.update(cx, |draft, cx| {
                            draft.retarget(unscoped(&project_id).1, cwd, cx)
                        });
                    } else {
                        let source = self.views.get(&session_id).map(|(view, _)| view.clone());
                        let carried = previous
                            .as_ref()
                            .map(|draft| draft.read(cx).retarget_draft(cx));
                        let unsent = source.as_ref().and_then(|view| view.read(cx).draft(cx));
                        if let Some(draft) = self.start_draft(
                            target_env,
                            &project_id,
                            cwd,
                            Some(&session_id),
                            window,
                            cx,
                        ) {
                            draft.update(cx, |draft, cx| {
                                if let Some(carried) = carried {
                                    draft.restore_retarget(carried, cx);
                                } else {
                                    draft.seed_project(seed.clone(), cx);
                                    if let Some(mut unsent) = unsent {
                                        unsent.workspace_preparation = Default::default();
                                        draft.restore(unsent, cx);
                                    }
                                }
                            });
                            if previous.is_some() {
                                self.new_sessions.remove(&session_id);
                            }
                            if let Some(source) = source {
                                let key = source.read(cx).key().clone();
                                self.views.remove(&session_id);
                                self.offline_views.remove(&session_id);
                                self.drafts.keep(key, None);
                            }
                        }
                    }
                    if let Some(tab) = self
                        .decks
                        .session_tab(&session_id)
                        .map(|tab| tab.id.clone())
                    {
                        self.decks.select(&tab);
                    }
                }
                ProjectReturnDecision::Create => {
                    let env = unscoped(&project_id).0;
                    if let Some(draft) = self.start_draft(env, &project_id, cwd, None, window, cx) {
                        draft.update(cx, |draft, cx| draft.seed_project(seed.clone(), cx));
                        if let Some(id) = self.decks.active_id().map(str::to_owned) {
                            self.decks.move_beside(&id, beside.as_deref());
                            beside = Some(id);
                        }
                    }
                }
            }
        }
        self.show_active(window, cx);
    }

    pub(super) fn return_to_project(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(project) = self
            .sessions
            .projects()
            .iter()
            .find(|p| same_project_path(&p.cwd, path))
        {
            self.open_project_run(
                vec![(project.id.clone(), project.cwd.clone())],
                None,
                window,
                cx,
            );
        }
    }

    pub(super) fn change_chat_project(
        &mut self,
        session_id: &str,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(project) = self
            .sessions
            .projects()
            .iter()
            .find(|project| same_project_path(&project.cwd, path))
        {
            self.open_project_run(
                vec![(project.id.clone(), project.cwd.clone())],
                Some(session_id.to_owned()),
                window,
                cx,
            );
        }
    }
}
