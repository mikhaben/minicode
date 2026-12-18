use minicode_kernel::LogCause;
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::WORK_AUTOMATION_LAUNCH;
use super::events::linked_from_run;
use super::remote::{REMOTE_UNWIRED, remote_target};
use super::service::{AutomationsService, lock};
use super::store::{self, LaunchIds, Reservation};
use super::targets::{self, TargetWork};
use minicode_display::paths::path_key;
use minicode_display::session_title::format_session_title;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, SessionId, testing};
use minicode_platform::capacity;
use minicode_protocol::automations::{
    Automation, AutomationRun, AutomationRunPath, AutomationRunStatus, AutomationRunTrigger,
    AutomationTargetSession, AutomationUpsert, AutomationWorkspaceMode, RUN_AUTOMATION_ID,
    RUN_AUTOMATION_NAME,
};
use minicode_protocol::presentation::{OpenSessionParams, PresentationIntent, SessionPlacement};
use minicode_protocol::sessions::{
    Actor, AgentMessage, AgentMessageKind, AgentModeSetting, AttrValue, AutomationSender,
    CommandReceipt, HostSession, SessionStatus, SessionsConfigure, SessionsCreate, SessionsQueue,
    SessionsSend, WorkspaceMode,
};
use minicode_protocol::{AppId, Method};
use minicode_runtime::storage::StorageUse;
use minicode_sessions::agents::{CreationKind, NewCreation};
use minicode_sessions::api::{CommandContext, SessionPatch, queued_turn_anchor};
use minicode_sessions::attributes::ModuleCreation;
use minicode_transcript::agent_app::agent_turn_text;

pub(super) type Outcome = Result<AutomationRun, BackendError>;

type Launched = (AutomationRun, Option<Present>);

pub(super) struct Present {
    pub session_id: String,
    pub project: Option<String>,
    pub app: AppId,
}

const BEFORE_PREPARE: &str = "automations.launch.before_prepare";

const RUN_SESSION_REFUSED: &str = "automations.run_session.refused";

const DIRECT_REFUSED: &str = "automations.direct.refused";
const RUN_SESSION_SEND_REFUSED: &str = "automations.run_session.send_refused";

const CREATE_REPLY_LOST: &str = "automations.run_session.reply_lost";

const UNRECOVERED: &str = "automations.run_session.unrecovered";

#[derive(Default)]
pub(crate) struct Launches {
    state: Mutex<LaunchState>,
    pub(super) stop: CancellationToken,
}

#[derive(Default)]
struct LaunchState {
    closed: bool,
    running: HashMap<String, watch::Receiver<Option<Outcome>>>,
    tasks: JoinSet<()>,
}

impl AutomationsService {
    pub(super) fn dispatch(
        &self,
        run_id: &str,
    ) -> Result<watch::Receiver<Option<Outcome>>, BackendError> {
        let mut state = lock(&self.inner.launches.state);
        if state.closed {
            return Err(stopped());
        }
        while state.tasks.try_join_next().is_some() {}
        if let Some(running) = state.running.get(run_id) {
            return Ok(running.clone());
        }
        let (done, outcome) = watch::channel(None);
        state.running.insert(run_id.to_owned(), outcome.clone());
        let (service, id) = (self.clone(), run_id.to_owned());
        state.tasks.spawn(async move {
            let (outcome, present) = service.launch(&id).await;
            done.send_replace(Some(outcome));
            lock(&service.inner.launches.state).running.remove(&id);
            if let Some(present) = present {
                service.present(present);
            }
        });
        Ok(outcome)
    }

    pub(super) async fn wait(
        &self,
        run_id: &str,
        mut outcome: watch::Receiver<Option<Outcome>>,
    ) -> Outcome {
        loop {
            let current = outcome.borrow_and_update().clone();
            if let Some(answer) = current {
                return answer;
            }
            if outcome.changed().await.is_err() {
                return self.stored_run(run_id).await;
            }
        }
    }

