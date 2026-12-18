use minicode_kernel::LogCause;
use std::path::{Path, PathBuf};

use futures::future::{BoxFuture, join_all};
use tokio::sync::oneshot;

use super::{CoreMsg, SessionCore, SessionCoreHandle, queue};
use crate::command::{ParsedCommand, SelectWorktree, SelectedCheckout, WorktreeSelection};
use crate::decide::CommandContext;
use crate::effects;
use crate::errors::SessionError;
use crate::ports::SessionWorktrees;
use crate::removals::{self, RemovalJournal, RemovalJournalEntry, WorktreeIdentity};
use crate::store::{SaveEvent, SessionStore, publish_saved};
use minicode_display::session_title::session_display_title;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, SessionId, testing};
use minicode_platform::fs::paths::{canonical_path, contains_path};
use minicode_platform::store::Store;
use minicode_protocol::AppId;
use minicode_protocol::sessions::{
    CommandReceipt, HostProject, HostSession, Session, WorkspaceMode,
};
use minicode_runtime::receipts;
use minicode_transcript::worktrees::{SelectedWorktree, session_work_cwd};

const SELECT_BEFORE_RESOLVE: &str = "sessions.create.before_resolve";

const SELECT_AFTER_LIST: &str = "sessions.select_worktree.after_list";

pub(crate) enum WorktreeMsg {
    Providers {
        reply: oneshot::Sender<Vec<(String, String)>>,
    },
    StopIdle {
        session_id: String,
        reply: oneshot::Sender<Result<bool, SessionError>>,
    },
    Detach {
        path: PathBuf,
        main: String,
        home: Option<PathBuf>,
        identity: Option<WorktreeIdentity>,
        expected: Option<Vec<String>>,
        reply: oneshot::Sender<Result<Vec<RemovalJournalEntry>, SessionError>>,
    },
    Finish {
        path: String,
        restore: Vec<RemovalJournalEntry>,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    BranchNamed {
        session_id: String,
        temporary: String,
        branch: String,
    },
}

impl SessionCoreHandle {
    pub(crate) async fn cleanup_subtree_settled(&self, id: &str) -> Result<bool, BackendError> {
        let (id, agents) = (id.to_owned(), self.deps.agents.clone());
        Ok(SessionStore::read(&self.store, move |conn| match agents {
            Some(agents) => Ok(agents.subtree_settled(conn, &id)?),
            None => Ok(true),
        })
        .await?)
    }
    pub(crate) async fn branch_named(
        &self,
        id: &SessionId,
        temporary: String,
        branch: String,
    ) -> Result<(), BackendError> {
        self.send_worktree_msg(WorktreeMsg::BranchNamed {
            session_id: id.0.clone(),
            temporary,
            branch,
        })
        .await
    }

    pub async fn projects(&self) -> Result<Vec<HostProject>, BackendError> {
        Ok(SessionStore::read(&self.store, SessionStore::projects).await?)
    }

    pub async fn project(&self, id: &str) -> Result<HostProject, BackendError> {
        let id = id.to_owned();
        Ok(SessionStore::read(&self.store, move |conn| SessionStore::project(conn, &id)).await?)
    }

    pub async fn session_ids_in_path(
        &self,
        path: &Path,
        home: Option<&Path>,
    ) -> Result<Vec<String>, BackendError> {
        let folders = SessionStore::read(&self.store, SessionStore::working_folders).await?;
        let (path, home) = (path.to_owned(), home.map(Path::to_owned));
        blocking(move || {
            folders
                .into_iter()
                .filter(|(_, cwd)| removals::working_inside(&path, cwd, home.as_deref()))
                .map(|(id, _)| id)
                .collect()
        })
        .await
    }

