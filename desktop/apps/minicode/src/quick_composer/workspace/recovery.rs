use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, AsyncApp, Task};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::sessions::{
    SessionDraftParams, SessionSelectWorktreeParams, SessionsDraft, SessionsSelectWorktree,
};

use super::{Launch, QuickWorkspace, WorktreeCheck, check_worktree, prepare_launch};
use crate::machine::Machine;
use minicode_app_core::problem::problem;

#[derive(Clone, Debug, PartialEq)]
struct Prepared {
    project: String,
    cwd: String,
    choice: QuickWorkspace,
    launch: Launch,
    uncertain: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkspacePreparation(Rc<RefCell<Option<Prepared>>>);

impl WorkspacePreparation {
    pub fn is_prepared(&self) -> bool {
        self.0
            .borrow()
            .as_ref()
            .is_some_and(|prepared| prepared.launch.worktree_cwd.is_some())
    }

    pub fn prepare(
        &self,
        machine: Machine,
        project: String,
        cwd: String,
        choice: QuickWorkspace,
        cx: &App,
    ) -> Task<Result<Launch, String>> {
        if let Some(prepared) = self.0.borrow().as_ref()
            && prepared.project == project
            && prepared.cwd == cwd
            && prepared.choice == choice
        {
            return Task::ready(Ok(prepared.launch.clone()));
        }
        let prepared = prepare_launch(machine, project.clone(), cwd.clone(), choice.clone(), cx);
        let state = self.clone();
        cx.spawn(async move |_| {
            let launch = prepared.await?;
            *state.0.borrow_mut() = Some(Prepared {
                project,
                cwd,
                choice,
                launch: launch.clone(),
                uncertain: None,
            });
            Ok(launch)
        })
    }

    pub fn uncertain_context(&self) -> Option<(String, String, QuickWorkspace, String)> {
        let state = self.0.borrow();
        let prepared = state.as_ref()?;
        prepared.uncertain.as_ref()?;
        Some((
            prepared.project.clone(),
            prepared.cwd.clone(),
            prepared.choice.clone(),
            prepared.launch.worktree_cwd.clone()?,
        ))
    }

    pub fn clear(&self) {
        self.0.borrow_mut().take();
    }

    pub async fn select(
        &self,
        machine: &Machine,
        session_id: String,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        let prepared = self
            .0
            .borrow()
            .clone()
            .expect("workspace is prepared before selection");
        if prepared.launch.worktree_cwd.is_none() {
            return Ok(());
        }
        let request = cx.update(|cx| match &prepared.uncertain {
            Some(command) => machine.retry::<SessionsSelectWorktree>(command, cx),
            None => machine.request::<SessionsSelectWorktree>(
                SessionSelectWorktreeParams {
                    session_id,
                    worktree_path: prepared.launch.worktree_cwd,
                    auto_worktree_branch: prepared.launch.auto_worktree_branch,
                    mode: None,
                    base: None,
                    app: None,
                },
                cx,
            ),
        });
        let result = request.await;
        if let Some(prepared) = self.0.borrow_mut().as_mut() {
            prepared.uncertain = match &result {
                Err(CommandError::Uncertain { command_id }) => Some(command_id.clone()),
                _ => None,
            };
        }
        result.map(|_| ()).map_err(problem)
    }
}

#[derive(Clone, Debug)]
enum DraftCommand {
    Select(String, Option<QuickWorkspace>),
    Save(String, SessionDraftParams, Option<QuickWorkspace>),
}

#[derive(Clone, Debug, Default)]
pub struct DraftPreparation(Rc<RefCell<Option<DraftCommand>>>);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SavedDraft {
    Submitted,
    Earlier,
}

impl DraftPreparation {
    fn settled<T>(&self, result: &Result<T, CommandError>) {
        if !matches!(result, Err(CommandError::Uncertain { .. })) {
            self.0.borrow_mut().take();
        }
    }

    pub fn save(
        &self,
        machine: Machine,
        params: SessionDraftParams,
        choice: Option<QuickWorkspace>,
        admission: Option<(WorktreeCheck, String)>,
        cx: &mut App,
    ) -> Task<Result<SavedDraft, String>> {
        if let Some((check, path)) = &admission
            && let Err(error) = check_worktree(&machine, Some(check), path, cx)
        {
            return Task::ready(Err(error));
        }
        let pending = self.0.borrow().clone();
        let state = self.clone();
        cx.spawn(async move |cx| {
            let mut earlier = false;
            let previous_choice = match &pending {
                Some(DraftCommand::Select(command, previous)) => {
                    let replay =
                        cx.update(|cx| machine.retry::<SessionsSelectWorktree>(command, cx));
                    let result = replay.await;
                    state.settled(&result);
                    result.map_err(problem)?;
                    previous.clone()
                }
                Some(DraftCommand::Save(command, saved, previous)) => {
                    let replay = cx.update(|cx| machine.retry::<SessionsDraft>(command, cx));
                    let result = replay.await;
                    state.settled(&result);
                    result.map_err(problem)?;
                    earlier = saved != &params;
                    previous.clone()
                }
                None => None,
            };
            if (pending.is_none() || previous_choice != choice)
                && let Some(workspace) = choice.as_ref().filter(|choice| choice.tree.is_none())
            {
                let selected = cx.update(|cx| {
                    let command = machine.prepare_command::<SessionsSelectWorktree>(
                        SessionSelectWorktreeParams {
                            session_id: params.session_id.clone(),
                            worktree_path: None,
                            mode: Some(workspace.mode),
                            base: (workspace.mode == super::WorkspaceMode::Worktree).then(|| {
                                workspace
                                    .base
                                    .clone()
                                    .unwrap_or_else(|| super::HEAD.to_owned())
                            }),
                            auto_worktree_branch: None,
                            app: None,
                        },
                        cx,
                    );
                    *state.0.borrow_mut() =
                        Some(DraftCommand::Select(command.command_id, choice.clone()));
                    command.answer
                });
                let result = selected.await;
                state.settled(&result);
                result.map_err(problem)?;
            }
            if let Some((check, path)) = admission {
                cx.update(|cx| check_worktree(&machine, Some(&check), &path, cx))?;
            }
            if matches!(pending, Some(DraftCommand::Save(..))) {
                return Ok(if earlier {
                    SavedDraft::Earlier
                } else {
                    SavedDraft::Submitted
                });
            }
            let saved = cx.update(|cx| {
                let command = machine.prepare_command::<SessionsDraft>(params.clone(), cx);
                *state.0.borrow_mut() =
                    Some(DraftCommand::Save(command.command_id, params, choice));
                command.answer
            });
            let result = saved.await;
            state.settled(&result);
            result.map(|_| SavedDraft::Submitted).map_err(problem)
        })
    }
}