    pub(super) async fn close_launches(&self) {
        let mut tasks = {
            let mut state = lock(&self.inner.launches.state);
            state.closed = true;
            std::mem::take(&mut state.tasks)
        };
        self.inner.launches.stop.cancel();
        while tasks.join_next().await.is_some() {}
    }

    pub(super) fn launching(&self, run_id: &str) -> bool {
        lock(&self.inner.launches.state)
            .running
            .contains_key(run_id)
    }

    async fn launch(&self, run_id: &str) -> (Outcome, Option<Present>) {
        match self.launch_run(run_id).await {
            Ok((run, present)) => (Ok(run), present),
            Err(error) => (Err(error), None),
        }
    }

    async fn launch_run(
        &self,
        run_id: &str,
    ) -> Result<(AutomationRun, Option<Present>), BackendError> {
        let ctx = self.require_active()?;
        let run = self.stored_run(run_id).await?;
        if run.status != AutomationRunStatus::Pending {
            return Ok((run, None));
        }
        let ids = match LaunchIds::of(&run) {
            Ok(ids) => ids,
            Err(error) => {
                self.fail(run_id, None, &error).await;
                return Err(error);
            }
        };
        let _lease = ctx.fence.admit(WORK_AUTOMATION_LAUNCH, run_id).await?;
        let now = self.now();
        let id = run_id.to_owned();
        let claimed = self
            .write(move |tx| {
                store::transition(
                    tx,
                    &id,
                    &[AutomationRunStatus::Pending],
                    AutomationRunStatus::Running,
                    None,
                    None,
                    now,
                )
            })
            .await?;
        let Some(run) = claimed else {
            return Ok((self.stored_run(run_id).await?, None));
        };
        self.changed();
        let mut placed = None;
        match self.launch_claimed(&run, &ids, &mut placed).await {
            Ok(outcome) => Ok(outcome),
            Err(error) => {
                self.fail(run_id, placed.as_deref(), &error).await;
                Err(error)
            }
        }
    }

    async fn launch_claimed(
        &self,
        run: &AutomationRun,
        ids: &LaunchIds,
        placed: &mut Option<String>,
    ) -> Result<(AutomationRun, Option<Present>), BackendError> {
        if testing::pause_armed(BEFORE_PREPARE) {
            let _ = tokio::task::spawn_blocking(|| testing::pause(BEFORE_PREPARE)).await;
        }
        let (pending, now) = (run.clone(), self.now());
        let (automation, prepared) = self
            .write(move |tx| store::prepare_launch(tx, &pending, now))
            .await?;
        let Some(automation) = automation else {
            tracing::debug!(event = "automations.launch", run = %run.id, "{}", prepared.error.as_deref().unwrap_or("The launch was cancelled."));
            self.changed();
            return Ok((prepared, None));
        };
        let run = &prepared;
        let definition = &automation.definition;
        if let Some(admitted) = &run.admitted_target
            && definition.target_session_id.as_ref() != Some(admitted)
        {
            return Err(store::not_found(&definition.id));
        }
        if let Some(target) = remote_target(definition)? {
            let Some(hosts) = self.inner.deps.remote.clone() else {
                return Err(BackendError::new(ErrorCode::Unsupported, REMOTE_UNWIRED)
                    .with_reason("remote_automation_unwired"));
            };
            let present = self
                .launch_remote(&*hosts, &target, run, &automation, ids, placed)
                .await?;
            return Ok((self.stored_run(&run.id).await?, present));
        }
        self.inner.deps.storage.admit(StorageUse::AutomationRun)?;
        let Some(target) = definition.target_session_id.clone() else {
            return self
                .launch_session(run, &automation, None, ids, placed)
                .await?;
        };
        let read = self.target_of(&automation, &target).await?;
        if let Some(lost) = targets::lost(&read) {
            return Err(lost);
        }
        let work = self.target_work(&automation, &target).await?;
        if work.removed {
            return Err(targets::no_working_copy(&work.title));
        }
        let refused = match self
            .launch_session(run, &automation, Some(&work), ids, placed)
            .await?
        {
            Ok(launched) => return Ok(launched),
            Err(refused) => refused,
        };
        let fresh = definition.workspace_mode == AutomationWorkspaceMode::Worktree;
        tracing::info!(
            event = "automations.launch", run = %run.id, error_kind = %refused.cause(), fresh,
            "the run session could not start: {refused}"
        );
        let id = run.id.clone();
        self.write(move |tx| targets::unplace(tx, &id)).await?;
        self.discard_unstarted(run, &automation, placed.take(), fresh)
            .await;
        self.changed();
        if fresh {
            return Err(refused);
        }
        self.launch_targeted(run, &automation, &target, ids, placed)
            .await?;
        Ok((self.stored_run(&run.id).await?, None))
    }

