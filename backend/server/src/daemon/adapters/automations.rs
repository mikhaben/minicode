use futures::FutureExt;
use futures::future::BoxFuture;
use uuid::Uuid;

use minicode_agents::{AgentAutomationInput, AgentAutomations, AgentCaller};
use minicode_automations::service::{AutomationsService, Reach};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, SessionId, testing};
use minicode_protocol::AppId;
use minicode_protocol::automations::{
    Automation, AutomationIdParams, AutomationRun, AutomationScheduleKind, AutomationTrigger,
    AutomationTriggerKind, AutomationUpsert, AutomationWorkspaceMode, AutomationsUpsertParams,
};
use minicode_protocol::minibot::MINIBOT_APP;
use minicode_runtime::Admitted;
use minicode_sessions::agents::AgentMode;
use minicode_sessions::api::{SessionsApi, read};

const GRACE_MINUTES: i64 = 720;
const DEFAULT_MINUTE: i64 = 0;
const DEFAULT_TIME: &str = "09:00";
const DEFAULT_DAY_OF_WEEK: i64 = 1;

const CHECKED: &str = "agents.automations.checked";

async fn checked() {
    if testing::pause_armed(CHECKED) {
        let _ = tokio::task::spawn_blocking(|| testing::pause_each(CHECKED)).await;
    }
}

pub(crate) struct SessionAutomations {
    pub automations: AutomationsService,
    pub sessions: SessionsApi,
}

fn refuse_remote(definition: &AutomationUpsert) -> Result<(), BackendError> {
    if definition.cwd.starts_with("remote://") {
        return Err(BackendError::new(
            ErrorCode::Unsupported,
            "Agent actions cannot run in a remote project; projects.list marks it execution \
             unsupported",
        )
        .with_reason("automation_remote"));
    }
    Ok(())
}

fn id_params(caller: &AgentCaller, id: &str) -> AutomationIdParams {
    AutomationIdParams {
        id: id.to_owned(),
        app: Some(caller.app),
    }
}

struct Schedule {
    triggers: Vec<AutomationTrigger>,
    trigger_kind: AutomationTriggerKind,
    trigger_event: String,
    schedule_kind: AutomationScheduleKind,
    minute: i64,
    time: String,
    day_of_week: i64,
    cron: Option<String>,
}

impl Schedule {
    fn of(definition: &AutomationUpsert) -> Schedule {
        Schedule {
            triggers: definition.triggers.clone(),
            trigger_kind: definition.trigger_kind,
            trigger_event: definition.trigger_event.clone(),
            schedule_kind: definition.schedule_kind,
            minute: definition.minute,
            time: definition.time.clone(),
            day_of_week: definition.day_of_week,
            cron: definition.cron.clone(),
        }
    }

    fn of_triggers(triggers: Vec<AutomationTrigger>) -> Schedule {
        let first = triggers.first();
        Schedule {
            trigger_kind: first.map_or(AutomationTriggerKind::Time, |first| first.kind),
            trigger_event: first.map(|first| first.event.clone()).unwrap_or_default(),
            schedule_kind: first.map_or(AutomationScheduleKind::Daily, |first| first.schedule_kind),
            minute: first.map_or(DEFAULT_MINUTE, |first| first.minute),
            time: first.map_or_else(|| DEFAULT_TIME.to_owned(), |first| first.time.clone()),
            day_of_week: first.map_or(DEFAULT_DAY_OF_WEEK, |first| first.day_of_week),
            cron: first.and_then(|first| first.cron.clone()),
            triggers,
        }
    }

    fn of_fields(input: &AgentAutomationInput, stored: Option<&AutomationUpsert>) -> Schedule {
        let schedule_kind = input
            .schedule_kind
            .or(stored.map(|stored| stored.schedule_kind))
            .unwrap_or(AutomationScheduleKind::Daily);
        let minute = input
            .minute
            .or(stored.map(|stored| stored.minute))
            .unwrap_or(DEFAULT_MINUTE);
        let time = input
            .time
            .clone()
            .or(stored.map(|stored| stored.time.clone()))
            .unwrap_or_else(|| DEFAULT_TIME.to_owned());
        let day_of_week = input
            .day_of_week
            .or(stored.map(|stored| stored.day_of_week))
            .unwrap_or(DEFAULT_DAY_OF_WEEK);
        let cron = input
            .cron
            .clone()
            .or(stored.and_then(|stored| stored.cron.clone()));
        let trigger = AutomationTrigger {
            id: stored
                .and_then(|stored| stored.triggers.first())
                .map(|trigger| trigger.id.clone())
                .unwrap_or_default(),
            kind: AutomationTriggerKind::Time,
            event: String::new(),
            schedule_kind,
            minute,
            time: time.clone(),
            day_of_week,
            cron: cron.clone(),
            repos: Vec::new(),
            repo: String::new(),
            branch: String::new(),
            actor: "anyone".to_owned(),
            labels: Vec::new(),
            ignore_bots: false,
            ignore_drafts: false,
        };
        Schedule {
            triggers: vec![trigger],
            trigger_kind: AutomationTriggerKind::Time,
            trigger_event: String::new(),
            schedule_kind,
            minute,
            time,
            day_of_week,
            cron,
        }
    }