    pub fn providers_in_path<'a>(
        &'a self,
        path: &'a Path,
    ) -> BoxFuture<'a, Result<Vec<String>, BackendError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send_worktree_msg(WorktreeMsg::Providers { reply })
                .await?;
            let live = answer.await.map_err(|_| SessionError::Stopping)?;
            let path = path.to_owned();
            blocking(move || {
                live.into_iter()
                    .filter(|(_, cwd)| contains_path(&path, Path::new(cwd)))
                    .map(|(id, _)| id)
                    .collect()
            })
            .await
        })
    }

    pub fn forget_idle_providers(&self, ids: Vec<String>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let stops = ids.into_iter().map(|session_id| async move {
                let (reply, answer) = oneshot::channel();
                let stopped = self
                    .send_worktree_msg(WorktreeMsg::StopIdle {
                        session_id: session_id.clone(),
                        reply,
                    })
                    .await;
                let outcome = match stopped {
                    Ok(()) => answer.await.unwrap_or(Err(SessionError::Stopping)),
                    Err(error) => Err(SessionError::Wire(error)),
                };
                if let Err(error) = outcome {
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "sessions.forget_idle",
                        subsystem = "sessions",
                        outcome = "error",
                        session = %session_id,
                        "cannot stop an idle harness process before a removal: {error}"
                    );
                }
            });
            join_all(stops).await;
        })
    }

    pub fn detach_for_removal<'a>(
        &'a self,
        path: &'a Path,
        main: &'a Path,
        home: Option<&'a Path>,
        identity: Option<WorktreeIdentity>,
        expected: Option<Vec<String>>,
    ) -> BoxFuture<'a, Result<Vec<RemovalJournalEntry>, BackendError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            let detach = WorktreeMsg::Detach {
                path: path.to_owned(),
                main: main.to_string_lossy().into_owned(),
                home: home.map(Path::to_owned),
                identity,
                expected,
                reply,
            };
            self.send_worktree_msg(detach).await?;
            Ok(answer.await.map_err(|_| SessionError::Stopping)??)
        })
    }

    pub fn finish_removal<'a>(
        &'a self,
        path: &'a Path,
        restore: Vec<RemovalJournalEntry>,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            let finish = WorktreeMsg::Finish {
                path: path.to_string_lossy().into_owned(),
                restore,
                reply,
            };
            self.send_worktree_msg(finish).await?;
            Ok(answer.await.map_err(|_| SessionError::Stopping)??)
        })
    }

    pub async fn removal_journal(
        &self,
        path: &Path,
    ) -> Result<Option<RemovalJournal>, BackendError> {
        let path = path.to_string_lossy().into_owned();
        Ok(SessionStore::read(&self.store, move |conn| removals::journal(conn, &path)).await?)
    }

    async fn send_worktree_msg(&self, message: WorktreeMsg) -> Result<(), BackendError> {
        self.inbox
            .send(CoreMsg::Worktrees(message))
            .await
            .map_err(|_| SessionError::Stopping.into())
    }

    pub(super) async fn read_off_core(
        &self,
        command: &mut ParsedCommand,
        ctx: &CommandContext,
    ) -> Result<Option<CommandReceipt>, BackendError> {
        let reads = match &*command {
            ParsedCommand::Create(create) => create.params.worktree_cwd.is_some(),
            ParsedCommand::SelectWorktree(_) => true,
            _ => false,
        };
        if !reads {
            return Ok(None);
        }
        let signature = queue::signature(command, ctx);
        if let Some(receipt) = stored_receipt(&self.store, &ctx.command_id, signature).await? {
            return Ok(Some(receipt));
        }
        match command {
            ParsedCommand::Create(create) => {
                pause(SELECT_BEFORE_RESOLVE).await?;
                let requested = create.params.worktree_cwd.clone();
                let project = self.project(&create.params.project_id).await?;
                let cwd = self
                    .git()?
                    .resolve(Path::new(&project.cwd), requested.as_deref())
                    .await?;
                create.selected = Some(SelectedCheckout {
                    project_cwd: project.cwd,
                    cwd: utf8(&cwd)?,
                });
            }
            ParsedCommand::SelectWorktree(select) => {
                let resolved = self.selection(select, ctx.owner).await?;
                pause(SELECT_AFTER_LIST).await?;
                select.resolved = Some(resolved);
            }
            _ => {}
        }
        Ok(None)
    }

    async fn selection(
        &self,
        select: &SelectWorktree,
        owner: AppId,
    ) -> Result<WorktreeSelection, BackendError> {
        let params = &select.params;
        let id = params.session_id.clone();
        let session = SessionStore::read(&self.store, move |conn| SessionStore::find(conn, &id))
            .await?
            .filter(|session| session.app == owner)
            .ok_or_else(|| SessionError::SessionNotFound(params.session_id.clone()))?;
        let project = self.project(&session.project_id).await?;
        let target = params.worktree_path.clone().or_else(|| {
            (params.mode == Some(WorkspaceMode::Current) && session.session.worktree_removed)
                .then(|| project.cwd.clone())
        });
        let Some(target) = target else {
            return Ok(WorktreeSelection {
                project,
                tree: None,
                children_running: false,
                switching: false,
            });
        };
        let trees = self.git()?.list(Path::new(&project.cwd)).await?;
        let found = blocking(move || {
            let wanted = canonical_path(Path::new(&target));
            trees
                .into_iter()
                .find(|tree| !tree.missing && canonical_path(&tree.path) == wanted)
        })
        .await?;
        let Some(tree) = found else {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "Choose a registered worktree of this project",
            )
            .with_reason("worktree_unavailable"));
        };
        Ok(WorktreeSelection {
            project,
            tree: Some(SelectedWorktree {
                path: utf8(&tree.path)?,
                branch: tree.branch,
            }),
            children_running: false,
            switching: false,
        })
    }

    fn git(&self) -> Result<&dyn SessionWorktrees, BackendError> {
        self.deps.worktrees.as_deref().ok_or_else(|| {
            BackendError::new(
                ErrorCode::Unavailable,
                "this daemon can't read a session's worktrees",
            )
        })
    }
}

