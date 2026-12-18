use minicode_kernel::LogCause;
use std::future::Future;
use std::sync::Arc;

use futures::future::{BoxFuture, join_all};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::events::linked_from_run;
use super::launcher::{Present, chosen_session_options, may_reuse, run_ended, session_taken};
use super::service::AutomationsService;
use super::store::{self, LaunchIds, RemoteWatch, Reservation, read};
use minicode_kernel::CommandId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::automations::{
    Acknowledged, Automation, AutomationRun, AutomationRunTrigger, AutomationUpsert,
    AutomationWorkspaceMode,
};
use minicode_protocol::backend::MachineStorage;
use minicode_protocol::sessions::{
    Block, CommandReceipt, HostProject, HostSession, HostSessionSummary, LinkedWorkItem,
    ProjectsOpen, Session, SessionTopic, SessionsConfigure, SessionsCreate, SessionsSend,
    SessionsUpdate, TurnFallback, TurnState, UserBlock,
};
use minicode_protocol::worktrees::{CreatedWorktree, WorktreesCreate};
use minicode_protocol::{AppId, ENVIRONMENT_OFFLINE, Method, Topic, UNKNOWN_ENVIRONMENT};
use minicode_remote::setup::RPC_WITHIN;
use minicode_sessions::api::{SESSION_TURN_CAPABILITY, fallback_continue_id, queued_turn_anchor};

pub(crate) const REMOTE_UNWIRED: &str = "Remote automation launches are not wired.";

const FOLDERS_ASSIGN: &str = "folders.assign";

pub const SESSION_NOT_FOUND: &str = "session_not_found";
pub const REMOTE_PROTOCOL: &str = "remote_protocol_error";

pub trait RemoteHost: Send + Sync {
    fn name(&self) -> &str;
    fn capabilities(&self) -> &[String];
    fn methods(&self) -> &[String];
    fn topics(&self) -> &[String];
    fn call<'a>(
        &'a self,
        method: &'a str,
        params: Value,
        command_id: Option<CommandId>,
    ) -> BoxFuture<'a, Result<Value, BackendError>>;
    fn session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<HostSession, BackendError>>;
    fn storage(&self) -> BoxFuture<'_, Result<Option<MachineStorage>, BackendError>>;
}

pub trait RemoteHosts: Send + Sync {
    fn open<'a>(
        &'a self,
        environment_id: &'a str,
        app: AppId,
    ) -> BoxFuture<'a, Result<Arc<dyn RemoteHost>, BackendError>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemotePath {
    pub environment_id: String,
    pub host_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteTarget {
    pub project: RemotePath,
    pub worktree_cwd: Option<String>,
}

const REMOTE_SCHEME: &str = "remote://";

pub(crate) fn parse_remote(path: &str) -> Result<Option<RemotePath>, BackendError> {
    let Some(rest) = path.strip_prefix(REMOTE_SCHEME) else {
        return Ok(None);
    };
    let rest = rest.replace('\\', "/");
    let invalid = |why: &str| {
        BackendError::new(
            ErrorCode::BadRequest,
            format!("{path:?} isn't a remote project path: {why}."),
        )
        .with_reason("remote_path_invalid")
    };
    if rest.contains('\0') {
        return Err(invalid("it holds NUL"));
    }
    let Some((environment_id, host)) = rest.split_once('/') else {
        return Err(invalid("it names no path on the machine"));
    };
    if environment_id.is_empty() {
        return Err(invalid("it names no machine"));
    }
    if is_drive_path(host) {
        return Err(invalid(
            "remote machines run Linux or macOS, so it names no folder there",
        ));
    }
    Ok(Some(RemotePath {
        environment_id: environment_id.to_owned(),
        host_path: format!("/{host}"),
    }))
}

pub(crate) fn remote_target(
    definition: &AutomationUpsert,
) -> Result<Option<RemoteTarget>, BackendError> {
    let Some(project) = parse_remote(&definition.cwd)? else {
        return Ok(None);
    };
    let worktree_cwd = match definition.workspace_mode {
        AutomationWorkspaceMode::Existing => {
            Some(remote_worktree(&project, definition.worktree_cwd.trim())?)
        }
        _ => None,
    };
    Ok(Some(RemoteTarget {
        project,
        worktree_cwd,
    }))
}