    fn merged(input: &AgentAutomationInput, stored: Option<&AutomationUpsert>) -> Schedule {
        let names_fields = input.schedule_kind.is_some()
            || input.minute.is_some()
            || input.time.is_some()
            || input.day_of_week.is_some()
            || input.cron.is_some();
        match (&input.triggers, stored) {
            (Some(triggers), _) => Schedule::of_triggers(triggers.clone()),
            (None, Some(stored)) if !names_fields => Schedule::of(stored),
            _ => Schedule::of_fields(input, stored),
        }
    }
}

impl SessionAutomations {
    async fn reach_of(&self, caller: &AgentCaller) -> Result<Reach, BackendError> {
        Ok(match caller.mode {
            AgentMode::Operator => Reach::Any,
            _ => Reach::CreatorOrTarget(
                caller.session.0.clone(),
                self.automations.granted(&caller.session.0).await?,
            ),
        })
    }

    async fn reachable(&self, caller: &AgentCaller) -> Result<Vec<Automation>, BackendError> {
        let reach = self.reach_of(caller).await?;
        let mut listed = self.automations.list(caller.app, false).await?;
        listed.retain(|automation| reach.allows(&automation.definition));
        Ok(listed)
    }

    async fn own(&self, caller: &AgentCaller, id: &str) -> Result<Automation, BackendError> {
        self.reachable(caller)
            .await?
            .into_iter()
            .find(|automation| automation.definition.id == id)
            .ok_or_else(|| {
                BackendError::new(ErrorCode::NotFound, format!("Automation {id} not found"))
                    .with_reason("automation_not_found")
            })
    }

    async fn project_folder(&self, caller: &AgentCaller, id: &str) -> Result<String, BackendError> {
        let session = SessionId(id.to_owned());
        let Some(summary) = read::summary(self.sessions.store(), caller.app, &session).await?
        else {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("Session {id} not found"),
            ));
        };
        Ok(self.sessions.project(&summary.project_id).await?.cwd)
    }

    async fn save_input(
        &self,
        caller: &AgentCaller,
        input: AgentAutomationInput,
    ) -> Result<Automation, BackendError> {
        let previous = match &input.id {
            Some(id) => Some(self.own(caller, id).await?.definition),
            None => None,
        };
        checked().await;
        let stored = previous.as_ref();
        let Some(session) =
            read::summary(self.sessions.store(), caller.app, &caller.session).await?
        else {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("Session {} not found", caller.session.0),
            ));
        };
        let cwd = match (&input.destination, &input.project_cwd, stored) {
            (Some(target), _, Some(stored))
                if stored.target_session_id.as_ref() == Some(target) =>
            {
                stored.cwd.clone()
            }
            (Some(target), _, _) => self.project_folder(caller, target).await?,
            (None, Some(cwd), _) => cwd.clone(),
            (None, None, Some(stored)) => stored.cwd.clone(),
            (None, None, None) => self.sessions.project(&session.project_id).await?.cwd,
        };
        let Schedule {
            triggers,
            trigger_kind,
            trigger_event,
            schedule_kind,
            minute,
            time,
            day_of_week,
            cron,
        } = Schedule::merged(&input, stored);
        let targeted = input.destination.is_some();
        let new_chat = stored.filter(|_| !targeted);
        let automation = AutomationUpsert {
            id: input
                .id
                .unwrap_or_else(|| format!("agent-{}", Uuid::now_v7())),
            name: input
                .name
                .or(stored.map(|stored| stored.name.clone()))
                .unwrap_or_default(),
            prompt: input
                .prompt
                .or(stored.map(|stored| stored.prompt.clone()))
                .unwrap_or_default(),
            harness: input
                .harness
                .or(stored.map(|stored| stored.harness))
                .unwrap_or(session.harness),
            model: input
                .model
                .or(stored.map(|stored| stored.model.clone()))
                .unwrap_or(session.model),
            model_settings: input
                .model_settings
                .or(stored.map(|stored| stored.model_settings.clone()))
                .unwrap_or(session.model_settings),
            cwd,
            workspace_mode: input
                .workspace_mode
                .or(stored
                    .map(|stored| stored.workspace_mode)
                    .filter(|mode| !targeted || *mode != AutomationWorkspaceMode::Existing))
                .unwrap_or(AutomationWorkspaceMode::Current),
            worktree_cwd: input
                .worktree_cwd
                .or(new_chat.map(|stored| stored.worktree_cwd.clone()))
                .unwrap_or_default(),
            session_folder_id: input
                .session_folder_id
                .or(new_chat.map(|stored| stored.session_folder_id.clone()))
                .unwrap_or_default(),
            reuse_session: input
                .reuse_session
                .or(new_chat.map(|stored| stored.reuse_session))
                .unwrap_or(false),
            runtime_mode: input
                .runtime_mode
                .or(stored.map(|stored| stored.runtime_mode))
                .unwrap_or(session.runtime_mode),
            trigger_kind,
            trigger_event,
            schedule_kind,
            minute,
            time,
            day_of_week,
            cron,
            triggers,
            missed_run_grace_minutes: input
                .missed_run_grace_minutes
                .or(stored.map(|stored| stored.missed_run_grace_minutes))
                .unwrap_or(GRACE_MINUTES),
            enabled: input
                .enabled
                .or(stored.map(|stored| stored.enabled))
                .unwrap_or(true),
            target_session_id: input.destination,
            worktree_base: input
                .worktree_base
                .or(stored.and_then(|stored| stored.worktree_base.clone())),
            title: input
                .title
                .or(new_chat.and_then(|stored| stored.title.clone())),
            agent_mode: input
                .agent_mode
                .or(stored.and_then(|stored| stored.agent_mode)),
            mascot: input
                .mascot
                .or(new_chat.and_then(|stored| stored.mascot.clone())),
            creator_session_id: match stored {
                Some(stored) => stored.creator_session_id.clone(),
                None => Some(caller.session.0.clone()),
            },
            fallback_models: input
                .fallback_models
                .or(stored.and_then(|stored| stored.fallback_models.clone())),
        };
        let params = AutomationsUpsertParams {
            automation,
            must_exist: stored.is_some(),
            app: Some(caller.app),
        };
        self.automations
            .upsert(params, caller.app, false, self.reach_of(caller).await?)
            .await
    }
}