    async fn launch_session(
        &self,
        run: &AutomationRun,
        automation: &Automation,
        target: Option<&TargetWork>,
        ids: &LaunchIds,
        placed: &mut Option<String>,
    ) -> Result<Result<Launched, BackendError>, BackendError> {
        let definition = &automation.definition;
        let core = &self.inner.deps.sessions;
        let project = core.open_project(definition.cwd.clone()).await?;
        self.require_active()?;
        if target.is_some() && testing::fault(RUN_SESSION_REFUSED) {
            return Ok(Err(BackendError::new(
                ErrorCode::Conflict,
                "The test refused the run session.",
            )));
        }
        let mut held = None;
        if let Some(candidate) = self.reusable(automation, &project.cwd).await? {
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
                let created = match self
                    .create_session(run, automation, (&project.id, &project.cwd), ids, target)
                    .await
                {
                    Ok(created) => created,
                    Err(refused) if target.is_some() && refused_outright(&refused) => {
                        return Ok(Err(refused));
                    }
                    Err(error) => return Err(error),
                };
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
        let path = match target {
            Some(_) => AutomationRunPath::RunSession,
            None => AutomationRunPath::NewSession,
        };
        self.record_path(&run.id, path, None).await?;
        if !definition.session_folder_id.is_empty() && target.is_none() {
            self.inner
                .deps
                .organization
                .folders()
                .assign(
                    automation.app,
                    &project.id,
                    &session_id,
                    Some(&definition.session_folder_id),
                    None,
                )
                .await?;
        }
        self.require_active()?;
        let linked = run
            .linked_work_item
            .clone()
            .or_else(|| linked_from_run(&self.inner.deps.forges, run));
        let patch = SessionPatch {
            automation_id: Some(definition.id.clone()),
            linked_work_item: linked.map(Some),
            ..SessionPatch::default()
        };
        core.update_session(automation.app, &SessionId(session_id.clone()), patch)
            .await?;
        if reused {
            let params = json!({
                "sessionId": session_id,
                "model": definition.model,
                "modelSettings": definition.model_settings,
                "runtimeMode": definition.runtime_mode,
            });
            core.command(
                SessionsConfigure::NAME,
                params,
                context(&ids.configure, automation.app),
            )
            .await?;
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
        let event = run.trigger == AutomationRunTrigger::Event;
        let mut params = json!({ "sessionId": session_id, "text": text });
        if event && definition.title.is_none() {
            params["refreshTitle"] = json!(true);
        }
        let sent = match target.is_some() && testing::fault(RUN_SESSION_SEND_REFUSED) {
            true => Err(BackendError::new(
                ErrorCode::Conflict,
                "The test refused the run session's first send.",
            )),
            false => {
                self.recovered(SessionsSend::NAME, params, context(send, automation.app))
                    .await
            }
        };
        match sent {
            Ok(_) => {}
            Err(refused) if target.is_some() && refused_outright(&refused) => {
                return Ok(Err(refused));
            }
            Err(error) => return Err(error),
        }
        let background = !reused && run.trigger != AutomationRunTrigger::Manual && target.is_none();
        Ok(Ok((
            self.stored_run(&run.id).await?,
            background.then_some(Present {
                session_id,
                project: None,
                app: automation.app,
            }),
        )))
    }

    async fn recovered(
        &self,
        method: &'static str,
        params: Value,
        ctx: CommandContext,
    ) -> Result<CommandReceipt, BackendError> {
        let sessions = &self.inner.deps.sessions;
        let first = match sessions.command(method, params.clone(), ctx.clone()).await {
            Ok(_) if method == SessionsCreate::NAME && testing::fault(CREATE_REPLY_LOST) => Err(
                BackendError::new(ErrorCode::Timeout, "The test lost the create's reply."),
            ),
            first => first,
        };
        match first {
            Err(error) if !refused_outright(&error) => {
                tracing::info!(
                    event = "automations.launch", command = %ctx.command_id.0,
                    error_kind = %error.cause(),
                    "the outcome is unknown, so the launch sends the same command again: {error}"
                );
                if testing::fault(UNRECOVERED) {
                    return Err(BackendError::new(
                        ErrorCode::Timeout,
                        "The test could not recover the command.",
                    ));
                }
                sessions.command(method, params, ctx).await
            }
            first => first,
        }
    }

    pub(super) async fn new_session_path(&self, run_id: &str) -> Result<(), BackendError> {
        self.record_path(run_id, AutomationRunPath::NewSession, None)
            .await
    }

    pub(super) async fn record_path(
        &self,
        run_id: &str,
        path: AutomationRunPath,
        message_id: Option<String>,
    ) -> Result<(), BackendError> {
        let id = run_id.to_owned();
        self.write(move |tx| targets::record_path(tx, &id, path, message_id))
            .await?;
        self.changed();
        Ok(())
    }

    async fn target_work(
        &self,
        automation: &Automation,
        target: &str,
    ) -> Result<TargetWork, BackendError> {
        let (app, target) = (automation.app, target.to_owned());
        store::read(self.store(), move |conn| {
            targets::target_work(conn, app, &target)
        })
        .await?
        .ok_or_else(|| targets::target_lost(targets::TARGET_DELETED))
    }

    async fn discard_unstarted(
        &self,
        run: &AutomationRun,
        automation: &Automation,
        unstarted: Option<String>,
        fresh: bool,
    ) {
        let Some(unstarted) = unstarted else {
            return;
        };
        let work = self.target_work(automation, &unstarted).await;
        let core = &self.inner.deps.sessions;
        let mut outcome = core
            .discard_unstarted_session(&SessionId(unstarted), &automation.definition.id)
            .await
            .map(drop);
        if let (true, Ok(()), Ok(work)) = (fresh, &outcome, work) {
            outcome = match core.open_project(automation.definition.cwd.clone()).await {
                Ok(project) => {
                    let workspace = &self.inner.deps.workspace;
                    match workspace.remove_worktree(&project.id, &work.cwd).await {
                        Ok(removal) if removal.removed => Ok(()),
                        Ok(_) => Err(BackendError::new(
                            ErrorCode::Conflict,
                            format!("{} was kept", work.cwd),
                        )),
                        Err(error) => Err(error),
                    }
                }
                Err(error) => Err(error),
            };
        }
        if let Err(error) = outcome {
            tracing::warn!(
                event = "automations.launch", run = %run.id, error_kind = %error.cause(),
                "what the unstarted run session left stays: {error}"
            );
        }
    }

    async fn target_of(
        &self,
        automation: &Automation,
        target: &str,
    ) -> Result<AutomationTargetSession, BackendError> {
        let (app, target) = (automation.app, target.to_owned());
        store::read(self.store(), move |conn| {
            targets::target_session(conn, app, &target)
        })
        .await
    }

    async fn launch_targeted(
        &self,
        run: &AutomationRun,
        automation: &Automation,
        target: &str,
        ids: &LaunchIds,
        placed: &mut Option<String>,
    ) -> Result<(), BackendError> {
        let core = &self.inner.deps.sessions;
        *placed = Some(target.to_owned());
        let anchor = CommandId(queued_turn_anchor(target, &ids.send.0));
        let message_id = anchor.0.clone();
        let (id, held, now) = (run.id.clone(), target.to_owned(), self.now());
        let recorded = self
            .write(move |tx| store::hold_target(tx, &id, &held, &anchor, now))
            .await?;
        if !recorded {
            return Err(run_ended(&run.id));
        }
        self.changed();
        self.require_active()?;
        let definition = &automation.definition;
        let body = run
            .prompt
            .clone()
            .unwrap_or_else(|| definition.prompt.clone());
        let message = AgentMessage {
            from: target.to_owned(),
            to: target.to_owned(),
            origin: Some(Actor::automation(&definition.id)),
            ..direct_message(&definition.id, &definition.name, body)
        };
        let params = json!({
            "sessionId": target,
            "text": agent_turn_text(std::slice::from_ref(&message)),
            "followUp": "steer",
        });
        let sent = CommandContext {
            messages: vec![message],
            ..CommandContext::system(ids.send.clone(), automation.app)
        };
        if testing::fault(DIRECT_REFUSED) {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                "The test refused the direct delivery.",
            ));
        }
        core.command(SessionsQueue::NAME, params, sent).await?;
        self.record_path(&run.id, AutomationRunPath::Direct, Some(message_id))
            .await?;
        let (id, queue_id) = (run.id.clone(), ids.send.clone());
        self.write(move |tx| store::confirm_queued(tx, &id, &queue_id))
            .await
    }