fn remote_worktree(project: &RemotePath, worktree_cwd: &str) -> Result<String, BackendError> {
    if let Some(worktree) = parse_remote(worktree_cwd)? {
        if worktree.environment_id != project.environment_id {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!(
                    "The existing worktree {worktree_cwd:?} is on another machine than the \
                     automation's project."
                ),
            )
            .with_reason("remote_worktree_environment_mismatch"));
        }
        return Ok(worktree.host_path);
    }
    let invalid = |why: &str| {
        BackendError::new(
            ErrorCode::BadRequest,
            format!("The existing worktree {worktree_cwd:?} {why}."),
        )
        .with_reason("remote_path_invalid")
    };
    if worktree_cwd.contains('\0') {
        return Err(invalid("holds NUL"));
    }
    if is_drive_path(worktree_cwd) || !worktree_cwd.starts_with('/') {
        return Err(invalid("isn't an absolute path on the project's machine"));
    }
    Ok(worktree_cwd.to_owned())
}

fn is_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || bytes[2] == b'/')
}

async fn within<T>(
    stop: &CancellationToken,
    what: &str,
    mutates: bool,
    wait: impl Future<Output = Result<T, BackendError>>,
) -> Result<T, BackendError> {
    let waited = tokio::select! {
        biased;
        () = stop.cancelled() => Err(BackendError::new(
            ErrorCode::Cancelled,
            format!("{what} was abandoned because automations are stopping"),
        )
        .with_reason("automations_stopping")),
        waited = tokio::time::timeout(RPC_WITHIN, wait) => match waited {
            Ok(answered) => answered,
            Err(_) => Err(BackendError::new(
                ErrorCode::Timeout,
                format!(
                    "{what} didn't answer within remote_rpc_ms={}",
                    RPC_WITHIN.as_millis()
                ),
            )
            .with_reason("remote_rpc_timeout")),
        },
    };
    waited.map_err(|error| {
        let unanswered = matches!(
            error.reason.as_deref(),
            Some(
                "automations_stopping"
                    | "remote_rpc_timeout"
                    | ENVIRONMENT_OFFLINE
                    | REMOTE_PROTOCOL
            )
        );
        if mutates && unanswered {
            error.uncertain()
        } else {
            error
        }
    })
}

fn decode<T: DeserializeOwned>(
    host: &dyn RemoteHost,
    method: &str,
    mutates: bool,
    value: Value,
) -> Result<T, BackendError> {
    serde_json::from_value(value).map_err(|error| {
        let error = BackendError::new(
            ErrorCode::Internal,
            format!(
                "{} answered {method} with something this build can't read: {error}",
                host.name()
            ),
        )
        .with_reason(REMOTE_PROTOCOL);
        if mutates { error.uncertain() } else { error }
    })
}

fn noted(mut error: BackendError, note: &str) -> BackendError {
    error.message = format!("{}; {note}", error.message);
    error
}

struct Needs {
    reuse: bool,
    update: bool,
    worktree: bool,
    folder: bool,
}

fn require_support(host: &dyn RemoteHost, needs: &Needs) -> Result<(), BackendError> {
    let mut methods = vec![ProjectsOpen::NAME, SessionsCreate::NAME, SessionsSend::NAME];
    if needs.reuse {
        methods.push(SessionsConfigure::NAME);
    }
    if needs.update {
        methods.push(SessionsUpdate::NAME);
    }
    if needs.worktree {
        methods.push(WorktreesCreate::NAME);
    }
    if needs.folder {
        methods.push(FOLDERS_ASSIGN);
    }
    let offers = |names: &[String], name: &str| names.iter().any(|offered| offered == name);
    let mut missing = Vec::new();
    if !offers(host.capabilities(), SESSION_TURN_CAPABILITY) {
        missing.push(format!("the {SESSION_TURN_CAPABILITY} capability"));
    }
    missing.extend(
        methods
            .into_iter()
            .filter(|name| !offers(host.methods(), name))
            .map(|name| format!("the method {name}")),
    );
    if !offers(host.topics(), SessionTopic::NAME) {
        missing.push(format!("the topic {}", SessionTopic::NAME));
    }
    if missing.is_empty() {
        return Ok(());
    }
    Err(BackendError::new(
        ErrorCode::Unsupported,
        format!(
            "Update Minicode on {} to run automations there: it doesn't offer {}.",
            host.name(),
            missing.join(", ")
        ),
    )
    .with_reason("remote_update_required"))
}

