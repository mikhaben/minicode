use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{App, Task};
use minicode_app_client::rules::workspace_tabs::same_project_path;
use minicode_app_client::rules::worktrees::temporary_worktree_branch_name;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::sessions::{
    SessionDraftParams, SessionSendParams, SessionsSend, WorkspaceMode,
};
use minicode_connection::minicode_protocol::worktrees::{
    Worktree, WorktreesCreate, WorktreesCreateParams,
};

use crate::machine::Machine;
use minicode_app_core::problem::problem;
use minicode_source_control::worktrees::list;

#[path = "workspace/recovery.rs"]
mod recovery;
pub use recovery::{DraftPreparation, SavedDraft, WorkspacePreparation};

pub const WORKTREE_GONE: &str =
    "This worktree is no longer available. Select another working copy.";
const HEAD: &str = "HEAD";

pub type WorktreeCheck = Rc<dyn Fn(&str, &mut App) -> Result<(), String>>;

pub fn check_worktree(
    machine: &Machine,
    check: Option<&WorktreeCheck>,
    path: &str,
    cx: &mut App,
) -> Result<(), String> {
    let Some(check) = check else { return Ok(()) };
    let (env, path) = crate::scope::host_path(path);
    let env = env.or_else(|| {
        (machine.id != minicode_connection::machines::MachineId::local())
            .then(|| machine.id.0.clone())
    });
    check(&crate::scope::Scope { env }.path(&path), cx)
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuickWorkspace {
    pub mode: WorkspaceMode,
    pub base: Option<String>,
    pub tree: Option<Worktree>,
}

impl Default for QuickWorkspace {
    fn default() -> Self {
        Self {
            mode: WorkspaceMode::Current,
            base: None,
            tree: None,
        }
    }
}

impl QuickWorkspace {
    pub fn checkout<'a>(&'a self, cwd: &'a str) -> &'a str {
        self.tree.as_ref().map_or(cwd, |tree| tree.path.as_str())
    }

    pub fn in_worktree(&self) -> bool {
        self.tree.as_ref().is_some_and(|tree| !tree.is_main)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitKind {
    Workspace,
    Base,
    Branch,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launch {
    pub worktree_cwd: Option<String>,
    pub auto_worktree_branch: Option<String>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

pub fn prepare_draft_launch(
    machine: Machine,
    project_id: String,
    cwd: String,
    choice: QuickWorkspace,
    cx: &App,
) -> Task<Result<Launch, String>> {
    if choice.mode == WorkspaceMode::Worktree {
        Task::ready(Ok(Launch::default()))
    } else {
        prepare_launch(machine, project_id, cwd, choice, cx)
    }
}

pub fn save_draft(
    machine: Machine,
    params: SessionDraftParams,
    choice: Option<QuickWorkspace>,
    admission: Option<(WorktreeCheck, String)>,
    preparation: DraftPreparation,
    cx: &mut App,
) -> Task<Result<recovery::SavedDraft, String>> {
    preparation.save(machine, params, choice, admission, cx)
}

pub(crate) enum SendFailure {
    Setup(String),
    Command(CommandError),
}

impl From<String> for SendFailure {
    fn from(error: String) -> Self {
        Self::Setup(error)
    }
}

impl SendFailure {
    pub(crate) fn into_message(self) -> String {
        match self {
            Self::Setup(error) => error,
            Self::Command(error) => problem(error),
        }
    }
}

pub(crate) fn send_existing(
    machine: Machine,
    project: (String, String),
    choice: QuickWorkspace,
    params: SessionSendParams,
    admission: Option<(WorktreeCheck, String)>,
    preparation: WorkspacePreparation,
    cx: &App,
) -> Task<Result<(), SendFailure>> {
    let (project_id, cwd) = project;
    let fallback = admission
        .as_ref()
        .map(|(_, path)| path.clone())
        .unwrap_or_else(|| choice.checkout(&cwd).to_owned());
    let check = admission.map(|(check, _)| check);
    let prepared = preparation.prepare(machine.clone(), project_id, cwd, choice, cx);
    cx.spawn(async move |cx| {
        let prepared = prepared.await?;
        let path = prepared.worktree_cwd.clone().unwrap_or(fallback);
        cx.update(|cx| check_worktree(&machine, check.as_ref(), &path, cx))?;
        preparation
            .select(&machine, params.session_id.clone(), cx)
            .await?;
        cx.update(|cx| check_worktree(&machine, check.as_ref(), &path, cx))?;
        cx.update(|cx| machine.request::<SessionsSend>(params, cx))
            .await
            .map(|_| preparation.clear())
            .map_err(SendFailure::Command)
    })
}

pub fn prepare_launch(
    machine: Machine,
    project_id: String,
    cwd: String,
    choice: QuickWorkspace,
    cx: &App,
) -> Task<Result<Launch, String>> {
    if choice.mode == WorkspaceMode::Worktree {
        let branch = temporary_worktree_branch_name(&uuid::Uuid::new_v4().to_string(), now_ms());
        let created = machine.request::<WorktreesCreate>(
            WorktreesCreateParams {
                project_id,
                branch: branch.clone(),
                base: Some(choice.base.unwrap_or_else(|| HEAD.to_owned())),
                existing: Some(false),
                cwd: Some(cwd),
                app: None,
            },
            cx,
        );
        return cx.spawn(async move |_| {
            let created = created.await.map_err(problem)?;
            Ok(Launch {
                worktree_cwd: Some(created.worktree.path),
                auto_worktree_branch: Some(branch),
            })
        });
    }
    let Some(chosen) = choice.tree else {
        return Task::ready(Ok(Launch::default()));
    };
    let listed = list(machine, cwd.clone(), cx);
    cx.spawn(async move |_| {
        let listed = listed.await?;
        let tree = listed
            .worktrees
            .into_iter()
            .find(|tree| !tree.missing && same_project_path(&tree.path, &chosen.path))
            .ok_or_else(|| WORKTREE_GONE.to_owned())?;
        Ok(if same_project_path(&tree.path, &cwd) {
            Launch::default()
        } else {
            Launch {
                worktree_cwd: Some(tree.path),
                auto_worktree_branch: None,
            }
        })
    })
}