    async fn create_session(
        &self,
        run: &AutomationRun,
        automation: &Automation,
        (project_id, project_cwd): (&str, &str),
        ids: &LaunchIds,
        target: Option<&TargetWork>,
    ) -> Result<String, BackendError> {
        let definition = &automation.definition;
        let (module, creation) = match target {
            Some(target) => {
                let (module, creation) = self.run_session(automation, &target.id).await?;
                (Some(module), Some(creation))
            }
            None => (None, None),
        };
        let worktree = match definition.workspace_mode {
            AutomationWorkspaceMode::Worktree => Some(
                self.inner
                    .deps
                    .workspace
                    .create_worktree(
                        target.map_or(project_cwd, |target| target.cwd.as_str()),
                        definition.worktree_base.as_deref().unwrap_or("HEAD"),
                        &self.inner.launches.stop,
                    )
                    .await?,
            ),
            _ => None,
        };
        let worktree_cwd = match (&worktree, definition.workspace_mode) {
            (Some((path, _)), _) => Some(path.to_string_lossy().into_owned()),
            (None, AutomationWorkspaceMode::Existing) => Some(definition.worktree_cwd.clone()),
            (None, _) => target
                .map(|target| target.cwd.clone())
                .filter(|cwd| cwd != project_cwd),
        };
        let mut params = json!({
            "projectId": project_id,
            "harness": definition.harness,
            "model": definition.model,
            "modelSettings": definition.model_settings,
            "runtimeMode": definition.runtime_mode,
        });
        chosen_session_options(&mut params, run, definition);
        if let Some(cwd) = &worktree_cwd {
            params["worktreeCwd"] = json!(cwd);
        }
        if let Some((_, Some(branch))) = &worktree {
            params["autoWorktreeBranch"] = json!(branch);
        }
        let created = self
            .recovered(
                SessionsCreate::NAME,
                params,
                CommandContext {
                    module,
                    creation,
                    ..context(&ids.create, automation.app)
                },
            )
            .await;
        match (created, &worktree_cwd) {
            (Ok(receipt), _) => Ok(receipt.session_id),
            (Err(error), Some(cwd)) if worktree.is_some() => {
                match self
                    .inner
                    .deps
                    .workspace
                    .remove_worktree(project_id, cwd)
                    .await
                {
                    Ok(removal) if removal.removed => {}
                    Ok(_) => {
                        tracing::warn!(
                            event = "automations.worktree_cleanup",
                            "unused worktree removal was refused"
                        )
                    }
                    Err(cleanup) => {
                        tracing::warn!(event = "automations.worktree_cleanup", error_kind = %cleanup.cause(), "cannot remove unused worktree")
                    }
                }
                Err(error)
            }
            (Err(error), _) => Err(error),
        }
    }

