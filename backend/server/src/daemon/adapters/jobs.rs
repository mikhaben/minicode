mod remote;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_jobs::{
    AwakeKeeper, BatteryReader, BatteryReading, JobResultNotice, JobStore, ProjectInfo, Projects,
    ResultDelivery, SessionAccess, SessionAccessInfo,
};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, SessionId};
use minicode_platform::process::git::GitRunner;
use minicode_protocol::jobs::JobOutcome;
use minicode_protocol::sessions::{
    Actor, AgentMessage, AgentMessageKind, AgentMessageStatus, JobSender, RuntimeMode,
    SessionsQueue,
};
use minicode_protocol::{AppId, Method};
use minicode_remote::setup::RemoteService;
use minicode_runtime::backend::BootInfo;
use minicode_sessions::api::{CommandContext, SessionsApi};
use minicode_sessions::ports::ActiveSessionWork;
use minicode_transcript::agent_app::agent_turn_text;
use serde_json::json;

pub(crate) use remote::DaemonRemoteLinks;

pub(crate) struct SessionActiveJobs(pub(crate) JobStore);

impl ActiveSessionWork for SessionActiveJobs {
    fn has_active_work<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, bool> {
        async move {
            self.0
                .has_active_for_session(session_id)
                .await
                .unwrap_or(false)
        }
        .boxed()
    }
}

pub(crate) struct DaemonSessionAccess {
    sessions: SessionsApi,
}

impl DaemonSessionAccess {
    pub(crate) fn new(sessions: SessionsApi) -> DaemonSessionAccess {
        DaemonSessionAccess { sessions }
    }
}

impl SessionAccess for DaemonSessionAccess {
    fn session_of(&self, token: &str) -> Option<SessionAccessInfo> {
        self.sessions
            .grants()
            .session_of(token)
            .map(|grant| SessionAccessInfo {
                session_id: grant.session_id,
                app: grant.app,
            })
    }

    fn descendants<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, BackendError>> {
        async move { self.sessions.subtree(session_id).await }.boxed()
    }

    fn is_full_access<'a>(
        &'a self,
        app: AppId,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>> {
        let id = SessionId(session_id.to_owned());
        async move {
            let Some(session) = self.sessions.session(app, &id).await? else {
                return Ok(false);
            };
            Ok(session.session.runtime_mode == RuntimeMode::FullAccess)
        }
        .boxed()
    }

    fn is_remote_child<'a>(
        &'a self,
        app: AppId,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>> {
        let id = SessionId(session_id.to_owned());
        async move {
            let Some(session) = self.sessions.session(app, &id).await? else {
                return Ok(false);
            };
            Ok(session
                .attributes
                .get("module:remote-agents")
                .and_then(|attrs| attrs.get("remote_child"))
                == Some(&minicode_protocol::sessions::AttrValue::Bool(true)))
        }
        .boxed()
    }

    fn is_session_alive<'a>(
        &'a self,
        app: AppId,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>> {
        let id = SessionId(session_id.to_owned());
        async move {
            let Some(session) = self.sessions.session(app, &id).await? else {
                return Ok(false);
            };
            Ok(!session.archived)
        }
        .boxed()
    }
}

pub(crate) struct DaemonProjects {
    sessions: SessionsApi,
    git: GitRunner,
}

impl DaemonProjects {
    pub(crate) fn new(sessions: SessionsApi, git: GitRunner) -> DaemonProjects {
        DaemonProjects { sessions, git }
    }

    async fn git_roots(&self, dir: &Path) -> Option<(PathBuf, PathBuf)> {
        let out = self
            .git
            .text(dir, &["rev-parse", "--show-toplevel", "--git-common-dir"])
            .await?;
        let mut lines = out.lines();
        let toplevel_raw = lines.next()?.trim();
        let common_raw = lines.next()?.trim();
        if toplevel_raw.is_empty() || common_raw.is_empty() {
            return None;
        }
        let toplevel = canonical_or_plain(Path::new(toplevel_raw));
        let common_path = Path::new(common_raw);
        let common_abs = if common_path.is_absolute() {
            common_path.to_path_buf()
        } else {
            dir.join(common_path)
        };
        let common = canonical_or_plain(&common_abs);
        Some((toplevel, common))
    }