#[derive(Clone, Copy)]
struct RemoteLaunch<'a> {
    host: &'a dyn RemoteHost,
    target: &'a RemoteTarget,
    project: &'a HostProject,
    run: &'a AutomationRun,
    automation: &'a Automation,
    ids: &'a LaunchIds,
}

struct MadeWorktree {
    path: String,
    branch: Option<String>,
}

enum Look {
    Running,
    Ended(TurnState, Option<String>),
    Continued(Vec<(TurnFallback, String)>, Box<Look>),
    Unobservable(String),
    Later(BackendError),
    Stopped,
}

impl AutomationsService {
    pub(super) async fn launch_remote(
        &self,
        hosts: &dyn RemoteHosts,
        target: &RemoteTarget,
        run: &AutomationRun,
        automation: &Automation,
        ids: &LaunchIds,
        placed: &mut Option<String>,
    ) -> Result<Option<Present>, BackendError> {
        let definition = &automation.definition;
        let environment_id = target.project.environment_id.clone();
        let (id, environment) = (run.id.clone(), environment_id.clone());
        let frozen = self
            .write(move |tx| store::freeze_environment(tx, &id, &environment))
            .await?;
        if !frozen {
            return Err(run_ended(&run.id));
        }
        self.changed();
        self.require_active()?;
        let stop = &self.inner.launches.stop;
        let host = within(
            stop,
            &format!("environment {environment_id}"),
            false,
            hosts.open(&environment_id, automation.app),
        )
        .await?;
        let host = &*host;
        let linked = run
            .linked_work_item
            .clone()
            .or_else(|| linked_from_run(&self.inner.deps.forges, run));
        let reuse = definition.reuse_session
            && definition.workspace_mode != AutomationWorkspaceMode::Worktree
            && automation.last_session_id.is_some()
            && automation.last_session_environment_id.as_deref() == Some(environment_id.as_str());
        let needs = Needs {
            reuse,
            update: linked.is_some(),
            worktree: definition.workspace_mode == AutomationWorkspaceMode::Worktree,
            folder: !definition.session_folder_id.is_empty(),
        };
        require_support(host, &needs)?;
        disk::admitted_by_its_disk(host, stop).await?;
        self.require_active()?;
        let opened = within(
            stop,
            &format!("{} {}", host.name(), ProjectsOpen::NAME),
            false,
            host.call(
                ProjectsOpen::NAME,
                json!({ "cwd": target.project.host_path }),
                None,
            ),
        )
        .await?;
        let project: HostProject = decode(host, ProjectsOpen::NAME, false, opened)?;
        self.require_active()?;
        let mut made = None;
        let launched = self
            .remote_session_and_send(
                RemoteLaunch {
                    host,
                    target,
                    project: &project,
                    run,
                    automation,
                    ids,
                },
                reuse,
                linked,
                &mut made,
                placed,
            )
            .await;
        let (session_id, reused) = match launched {
            Ok(launched) => launched,
            Err(error) => {
                return Err(match made {
                    Some(made) => noted(
                        error,
                        &format!(
                            "the worktree {} on branch {} that this run made on {} stays",
                            made.path,
                            made.branch.as_deref().unwrap_or("(detached)"),
                            host.name()
                        ),
                    ),
                    None => error,
                });
            }
        };
        let background = !reused && run.trigger != AutomationRunTrigger::Manual;
        Ok(background.then(|| Present {
            session_id,
            project: Some(definition.cwd.clone()),
            app: automation.app,
        }))
    }