    async fn run_session(
        &self,
        automation: &Automation,
        target: &str,
    ) -> Result<(ModuleCreation, NewCreation), BackendError> {
        let definition = &automation.definition;
        let (app, id) = (automation.app, target.to_owned());
        let (harness, depth) = store::read(self.store(), move |conn| {
            targets::run_session_place(conn, app, &id)
        })
        .await?;
        let module = <super::AutomationsModule as minicode_runtime::Module>::ID;
        let values = BTreeMap::from([
            (
                RUN_AUTOMATION_ID.to_owned(),
                AttrValue::Text(definition.id.clone()),
            ),
            (
                RUN_AUTOMATION_NAME.to_owned(),
                AttrValue::Text(definition.name.clone()),
            ),
        ]);
        let attributes = self
            .inner
            .deps
            .sessions
            .attributes_for(module)
            .creation(values)
            .map_err(BackendError::from)?;
        let creation = NewCreation {
            creator_id: target.to_owned(),
            creator_harness: harness,
            kind: CreationKind::Attached,
            depth,
            may_orchestrate: definition.agent_mode != Some(AgentModeSetting::Off),
            reports_at_creation: true,
        };
        Ok((attributes, creation))
    }

    async fn reusable(
        &self,
        automation: &Automation,
        project_cwd: &str,
    ) -> Result<Option<String>, BackendError> {
        let definition = &automation.definition;
        let Some(last) = &automation.last_session_id else {
            return Ok(None);
        };
        let new_worktree = definition.workspace_mode == AutomationWorkspaceMode::Worktree;
        if !definition.reuse_session
            || definition.target_session_id.is_some()
            || new_worktree
            || automation.last_session_environment_id.is_some()
        {
            return Ok(None);
        }
        let Some(value) = self
            .inner
            .deps
            .sessions
            .session(automation.app, &SessionId(last.clone()))
            .await?
        else {
            return Ok(None);
        };
        let eligible = value.session.parent_session_id.is_none()
            && may_reuse(&value, definition, project_cwd, &definition.worktree_cwd);
        Ok(eligible.then(|| value.session.id.clone()))
    }