impl SessionCore {
    pub(super) fn claim_of(&self, session: &Session) -> (PathBuf, String) {
        let product = self
            .state
            .harnesses
            .get(&session.harness)
            .map_or("", |harness| harness.display_name.as_str());
        (
            canonical_path(Path::new(session_work_cwd(session))),
            session_display_title(&session.title, session.harness, product).to_owned(),
        )
    }

    pub(super) async fn worktrees(&mut self, message: WorktreeMsg) -> Option<String> {
        match message {
            WorktreeMsg::Providers { reply } => {
                let live = self
                    .state
                    .sessions
                    .iter()
                    .filter(|(id, state)| {
                        state.run.is_some()
                            || self
                                .runtime
                                .get(*id)
                                .is_some_and(|runtime| runtime.process.is_some())
                    })
                    .map(|(id, state)| {
                        let cwd = session_work_cwd(&state.value.session).to_owned();
                        (id.clone(), cwd)
                    })
                    .collect();
                let _ = reply.send(live);
                None
            }
            WorktreeMsg::StopIdle { session_id, reply } => {
                if self.running(&session_id).is_some() {
                    let _ = reply.send(Ok(false));
                } else {
                    self.stop(&session_id, reply);
                }
                Some(session_id)
            }
            WorktreeMsg::Detach {
                path,
                main,
                home,
                identity,
                expected,
                reply,
            } => {
                let _ = reply.send(self.detach(path, main, home, identity, expected).await);
                None
            }
            WorktreeMsg::Finish {
                path,
                restore,
                reply,
            } => {
                let _ = reply.send(self.finish(path, restore).await);
                None
            }
            WorktreeMsg::BranchNamed {
                session_id,
                temporary,
                branch,
            } => {
                self.branch_named(&session_id, &temporary, branch).await;
                Some(session_id)
            }
        }
    }

    pub(super) async fn check_selection(
        &mut self,
        command: &mut ParsedCommand,
    ) -> Result<(), SessionError> {
        let ParsedCommand::SelectWorktree(select) = command else {
            return Ok(());
        };
        let parent = select.params.session_id.clone();
        let Some(resolved) = &mut select.resolved else {
            return Ok(());
        };
        let target = resolved
            .tree
            .as_ref()
            .map_or(&resolved.project.cwd, |tree| &tree.path)
            .clone();
        resolved.switching = self
            .switches
            .is_switching(&canonical_path(Path::new(&target)));
        resolved.children_running = self.children_running(&parent).await?;
        if let Some(paths) = &self.paths {
            paths.assert_not_removing(Path::new(&target))?;
        }
        Ok(())
    }

    pub(super) fn check_not_removing(&self, command: &ParsedCommand) -> Result<(), SessionError> {
        let turn = matches!(
            command,
            ParsedCommand::Send(_) | ParsedCommand::Compact(_) | ParsedCommand::EditLastTurn(_)
        );
        let (Some(paths), true, Some(session_id)) = (&self.paths, turn, command.session_id())
        else {
            return Ok(());
        };
        let Some(state) = self.state.sessions.get(session_id) else {
            return Ok(());
        };
        let cwd = session_work_cwd(&state.value.session);
        if cwd != "~" {
            paths.assert_not_removing(Path::new(cwd))?;
        }
        Ok(())
    }

    async fn flush_all(&mut self) -> Result<(), SessionError> {
        let ids: Vec<String> = self.state.sessions.keys().cloned().collect();
        for session_id in ids {
            self.flush(&session_id).await?;
        }
        Ok(())
    }

    async fn detach(
        &mut self,
        path: PathBuf,
        main: String,
        home: Option<PathBuf>,
        identity: Option<WorktreeIdentity>,
        expected: Option<Vec<String>>,
    ) -> Result<Vec<RemovalJournalEntry>, SessionError> {
        self.flush_all().await?;
        let (now, agents) = (self.clock.now_ms(), self.agents.clone());
        let moved = SessionStore::write(&self.store, move |tx| {
            let (home, identity) = (home.as_deref(), identity.as_ref());
            let expected = expected.as_deref();
            let agents = agents.as_deref();
            removals::detach_in(tx, &path, &main, home, identity, expected, now, agents)
        })
        .await?;
        let mut journal = Vec::with_capacity(moved.len());
        for (entry, next) in moved {
            self.saved_elsewhere(&next);
            journal.push(entry);
        }
        Ok(journal)
    }

