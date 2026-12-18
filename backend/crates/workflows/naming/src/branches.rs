use minicode_kernel::LogCause;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::NamingDeps;
use minicode_git::worktree_git::rename_host_worktree_branch;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{SessionId, testing};
use minicode_platform::fs::paths::canonical_path;
use minicode_protocol::HarnessId;
use minicode_protocol::settings::Settings;
use minicode_sessions::api::TextPrompt;
use minicode_sessions::ports::NamingRequest;
use minicode_transcript::worktrees::{
    branch_namer, configured_branch_name, configured_branch_prompt,
};

const BRANCH_BEFORE_RENAME: &str = "sessions.branch.before_rename";

const BRANCH_DONE: &str = "sessions.branch.done";

const BRANCH_TIMEOUT: Duration = Duration::from_secs(90);

pub(super) async fn name(deps: Arc<NamingDeps>, request: NamingRequest, stop: CancellationToken) {
    let Some(temporary) = request.temporary_branch.clone() else {
        return;
    };
    let namers: Vec<HarnessId> = deps
        .harnesses
        .iter()
        .filter(|harness| {
            harness
                .text_runs
                .as_ref()
                .is_some_and(|spec| spec.borrowable)
        })
        .map(|harness| harness.id)
        .collect();
    let Some(namer) = branch_namer(&namers, request.harness) else {
        tracing::warn!(
            event = "naming.branch",
            outcome = "unsupported",
            session = %request.session_id,
            "No installed harness supports branch naming; temporary branch kept"
        );
        return;
    };
    let Some(prepared) = stop
        .run_until_cancelled(prepare(&deps, &request, &temporary, namer))
        .await
    else {
        return;
    };
    let named = match prepared {
        Ok(Some(prepared)) => rename(&deps, &request, &temporary, prepared, &stop).await,
        Ok(None) => Ok(None),
        Err(error) => Err(error),
    };
    if let Err(error) = pause(BRANCH_DONE).await {
        tracing::warn!(error_kind = %error.cause(), event = "naming.branch", "a test pause failed: {error}");
    }
    let outcome = match named {
        Ok(Some(branch)) => {
            let id = SessionId(request.session_id.clone());
            deps.sessions.branch_named(&id, temporary, branch).await
        }
        Ok(None) => Ok(()),
        Err(error) => Err(error),
    };
    if let Err(error) = outcome {
        tracing::warn!(
            error_kind = %error.cause(),
            event = "naming.branch",
            subsystem = "naming",
            outcome = "error",
            session = %request.session_id,
            "the worktree branch keeps its temporary name: {error}"
        );
    }
}

struct Prepared {
    settings: Settings,
    branch: String,
    project_cwd: String,
}

async fn prepare(
    deps: &NamingDeps,
    request: &NamingRequest,
    temporary: &str,
    namer: HarnessId,
) -> Result<Option<Prepared>, BackendError> {
    let settings = deps.settings.snapshot().await?;
    let prompt = TextPrompt {
        cwd: PathBuf::from(&request.cwd),
        prompt: configured_branch_prompt(&request.message, &settings),
        timeout: Some(BRANCH_TIMEOUT),
        session_model: (namer == request.harness).then(|| request.model.clone()),
    };
    let label = format!("branch:{}", request.session_id);
    let reply = deps
        .sessions
        .text_runs()
        .prompt(namer, label, prompt)
        .await?;
    let Some(mut branch) = configured_branch_name(&reply, &settings) else {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "The naming model did not return a branch name; temporary branch kept",
        ));
    };
    if settings.worktrees_branch_naming_mode
        != minicode_protocol::settings::BranchNamingMode::Custom
    {
        branch = minicode_git::worktree_git::generated_branch_name(
            &deps.git,
            Path::new(&request.cwd),
            &branch,
        )
        .await?;
    }
    pause(BRANCH_BEFORE_RENAME).await?;
    naming_settings_kept(deps, &settings).await?;
    if !owns_temporary_branch(deps, request, temporary).await? {
        return Ok(None);
    }
    deps.paths.assert_not_removing(Path::new(&request.cwd))?;
    let project = deps.sessions.project(&request.project_id).await?;
    Ok(Some(Prepared {
        settings,
        branch,
        project_cwd: project.cwd,
    }))
}

async fn rename(
    deps: &NamingDeps,
    request: &NamingRequest,
    temporary: &str,
    prepared: Prepared,
    stop: &CancellationToken,
) -> Result<Option<String>, BackendError> {
    let Prepared {
        settings,
        branch,
        project_cwd,
    } = prepared;
    rename_host_worktree_branch(
        &deps.git,
        Path::new(&project_cwd),
        Path::new(&request.cwd),
        temporary,
        &branch,
        stop,
        || async {
            let guard = deps.paths.reserve_spawn(Path::new(&request.cwd))?;
            naming_settings_kept(deps, &settings).await?;
            if !owns_temporary_branch(deps, request, temporary).await? {
                return Err(BackendError::new(
                    ErrorCode::Conflict,
                    "Session no longer owns the worktree branch",
                )
                .with_reason("worktree_branch_changed"));
            }
            Ok(Box::new(guard) as Box<dyn Send>)
        },
    )
    .await?;
    Ok(Some(branch))
}

async fn naming_settings_kept(deps: &NamingDeps, settings: &Settings) -> Result<(), BackendError> {
    let current = deps.settings.snapshot().await?;
    if current.worktrees_branch_naming_mode != settings.worktrees_branch_naming_mode
        || current.worktrees_branch_prefix != settings.worktrees_branch_prefix
        || current.worktrees_branch_instructions != settings.worktrees_branch_instructions
    {
        return Err(BackendError::new(
            ErrorCode::Conflict,
            "Worktree naming settings changed; temporary branch kept",
        ));
    }
    Ok(())
}

async fn owns_temporary_branch(
    deps: &NamingDeps,
    request: &NamingRequest,
    temporary: &str,
) -> Result<bool, BackendError> {
    let id = SessionId(request.session_id.clone());
    Ok(deps
        .sessions
        .session_any_app(&id)
        .await?
        .is_some_and(|value| {
            value.auto_worktree_branch.as_deref() == Some(temporary)
                && !value.session.worktree_removed
                && canonical_path(Path::new(&value.session.cwd))
                    == canonical_path(Path::new(&request.cwd))
        }))
}

async fn pause(point: &'static str) -> Result<(), BackendError> {
    tokio::task::spawn_blocking(move || testing::pause(point))
        .await
        .map_err(|error| {
            BackendError::new(ErrorCode::Internal, format!("a test pause failed: {error}"))
        })
}