impl AgentAutomations for SessionAutomations {
    fn list<'a>(
        &'a self,
        caller: &'a AgentCaller,
    ) -> BoxFuture<'a, Result<Vec<Automation>, BackendError>> {
        self.reachable(caller).boxed()
    }

    fn get<'a>(
        &'a self,
        caller: &'a AgentCaller,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Automation, BackendError>> {
        self.own(caller, id).boxed()
    }

    fn save<'a>(
        &'a self,
        caller: &'a AgentCaller,
        input: AgentAutomationInput,
    ) -> BoxFuture<'a, Result<Automation, BackendError>> {
        self.save_input(caller, input).boxed()
    }

    fn delete<'a>(
        &'a self,
        caller: &'a AgentCaller,
        id: &'a str,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        async move {
            self.own(caller, id).await?;
            checked().await;
            self.automations
                .delete(
                    id_params(caller, id),
                    caller.app,
                    false,
                    self.reach_of(caller).await?,
                )
                .await?;
            Ok(())
        }
        .boxed()
    }

    fn run<'a>(
        &'a self,
        caller: &'a AgentCaller,
        id: &'a str,
    ) -> BoxFuture<'a, Result<AutomationRun, BackendError>> {
        async move {
            refuse_remote(&self.own(caller, id).await?.definition)?;
            checked().await;
            let command = CommandId(Uuid::new_v4().to_string());
            match self
                .automations
                .run_now(
                    command,
                    id_params(caller, id),
                    caller.app,
                    false,
                    self.reach_of(caller).await?,
                )
                .await?
            {
                Admitted::Done(run) => Ok(run),
                Admitted::Effect(launch) => launch.await,
            }
        }
        .boxed()
    }

    fn runs<'a>(
        &'a self,
        caller: &'a AgentCaller,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<AutomationRun>, BackendError>> {
        async move {
            self.own(caller, id).await?;
            self.automations
                .runs(
                    id_params(caller, id),
                    caller.app,
                    false,
                    self.reach_of(caller).await?,
                )
                .await
        }
        .boxed()
    }

    fn targets_creator_by_default(&self, app: AppId) -> bool {
        app == MINIBOT_APP
    }

    fn repairs<'a>(
        &'a self,
        app: AppId,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, BackendError>> {
        async move {
            let granted = self.automations.granted(session_id).await?;
            if granted.is_empty() {
                return Ok(Vec::new());
            }
            let automations = self.automations.list(app, false).await?;
            Ok(automations
                .into_iter()
                .filter(|automation| granted.contains(&automation.definition.id))
                .filter_map(|automation| automation.definition.target_session_id)
                .collect())
        }
        .boxed()
    }
}