    async fn git_common_dir(&self, dir: &Path) -> Option<PathBuf> {
        let out = self
            .git
            .text(dir, &["rev-parse", "--git-common-dir"])
            .await?;
        let raw = out.lines().next()?.trim();
        if raw.is_empty() {
            return None;
        }
        let path = Path::new(raw);
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            dir.join(path)
        };
        Some(canonical_or_plain(&abs))
    }
}

fn canonical_or_plain(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn relative_subdir(base: &Path, target: &Path) -> Option<String> {
    let rel = target.strip_prefix(base).ok()?;
    (!rel.as_os_str().is_empty()).then(|| rel.to_string_lossy().into_owned())
}

impl Projects for DaemonProjects {
    fn resolve_cwd<'a>(
        &'a self,
        cwd: &'a str,
        session_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<ProjectInfo>, BackendError>> {
        let target_raw = PathBuf::from(cwd);
        let session_id = session_id.map(str::to_owned);
        async move {
            let target = canonical_or_plain(&target_raw);
            let git_info = self.git_roots(&target).await;
            let projects = self.sessions.projects().await?;

            if let Some(sid) = session_id.as_deref()
                && let Ok(Some(summary)) = self
                    .sessions
                    .summary_any_app(&SessionId(sid.to_owned()))
                    .await
                && let Some(project) = projects
                    .iter()
                    .find(|p| p.id == summary.project_id && !p.cwd.starts_with("remote://"))
            {
                let proj_root = canonical_or_plain(Path::new(&project.cwd));
                if let Some((toplevel, common)) = &git_info {
                    if self.git_common_dir(&proj_root).await.as_ref() == Some(common) {
                        return Ok(Some(ProjectInfo {
                            id: project.id.clone(),
                            root: proj_root,
                            checkout_root: toplevel.clone(),
                            rel_dir: relative_subdir(toplevel, &target),
                        }));
                    }
                } else if target.starts_with(&proj_root) {
                    return Ok(Some(ProjectInfo {
                        id: project.id.clone(),
                        root: proj_root.clone(),
                        checkout_root: proj_root.clone(),
                        rel_dir: relative_subdir(&proj_root, &target),
                    }));
                } else {
                    let sess_root = canonical_or_plain(Path::new(&summary.cwd));
                    if target.starts_with(&sess_root) {
                        return Ok(Some(ProjectInfo {
                            id: project.id.clone(),
                            root: proj_root,
                            checkout_root: sess_root.clone(),
                            rel_dir: relative_subdir(&sess_root, &target),
                        }));
                    }
                }
            }

            if let Some((toplevel, common)) = &git_info {
                for project in &projects {
                    if project.cwd.starts_with("remote://") {
                        continue;
                    }
                    let proj_root = canonical_or_plain(Path::new(&project.cwd));
                    if self.git_common_dir(&proj_root).await.as_ref() == Some(common) {
                        return Ok(Some(ProjectInfo {
                            id: project.id.clone(),
                            root: proj_root,
                            checkout_root: toplevel.clone(),
                            rel_dir: relative_subdir(toplevel, &target),
                        }));
                    }
                }
            }

            let mut best: Option<(usize, ProjectInfo)> = None;
            for project in projects {
                if project.cwd.starts_with("remote://") {
                    continue;
                }
                let root = canonical_or_plain(Path::new(&project.cwd));
                if !target.starts_with(&root) {
                    continue;
                }
                let len = root.as_os_str().len();
                let (checkout_root, rel_dir) = match &git_info {
                    Some((toplevel, _)) => (toplevel.clone(), relative_subdir(toplevel, &target)),
                    None => (root.clone(), relative_subdir(&root, &target)),
                };
                if best.as_ref().is_none_or(|(best_len, _)| len > *best_len) {
                    best = Some((
                        len,
                        ProjectInfo {
                            id: project.id,
                            root,
                            checkout_root,
                            rel_dir,
                        },
                    ));
                }
            }
            Ok(best.map(|(_, info)| info))
        }
        .boxed()
    }

    fn list_roots(&self) -> BoxFuture<'_, Result<Vec<PathBuf>, BackendError>> {
        async move {
            let projects = self.sessions.projects().await?;
            Ok(projects
                .into_iter()
                .filter(|p| !p.cwd.starts_with("remote://"))
                .map(|p| canonical_or_plain(Path::new(&p.cwd)))
                .collect())
        }
        .boxed()
    }
}