    pub(super) async fn reserve(
        &self,
        run_id: &str,
        session_id: &str,
    ) -> Result<Reservation, BackendError> {
        let now = self.now();
        let (id, session) = (run_id.to_owned(), session_id.to_owned());
        self.write(move |tx| store::reserve_session(tx, &id, &session, now))
            .await
    }

    async fn fail(&self, run_id: &str, session_id: Option<&str>, error: &BackendError) {
        let now = self.now();
        let (id, session, message) = (
            run_id.to_owned(),
            session_id.map(str::to_owned),
            error.message.clone(),
        );
        let refused_for_disk =
            session.is_none() && error.reason.as_deref() == Some(capacity::STORAGE_FULL);
        let ended = if refused_for_disk {
            AutomationRunStatus::Skipped
        } else {
            AutomationRunStatus::Failed
        };
        let failed = self
            .write(move |tx| {
                store::transition(
                    tx,
                    &id,
                    &[AutomationRunStatus::Pending, AutomationRunStatus::Running],
                    ended,
                    session.as_deref(),
                    Some(&message),
                    now,
                )
            })
            .await;
        match failed {
            Ok(Some(_)) => self.changed(),
            Ok(None) => {}
            Err(error) if error.code == ErrorCode::NotFound => tracing::debug!(
                event = "automations.launch", run = %run_id,
                "the automation or its run was deleted before failure recording"
            ),
            Err(error) => tracing::error!(
                error_kind = %error.cause(),
                event = "automations.launch",
                subsystem = "automations",
                outcome = "error",
                run = %run_id,
                "cannot record the failed automation run: {error}"
            ),
        }
    }