    async fn remote_session_and_send(
        &self,
        launch: RemoteLaunch<'_>,
        reuse: bool,
        linked: Option<LinkedWorkItem>,
        made: &mut Option<MadeWorktree>,
        placed: &mut Option<String>,
    ) -> Result<(String, bool), BackendError> {
        let RemoteLaunch {
            host,
            target,
            project,
            run,
            automation,
            ids,
        } = launch;
        let definition = &automation.definition;
        let stop = &self.inner.launches.stop;
        let name = host.name();
        let mut held = None;
        let candidate = if reuse {
            self.remote_reusable(host, target, project, automation)
                .await?
        } else {
            None
        };
        if let Some(candidate) = candidate {
            match self.reserve(&run.id, &candidate).await? {
                Reservation::Reserved => held = Some(candidate),
                Reservation::Taken => {}
                Reservation::RunEnded => return Err(run_ended(&run.id)),
            }
        }
        let reused = held.is_some();
        let session_id = match held {
            Some(session_id) => session_id,
            None => {
                if definition.workspace_mode == AutomationWorkspaceMode::Worktree {
                    let worktree = self
                        .remote_worktree_create(
                            host,
                            &target.project,
                            project,
                            definition.worktree_base.as_deref().unwrap_or("HEAD"),
                        )
                        .await?;
                    *made = Some(worktree);
                    self.require_active()?;
                }
                let created = self.remote_create(launch, made.as_ref()).await?;
                *placed = Some(created.clone());
                match self.reserve(&run.id, &created).await? {
                    Reservation::Reserved => {}
                    Reservation::RunEnded => return Err(run_ended(&run.id)),
                    Reservation::Taken => return Err(session_taken(&created)),
                }
                created
            }
        };
        *placed = Some(session_id.clone());
        self.new_session_path(&run.id).await?;
        self.require_active()?;
        if reused {
            let params = json!({
                "sessionId": session_id,
                "model": definition.model,
                "modelSettings": definition.model_settings,
                "runtimeMode": definition.runtime_mode,
            });
            let configured = within(
                stop,
                &format!("{name} {}", SessionsConfigure::NAME),
                true,
                host.call(SessionsConfigure::NAME, params, Some(ids.configure.clone())),
            )
            .await
            .map_err(|error| unanswered(error, "the session may have been configured"))?;
            decode::<CommandReceipt>(host, SessionsConfigure::NAME, true, configured)?;
            self.require_active()?;
        }
        if let Some(linked) = &linked {
            let params = json!({
                "projectId": project.id,
                "sessionId": session_id,
                "linkedWorkItem": linked,
            });
            let updated = within(
                stop,
                &format!("{name} {}", SessionsUpdate::NAME),
                true,
                host.call(SessionsUpdate::NAME, params, Some(ids.update.clone())),
            )
            .await
            .map_err(|error| unanswered(error, "the session's work item may have been linked"))?;
            decode::<HostSessionSummary>(host, SessionsUpdate::NAME, true, updated)?;
            self.require_active()?;
        }
        if !definition.session_folder_id.is_empty() {
            let params = json!({
                "projectId": project.id,
                "sessionId": session_id,
                "folderId": definition.session_folder_id,
            });
            let assigned = within(
                stop,
                &format!("{name} {FOLDERS_ASSIGN}"),
                true,
                host.call(FOLDERS_ASSIGN, params, None),
            )
            .await
            .map_err(|error| unanswered(error, "the session may have moved into its folder"))?;
            let assigned: Acknowledged = decode(host, FOLDERS_ASSIGN, true, assigned)?;
            if !assigned.ok {
                return Err(BackendError::new(
                    ErrorCode::Internal,
                    format!("{name} answered {FOLDERS_ASSIGN} without ok"),
                )
                .with_reason(REMOTE_PROTOCOL)
                .uncertain());
            }
            self.require_active()?;
        }
        let send = if reused { &ids.create } else { &ids.send };
        let (id, session, anchor) = (run.id.clone(), session_id.clone(), send.clone());
        let recorded = self
            .write(move |tx| store::record_send(tx, &id, &session, &anchor))
            .await?;
        if !recorded {
            return Err(run_ended(&run.id));
        }
        self.require_active()?;
        let text = run
            .prompt
            .clone()
            .unwrap_or_else(|| definition.prompt.clone());
        let mut params = json!({ "sessionId": session_id, "text": text });
        if run.trigger == AutomationRunTrigger::Event && definition.title.is_none() {
            params["refreshTitle"] = json!(true);
        }
        let sent = within(
            stop,
            &format!("{name} {}", SessionsSend::NAME),
            true,
            host.call(SessionsSend::NAME, params, Some(send.clone())),
        )
        .await
        .map_err(|error| {
            unanswered(
                error,
                "the prompt may have reached the session; it isn't sent again, and its turn \
                 there isn't followed",
            )
        })?;
        decode::<CommandReceipt>(host, SessionsSend::NAME, true, sent).map_err(|error| {
            noted(
                error,
                "the prompt was taken, but its turn there isn't followed",
            )
        })?;
        let watch = RemoteWatch {
            run_id: run.id.clone(),
            environment_id: target.project.environment_id.clone(),
            session_id: session_id.clone(),
            anchor: send.0.clone(),
            app: automation.app,
        };
        let look = self.look(host, &watch, stop).await;
        self.record_look(&watch, name, look).await;
        Ok((session_id, reused))
    }