pub(crate) struct DaemonResultDelivery {
    sessions: SessionsApi,
}

impl DaemonResultDelivery {
    pub(crate) fn new(sessions: SessionsApi) -> DaemonResultDelivery {
        DaemonResultDelivery { sessions }
    }
}

fn outcome_summary(outcome: &JobOutcome) -> (String, AgentMessageStatus) {
    match outcome {
        JobOutcome::Exited { code: 0 } => ("exited 0".to_owned(), AgentMessageStatus::Settled),
        JobOutcome::Exited { code } => (format!("exited {code}"), AgentMessageStatus::Failed),
        JobOutcome::Signaled { signal } => (
            format!("killed by signal {signal}"),
            AgentMessageStatus::Failed,
        ),
        JobOutcome::Stopped { by } => (
            format!("stopped ({})", by.as_str()),
            AgentMessageStatus::Stopped,
        ),
        JobOutcome::NotStarted { message } => (
            format!("not started: {message}"),
            AgentMessageStatus::Failed,
        ),
        JobOutcome::Lost { message } => (format!("lost: {message}"), AgentMessageStatus::Failed),
        JobOutcome::Unknown => ("ended".to_owned(), AgentMessageStatus::Failed),
    }
}

fn user_stop_body(notice: &JobResultNotice<'_>, machine: &str) -> String {
    let title = notice.title;
    match (notice.outcome, notice.duration_ms) {
        (JobOutcome::Lost { message }, _) => format!(
            "The user asked to stop job `{title}` on {machine}. Its result was lost: {message}"
        ),
        (_, Some(ms)) => format!(
            "The user stopped job `{title}` on {machine} after {}s.",
            ms / 1000
        ),
        (_, None) if notice.started => format!("The user stopped job `{title}` on {machine}."),
        (_, None) => {
            format!("The user cancelled job `{title}` on {machine} before it started.")
        }
    }
}

fn remote_result_body(notice: &JobResultNotice<'_>, machine: &str, outcome_text: &str) -> String {
    let JobResultNotice { title, job_id, .. } = notice;
    let duration = notice
        .duration_ms
        .map(|ms| format!("{}s", ms / 1000))
        .unwrap_or_else(|| "unknown".to_owned());
    let commit_text = notice
        .commit
        .map(|sha| &sha[..sha.len().min(12)])
        .unwrap_or("unknown");
    let mut body = if notice.user_stopped {
        let mut stopped = user_stop_body(notice, machine);
        if notice.commit.is_some() {
            stopped.push_str(&format!(" Commit {commit_text}."));
        }
        stopped
    } else {
        format!(
            "Remote job `{title}` on {machine} finished: {outcome_text} (commit {commit_text}, duration {duration})."
        )
    };
    body.push_str(&format!(
        " Inspect output with `minicode-cli jobs logs {job_id} --tail 40`."
    ));
    if let Some(ssh) = notice.ssh_command {
        body.push_str(&format!("\nTo look or fix on {machine}: `{ssh}`."));
    }
    if !notice.missing_files.is_empty() {
        let capped = minicode_jobs::policy::cap_file_warnings(notice.missing_files);
        body.push_str("\nMissing collected files:\n");
        for warning in &capped {
            body.push_str("- ");
            body.push_str(warning);
            body.push('\n');
        }
    }
    body
}

