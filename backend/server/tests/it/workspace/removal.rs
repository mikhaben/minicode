use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::FutureExt;
use minicode_client::Step;
use minicode_git::{removal::SessionsOf::*, worktrees::WorktreeService};
use minicode_harness::api::{Admission, HarnessError, HarnessSignal, TurnOutcome};
use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::backend::{
    ClientReply, ClientRequestsTopic, ClientRespond, ClientRespondParams, NoParams,
};
use minicode_protocol::sessions::{
    Block, ContextUsage, HostProject, HostSession, ProjectsOpen, ProjectsOpenParams, SessionStatus,
    SessionsCancel, SessionsCreate,
};
use minicode_protocol::terminals::{TerminalRef, TerminalsKill};
use minicode_protocol::worktrees::{
    RemovalReason, WorktreeRemoval, WorktreesCreate, WorktreesCreateParams, WorktreesRemove,
    WorktreesRemoveParams,
};
use minicode_protocol::{AppId, ClientKind, Method};
use minicode_runtime::paths::TerminalsInPath;
use minicode_sessions::store::SaveEvent;
use minicode_testkit::{Call, ScriptStep, ScriptedHarness};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::fixtures::{Repository, Terminals};
use crate::flow::Follower;
use crate::sessions::{Engine, Fixture, Wiring, fields, user};
use crate::support::daemon::{Daemon, DaemonOptions, TestClient, wait_for_file};
use crate::support::pause::{self, reached, release};
use crate::terminals::{
    FEATURES, Shell, attach, create as create_terminal, create_request, terminal_id,
};

mod agents;
mod holds;
mod journal;
mod removals;
mod reviewed;
mod worktree_files;

const AFTER_JOURNAL: &str = "workspace.remove.after_journal";

pub(super) struct Removal {
    pub(super) repo: Repository,
    engine: Engine,
    pub(super) service: WorktreeService,
    terminals: Arc<Terminals>,
    root: PathBuf,
    pub(super) project: HostProject,
}

impl Removal {
    pub(super) async fn new() -> Removal {
        Removal::with(ScriptedHarness::new(Vec::new())).await
    }

    async fn with(harness: ScriptedHarness) -> Removal {
        let repo = Repository::new().await;
        repo.write("file", "initial\n");
        repo.commit_all("initial").await;
        let wiring = Wiring {
            git: Some(repo.runner.clone()),
            ..Wiring::default()
        };
        let engine = Engine::wired(Fixture::new().await, harness, Clock::system(), wiring).await;
        let root = std::fs::canonicalize(&repo.root).unwrap();
        let home = std::fs::canonicalize(repo.sandbox.home()).unwrap();
        let project = engine.core().open_project(text(&root)).await.unwrap();
        let terminals = Arc::new(Terminals::default());
        let service = engine.worktree_service(
            repo.runner.clone(),
            Some(home),
            Arc::clone(&terminals) as Arc<dyn TerminalsInPath>,
        );
        Removal {
            repo,
            engine,
            service,
            terminals,
            root,
            project,
        }
    }

    pub(super) async fn create(&self, branch: &str) -> PathBuf {
        self.create_on(branch, None).await
    }

    async fn reopen(&self, branch: &str) -> PathBuf {
        self.create_on(branch, Some(true)).await
    }

    async fn create_on(&self, branch: &str, existing: Option<bool>) -> PathBuf {
        let params = WorktreesCreateParams {
            project_id: self.project.id.clone(),
            branch: branch.to_owned(),
            existing,
            ..Default::default()
        };
        let created = self
            .service
            .create(params, &CancellationToken::new())
            .await
            .unwrap();
        PathBuf::from(created.worktree.path)
    }

    fn params(&self, path: &Path, force: bool, keep: bool) -> WorktreesRemoveParams {
        WorktreesRemoveParams {
            project_id: self.project.id.clone(),
            path: text(path),
            force: Some(force),
            keep_sessions: Some(keep),
            ..Default::default()
        }
    }

    async fn remove(&self, path: &Path, force: bool, keep: bool) -> WorktreeRemoval {
        self.service
            .remove(self.params(path, force, keep), App(AppId::MINICODE))
            .await
            .unwrap()
    }