    async fn remote_reusable(
        &self,
        host: &dyn RemoteHost,
        target: &RemoteTarget,
        project: &HostProject,
        automation: &Automation,
    ) -> Result<Option<String>, BackendError> {
        let Some(last) = &automation.last_session_id else {
            return Ok(None);
        };
        let answer = within(
            &self.inner.launches.stop,
            &format!("{} session {last}", host.name()),
            false,
            host.session(last),
        )
        .await;
        let value = match answer {
            Ok(value) => value,
            Err(error)
                if error.code == ErrorCode::NotFound
                    && error.reason.as_deref() == Some(SESSION_NOT_FOUND) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let worktree_cwd = target.worktree_cwd.as_deref().unwrap_or_default();
        let eligible = value.session.id == *last
            && value.project_id == project.id
            && may_reuse(&value, &automation.definition, &project.cwd, worktree_cwd);
        Ok(eligible.then(|| last.clone()))
    }

    async fn remote_worktree_create(
        &self,
        host: &dyn RemoteHost,
        remote: &RemotePath,
        project: &HostProject,
        base: &str,
    ) -> Result<MadeWorktree, BackendError> {
        let id = Uuid::new_v4().simple().to_string();
        let branch = format!("mc/{}", &id[..8]);
        let params = json!({
            "projectId": project.id,
            "branch": branch,
            "base": base,
            "existing": false,
        });
        let note = format!(
            "a worktree on branch {branch} may have been made on {} (environment {}); it isn't \
             made again or removed",
            host.name(),
            remote.environment_id
        );
        let created = within(
            &self.inner.launches.stop,
            &format!("{} {}", host.name(), WorktreesCreate::NAME),
            true,
            host.call(WorktreesCreate::NAME, params, None),
        )
        .await
        .map_err(|error| unanswered(error, &note))?;
        let created: CreatedWorktree = decode(host, WorktreesCreate::NAME, true, created)
            .map_err(|error| noted(error, &note))?;
        Ok(MadeWorktree {
            path: created.worktree.path,
            branch: created.worktree.branch,
        })
    }

    async fn remote_create(
        &self,
        launch: RemoteLaunch<'_>,
        made: Option<&MadeWorktree>,
    ) -> Result<String, BackendError> {
        let RemoteLaunch {
            host,
            target,
            project,
            run,
            automation,
            ids,
        } = launch;
        let definition = &automation.definition;
        let mut params = json!({
            "projectId": project.id,
            "harness": definition.harness,
            "model": definition.model,
            "modelSettings": definition.model_settings,
            "runtimeMode": definition.runtime_mode,
        });
        chosen_session_options(&mut params, run, definition);
        match (made, &target.worktree_cwd) {
            (Some(made), _) => {
                params["worktreeCwd"] = json!(made.path);
                if let Some(branch) = &made.branch {
                    params["autoWorktreeBranch"] = json!(branch);
                }
            }
            (None, Some(existing)) => params["worktreeCwd"] = json!(existing),
            (None, None) => {}
        }
        let created = within(
            &self.inner.launches.stop,
            &format!("{} {}", host.name(), SessionsCreate::NAME),
            true,
            host.call(SessionsCreate::NAME, params, Some(ids.create.clone())),
        )
        .await
        .map_err(|error| {
            unanswered(
                error,
                "the session may have been created; it isn't created again",
            )
        })?;
        let receipt: CommandReceipt = decode(host, SessionsCreate::NAME, true, created)
            .map_err(|error| noted(error, "the session was created, but its id is unknown"))?;
        Ok(receipt.session_id)
    }

    pub(super) async fn observe_remote(&self, stop: &CancellationToken) {
        let Some(hosts) = self.inner.deps.remote.clone() else {
            return;
        };
        let watches = match read(self.store(), store::remote_watches).await {
            Ok(watches) => watches,
            Err(error) => {
                tracing::error!(
                    error_kind = %error.cause(),
                    event = "automations.observe",
                    subsystem = "automations",
                    outcome = "error",
                    "cannot list the running remote automation runs: {error}"
                );
                return;
            }
        };
        let looks = watches
            .iter()
            .filter(|watch| !self.launching(&watch.run_id))
            .map(|watch| self.observe_watch(&*hosts, watch, stop));
        join_all(looks).await;
    }

    async fn observe_watch(
        &self,
        hosts: &dyn RemoteHosts,
        watch: &RemoteWatch,
        stop: &CancellationToken,
    ) {
        let place = format!("environment {}", watch.environment_id);
        let opened = within(
            stop,
            &place,
            false,
            hosts.open(&watch.environment_id, watch.app),
        )
        .await;
        match opened {
            Ok(host) => {
                let look = self.look(&*host, watch, stop).await;
                self.record_look(watch, host.name(), look).await;
            }
            Err(_) if stop.is_cancelled() => {}
            Err(error) => self.record_look(watch, &place, failed_look(error)).await,
        }
    }

    async fn look(
        &self,
        host: &dyn RemoteHost,
        watch: &RemoteWatch,
        stop: &CancellationToken,
    ) -> Look {
        let offers = |names: &[String], name: &str| names.iter().any(|offered| offered == name);
        if !offers(host.capabilities(), SESSION_TURN_CAPABILITY)
            || !offers(host.topics(), SessionTopic::NAME)
        {
            return Look::Unobservable(format!(
                "the machine no longer offers {SESSION_TURN_CAPABILITY} and the {} topic",
                SessionTopic::NAME
            ));
        }
        let what = format!("{} session {}", host.name(), watch.session_id);
        let value = match within(stop, &what, false, host.session(&watch.session_id)).await {
            Ok(value) => value,
            Err(_) if stop.is_cancelled() => return Look::Stopped,
            Err(error) => return failed_look(error),
        };
        if value.session.id != watch.session_id {
            return Look::Unobservable(format!(
                "the machine answered with session {} for session {}",
                value.session.id, watch.session_id
            ));
        }
        followed(&value.session, &watch.anchor)
    }

    async fn record_look(&self, watch: &RemoteWatch, place: &str, look: Look) {
        let now = self.now();
        let watched = watch.clone();
        let written = match look {
            Look::Running | Look::Stopped => return,
            Look::Later(error) => {
                tracing::warn!(
                    event = "automations.observe",
                    subsystem = "automations",
                    outcome = "deferred",
                    run = %watch.run_id,
                    error_kind = %error.cause(),
                    reason = error.reason.as_deref().unwrap_or_default(),
                    "cannot check a remote automation run now, so the next tick does: {error}"
                );
                return;
            }
            Look::Ended(state, error) => {
                self.write(move |tx| {
                    store::settle_turn(
                        tx,
                        Some(&watched.environment_id),
                        &watched.session_id,
                        &watched.anchor,
                        store::TurnEnd {
                            state,
                            error: error.as_deref(),
                            stopping: false,
                        },
                        now,
                    )
                })
                .await
            }
            Look::Continued(links, end) => {
                let end = match *end {
                    Look::Ended(state, error) => Some(Ok((state, error))),
                    Look::Unobservable(why) => Some(Err(unobservable(place, &why))),
                    _ => None,
                };
                self.write(move |tx| {
                    let mut changed = Vec::new();
                    let mut watched = watched;
                    for (fallback, queue_id) in &links {
                        changed.extend(store::continue_runs(
                            tx,
                            Some(&watched.environment_id),
                            &watched.session_id,
                            &watched.anchor,
                            fallback,
                            queue_id,
                        )?);
                        watched.anchor.clone_from(&fallback.continued_as);
                    }
                    match end {
                        Some(Ok((state, error))) => changed.extend(store::settle_turn(
                            tx,
                            Some(&watched.environment_id),
                            &watched.session_id,
                            &watched.anchor,
                            store::TurnEnd {
                                state,
                                error: error.as_deref(),
                                stopping: false,
                            },
                            now,
                        )?),
                        Some(Err(message)) => {
                            changed.extend(store::fail_watched(tx, &watched, &message, now)?);
                        }
                        None => {}
                    }
                    Ok(changed)
                })
                .await
            }
            Look::Unobservable(why) => {
                let message = unobservable(place, &why);
                self.write(move |tx| {
                    store::fail_watched(tx, &watched, &message, now)
                        .map(|failed| failed.into_iter().collect::<Vec<String>>())
                })
                .await
            }
        };
        match written {
            Ok(changed) if changed.is_empty() => {}
            Ok(_) => self.changed(),
            Err(error) => tracing::error!(
                error_kind = %error.cause(),
                event = "automations.observe",
                subsystem = "automations",
                outcome = "error",
                run = %watch.run_id,
                "cannot record a remote automation run's outcome: {error}"
            ),
        }
    }
}

fn followed(session: &Session, anchor: &str) -> Look {
    let user = |id: &str| {
        session.blocks.iter().find_map(|block| match &**block {
            Block::User(user) if user.id == id => Some(user),
            _ => None,
        })
    };
    let mut links: Vec<(TurnFallback, String)> = Vec::new();
    let mut wanted = anchor.to_owned();
    let mut anchor = user(anchor);
    let end = loop {
        match anchor {
            None if session
                .queued_messages
                .iter()
                .any(|queued| queued_turn_anchor(&session.id, &queued.id) == wanted) =>
            {
                break Look::Running;
            }
            None if !links.is_empty() => {
                break Look::Unobservable(
                    "the message that continued its turn on a fallback model is neither queued \
                     nor in the conversation there"
                        .to_owned(),
                );
            }
            None => {
                break Look::Unobservable(
                    "the message that started its turn is no longer in the conversation there"
                        .to_owned(),
                );
            }
            Some(UserBlock { turn: None, .. }) => {
                break Look::Unobservable(
                    "the message that started its turn records no turn there".to_owned(),
                );
            }
            Some(UserBlock {
                turn: Some(turn), ..
            }) => match turn.state {
                TurnState::Running => break Look::Running,
                _ if let Some(fallback) = &turn.fallback
                    && links.len() < session.blocks.len() =>
                {
                    let queue_id = fallback_continue_id(&session.id, &turn.run_id);
                    anchor = user(&fallback.continued_as);
                    wanted.clone_from(&fallback.continued_as);
                    links.push((fallback.clone(), queue_id));
                }
                TurnState::Settled
                | TurnState::Failed
                | TurnState::Stopped
                | TurnState::Interrupted => break Look::Ended(turn.state, turn.error.clone()),
                TurnState::Idle | TurnState::Submitted | TurnState::Unknown => {
                    break Look::Unobservable(format!(
                        "its turn there records the state {:?}, which says neither that it \
                         runs nor how it ended",
                        turn.state
                    ));
                }
            },
        }
    };
    if links.is_empty() {
        end
    } else {
        Look::Continued(links, Box::new(end))
    }
}

fn unobservable(place: &str, why: &str) -> String {
    format!(
        "The outcome of this run on {place} can't be observed: {why}. That doesn't mean its turn \
         failed; nothing was sent again."
    )
}

fn unanswered(error: BackendError, note: &str) -> BackendError {
    if error.uncertain {
        noted(error, note)
    } else {
        error
    }
}

fn failed_look(error: BackendError) -> Look {
    if error.retryable {
        return Look::Later(error);
    }
    match (error.code, error.reason.as_deref()) {
        (ErrorCode::NotFound, Some(UNKNOWN_ENVIRONMENT)) => {
            Look::Unobservable("the machine was forgotten".to_owned())
        }
        (ErrorCode::NotFound, Some(SESSION_NOT_FOUND)) => {
            Look::Unobservable("the conversation was deleted there".to_owned())
        }
        (
            ErrorCode::Unavailable | ErrorCode::Timeout | ErrorCode::Busy | ErrorCode::Cancelled,
            _,
        ) => Look::Later(error),
        (
            ErrorCode::NotFound
            | ErrorCode::BadRequest
            | ErrorCode::Forbidden
            | ErrorCode::Conflict
            | ErrorCode::LimitExceeded
            | ErrorCode::Unsupported
            | ErrorCode::InteractionRequired
            | ErrorCode::Internal
            | ErrorCode::Unknown,
            _,
        ) => Look::Unobservable(error.message),
    }
}

mod disk;
#[cfg(test)]
mod tests;