impl ResultDelivery for DaemonResultDelivery {
    fn job_ended<'a>(
        &'a self,
        notice: JobResultNotice<'a>,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        let session_id = notice.session_id.to_owned();
        let job_id = notice.job_id.to_owned();
        let title = notice.title.to_owned();
        let machine = notice
            .machine
            .map_or_else(minicode_platform::host_name, str::to_owned);
        let (outcome_text, status) = outcome_summary(notice.outcome);
        let body = if notice.user_stopped && notice.machine.is_none() {
            user_stop_body(&notice, &machine)
        } else {
            remote_result_body(&notice, &machine, &outcome_text)
        };
        let app = notice.app;
        async move {
            let Some(summary) = self
                .sessions
                .summary_any_app(&SessionId(session_id.clone()))
                .await?
            else {
                return Ok(());
            };
            if summary.archived {
                return Ok(());
            }
            let message = AgentMessage {
                version: 1,
                kind: AgentMessageKind::Outcome,
                from: session_id.clone(),
                to: session_id.clone(),
                origin: Some(Actor::daemon()),
                status: Some(status),
                delivery_id: Some(format!("job:{job_id}")),
                job: Some(JobSender {
                    job_id: job_id.clone(),
                    title,
                    machine,
                }),
                body,
                ..AgentMessage::default()
            };
            let params = json!({
                "sessionId": session_id,
                "text": agent_turn_text(std::slice::from_ref(&message)),
                "followUp": "steer",
            });
            let sent = CommandContext {
                messages: vec![message],
                ..CommandContext::system(CommandId(format!("job-result:{job_id}")), app)
            };
            match self
                .sessions
                .command(SessionsQueue::NAME, params, sent)
                .await
            {
                Ok(_) => Ok(()),
                Err(error) if error.code == ErrorCode::NotFound => Ok(()),
                Err(error)
                    if matches!(
                        error.reason.as_deref(),
                        Some("session_archived" | "session_deleted" | "session_retiring")
                    ) =>
                {
                    Ok(())
                }
                Err(error) => {
                    if let Ok(latest) = self
                        .sessions
                        .summary_any_app(&SessionId(session_id.clone()))
                        .await
                        && latest.is_none_or(|summary| summary.archived)
                    {
                        return Ok(());
                    }
                    Err(error)
                }
            }
        }
        .boxed()
    }
}

pub(crate) struct PlatformBatteryReader;

impl BatteryReader for PlatformBatteryReader {
    fn read(&self) -> io::Result<Option<BatteryReading>> {
        Ok(
            minicode_platform::power::battery()?.map(|reading| BatteryReading {
                percent: reading.percent,
                charging: reading.charging,
            }),
        )
    }
}

pub(crate) struct PlatformAwakeKeeper;

impl AwakeKeeper for PlatformAwakeKeeper {
    fn acquire(&self, reason: &str) -> io::Result<Box<dyn Send + Sync>> {
        let guard = minicode_platform::power::stay_awake(reason)?;
        Ok(Box::new(guard))
    }
}

pub(crate) fn ports(
    boot: Arc<BootInfo>,
    sessions: SessionsApi,
    remote: RemoteService,
    git: GitRunner,
) -> minicode_jobs::JobsPorts {
    minicode_jobs::JobsPorts {
        sessions: Arc::new(DaemonSessionAccess::new(sessions.clone())),
        projects: Arc::new(DaemonProjects::new(sessions.clone(), git)),
        remote: Arc::new(DaemonRemoteLinks::new(boot, remote)),
        delivery: Arc::new(DaemonResultDelivery::new(sessions)),
        battery: Arc::new(PlatformBatteryReader),
        awake: Arc::new(PlatformAwakeKeeper),
        process: Arc::new(minicode_jobs::SystemProcessInspector),
    }
}