    async fn check(&self, path: &Path, force: bool) -> (bool, Option<RemovalReason>) {
        let checked = self
            .service
            .check_remove(self.params(path, force, false), &CancellationToken::new())
            .await
            .unwrap();
        (checked.removed, checked.reason)
    }

    async fn save(
        &self,
        cwd: &Path,
        id: &str,
        archived: bool,
        worktree: Option<&Path>,
    ) -> HostSession {
        let mut value = self
            .engine
            .fixture
            .session(id, vec![user("u", "Keep my conversation")]);
        value.project_id.clone_from(&self.project.id);
        value.created_at = 10;
        value.updated_at = 20;
        value.archived = archived;
        let session = &mut value.session;
        session.cwd = text(cwd);
        session.title = "Keep title".to_owned();
        session.branch = Some("feature".to_owned());
        session.provider_session_id = Some("provider".to_owned());
        session.context = Some(ContextUsage {
            used: 12,
            window: Some(100),
        });
        session.worktree_cwd = worktree.map(text);
        self.engine
            .fixture
            .save(&value, None, fields(), SaveEvent::Changed)
            .await;
        value
    }

    async fn journals(&self) -> usize {
        self.engine
            .fixture
            .rows("SELECT path FROM worktree_removals")
            .await
            .len()
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

type SessionPlace<'a> = (
    &'a str,
    Option<&'a str>,
    bool,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a ContextUsage>,
);

fn place(value: &HostSession) -> SessionPlace<'_> {
    let session = &value.session;
    (
        &session.cwd,
        session.worktree_cwd.as_deref(),
        session.worktree_removed,
        session.branch.as_deref(),
        session.provider_session_id.as_deref(),
        session.context.as_ref(),
    )
}

fn reason(removal: &WorktreeRemoval) -> Option<RemovalReason> {
    assert!(!removal.removed, "removed: {removal:?}");
    removal.reason
}

fn assert_detached(value: &HostSession, root: &Path, tree: &Path) {
    assert_eq!(
        place(value),
        (
            text(root).as_str(),
            Some(text(tree).as_str()),
            true,
            None,
            None,
            None
        )
    );
}

async fn session_in(removal: &Removal, tree: &Path) -> String {
    let params = json!({ "projectId": removal.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised", "worktreeCwd": text(tree) });
    removal
        .engine
        .command(SessionsCreate::NAME, "create", params)
        .await
        .unwrap()
        .session_id
}

pub(super) async fn daemon_with_worktree(
    repo: &Repository,
    env: Vec<(String, String)>,
) -> (Daemon, TestClient, String, String) {
    daemon_with_worktree_in(repo, env, None).await
}

async fn daemon_with_worktree_in(
    repo: &Repository,
    env: Vec<(String, String)>,
    shell: Option<&Shell>,
) -> (Daemon, TestClient, String, String) {
    let mut options = DaemonOptions {
        env: repo.daemon_env(),
    };
    options.env.extend(env);
    let daemon = match shell {
        Some(shell) => shell.start(options),
        None => Daemon::start(options),
    };
    let client = daemon.connect().await;
    let project = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            app: None,
            cwd: text(&repo.root),
        })
        .await
        .unwrap();
    let created = client
        .call::<WorktreesCreate>(WorktreesCreateParams {
            project_id: project.id.clone(),
            branch: "feature".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    (daemon, client, project.id, created.worktree.path)
}

impl Removal {
    async fn listed(&self, path: &Path) -> minicode_protocol::worktrees::Worktree {
        let listed = self
            .service
            .list(&self.project.id, &CancellationToken::new())
            .await
            .unwrap();
        listed
            .worktrees
            .into_iter()
            .find(|tree| Path::new(&tree.path) == path)
            .unwrap_or_else(|| panic!("{path:?} is listed"))
    }

    async fn commit_in(&self, tree: &Path, name: &str) {
        std::fs::write(tree.join(name), format!("{name}\n")).unwrap();
        self.repo.git_in(tree, &["add", "-A"]).await;
        self.repo.git_in(tree, &["commit", "-qm", name]).await;
    }
}