    async fn finish(
        &mut self,
        path: String,
        restore: Vec<RemovalJournalEntry>,
    ) -> Result<(), SessionError> {
        self.flush_all().await?;
        let agents = self.agents.clone();
        let saved = SessionStore::write(&self.store, move |tx| {
            removals::finish_in(tx, &path, &restore, agents.as_deref())
        })
        .await?;
        for value in saved {
            self.saved_elsewhere(&value);
        }
        Ok(())
    }

    pub(super) async fn vanished_worktree(&self, session_id: &str) -> Option<(PathBuf, PathBuf)> {
        let state = self.state.sessions.get(session_id)?;
        if state.value.session.worktree_removed {
            return None;
        }
        let path = PathBuf::from(session_work_cwd(&state.value.session));
        let project_id = state.value.project_id.clone();
        let project = SessionStore::read(&self.store, move |conn| {
            SessionStore::project(conn, &project_id)
        })
        .await
        .ok()?;
        let main = PathBuf::from(project.cwd);
        tokio::task::spawn_blocking(move || {
            removals::vanished(&path, &main).then_some((path, main))
        })
        .await
        .ok()
        .flatten()
    }

    pub(super) async fn detach_vanished(&mut self, path: PathBuf, main: PathBuf) {
        let journal = path.to_string_lossy().into_owned();
        let main = main.to_string_lossy().into_owned();
        let moved = match self.detach(path, main, None, None, None).await {
            Ok(_) => self.finish(journal, Vec::new()).await,
            Err(error) => Err(error),
        };
        if let Err(error) = moved {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "worktrees.remove",
                subsystem = "sessions",
                outcome = "error",
                "cannot move the sessions of a worktree deleted outside the app: {error}"
            );
        }
    }

    fn saved_elsewhere(&mut self, value: &HostSession) {
        if let Some(state) = self.state.sessions.get_mut(&value.session.id) {
            state.saved = value.clone();
            state.value = value.clone();
            state.history_shed = false;
        }
        publish_saved(&self.events, value);
    }

    async fn branch_named(&mut self, session_id: &str, temporary: &str, branch: String) {
        let loaded = match self.load(session_id).await {
            Ok(()) => self.flush(session_id).await,
            Err(error) => Err(error),
        };
        if loaded.is_err() {
            return;
        }
        let Some(state) = self.state.sessions.get(session_id) else {
            return;
        };
        if state.value.auto_worktree_branch.as_deref() != Some(temporary)
            || state.value.session.worktree_removed
        {
            return;
        }
        let mut next = state.clone();
        next.value.auto_worktree_branch = None;
        next.value.session.branch = Some(branch);
        next.pending.fields = true;
        let changed = next.pending.clone();
        let updated_at = next.value.updated_at;
        let saved = effects::persist(
            &self.store,
            &mut next,
            &changed,
            &SaveEvent::Changed,
            updated_at,
            &self.agents,
        )
        .await;
        self.state.sessions.insert(session_id.to_owned(), next);
        match saved {
            Ok(()) => {
                if let Some(state) = self.state.sessions.get(session_id) {
                    publish_saved(&self.events, &state.value);
                }
            }
            Err(error) => self.save_failed(session_id, &error),
        }
    }
}

fn utf8(path: &Path) -> Result<String, BackendError> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        BackendError::new(
            ErrorCode::BadRequest,
            format!("{} isn't valid UTF-8", path.display()),
        )
        .with_reason("worktree_unavailable")
    })
}

async fn pause(point: &'static str) -> Result<(), BackendError> {
    tokio::task::spawn_blocking(move || testing::pause(point))
        .await
        .map_err(|error| {
            BackendError::new(ErrorCode::Internal, format!("a test pause failed: {error}"))
        })
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, BackendError> {
    tokio::task::spawn_blocking(work).await.map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("a folder check stopped: {error}"),
        )
    })
}

async fn stored_receipt(
    store: &Store,
    command_id: &CommandId,
    signature: String,
) -> Result<Option<CommandReceipt>, BackendError> {
    let command_id = command_id.clone();
    store
        .read(move |conn| {
            let tx = conn.unchecked_transaction()?;
            Ok(receipts::lookup(&tx, &command_id, &signature))
        })
        .await
        .map_err(SessionError::from)?
}