    pub(super) fn require_active(&self) -> Result<&minicode_runtime::ModuleContext, BackendError> {
        let ctx = self.require_available()?;
        if self.inner.launches.stop.is_cancelled() || self.closing() {
            return Err(stopped());
        }
        Ok(ctx)
    }

    fn present(&self, present: Present) {
        self.inner.deps.presentation.publish(
            present.app,
            PresentationIntent::OpenSession(OpenSessionParams {
                session_id: present.session_id,
                placement: Some(SessionPlacement::Background),
                beside_session_id: None,
                project: present.project,
            }),
        );
    }
}

pub(super) fn may_reuse(
    value: &HostSession,
    definition: &AutomationUpsert,
    project_cwd: &str,
    worktree_cwd: &str,
) -> bool {
    let session = &value.session;
    if session.harness != definition.harness
        || value.status == SessionStatus::Running
        || session.busy
        || session.worktree_removed
    {
        return false;
    }
    match definition.workspace_mode {
        AutomationWorkspaceMode::Current => {
            session.workspace_mode != Some(WorkspaceMode::Worktree)
                && session.worktree_cwd.is_none()
                && path_key(&session.cwd) == path_key(project_cwd)
        }
        _ => {
            let cwd = session.worktree_cwd.as_deref().unwrap_or(&session.cwd);
            path_key(cwd) == path_key(worktree_cwd)
        }
    }
}

pub(super) fn chosen_session_options(
    params: &mut Value,
    run: &AutomationRun,
    definition: &AutomationUpsert,
) {
    let title = match &definition.title {
        Some(title) => title.clone(),
        None if run.trigger == AutomationRunTrigger::Event => {
            definition.harness.as_str().to_owned()
        }
        None => format_session_title(definition.harness, &definition.name),
    };
    params["presentation"] = json!({ "title": title });
    if let Some(mode) = definition.agent_mode {
        params["agentMode"] = json!(mode);
    }
    if let Some(mascot) = &definition.mascot {
        params["attributes"] = json!({ "mascot": mascot });
    }
    match definition.fallback_models.as_deref() {
        Some([]) | None => params["fallbackDisabled"] = json!(true),
        Some(models) => params["fallbackModels"] = json!(models),
    }
}

fn context(command_id: &CommandId, owner: AppId) -> CommandContext {
    CommandContext {
        user_origin: true,
        ..CommandContext::system(command_id.clone(), owner)
    }
}

pub(crate) fn direct_message(id: &str, name: &str, body: String) -> AgentMessage {
    AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        automation: Some(AutomationSender {
            id: id.to_owned(),
            name: name.to_owned(),
        }),
        body,
        ..AgentMessage::default()
    }
}

pub(crate) fn direct_text(id: &str, name: &str, body: &str) -> String {
    agent_turn_text(&[direct_message(id, name, body.to_owned())])
}

fn refused_outright(error: &BackendError) -> bool {
    matches!(
        error.code,
        ErrorCode::BadRequest
            | ErrorCode::Forbidden
            | ErrorCode::NotFound
            | ErrorCode::Conflict
            | ErrorCode::Busy
            | ErrorCode::LimitExceeded
            | ErrorCode::Unsupported
            | ErrorCode::InteractionRequired
    )
}

fn stopped() -> BackendError {
    BackendError::new(ErrorCode::Unavailable, "Automation launcher is stopped.")
}

pub(super) fn session_taken(session_id: &str) -> BackendError {
    BackendError::new(
        ErrorCode::Internal,
        format!("the new session {session_id} is already held by another automation run"),
    )
}

pub(super) fn run_ended(run_id: &str) -> BackendError {
    BackendError::new(
        ErrorCode::Conflict,
        format!("Automation run {run_id} ended before its prompt was sent"),
    )
    .with_reason("automation_run_ended")
}
