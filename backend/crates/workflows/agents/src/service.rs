use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::actions::{self, FOLDER_NAME_CHARS, TITLE_CHARS, from_backend};
use crate::contract::{self, AgentAction, AgentFailure, validate_agent_input};
use crate::receipts::{self, AgentReceipts};
use crate::store::AgentStore;
use crate::{
    AgentAccountUsage, AgentAutomations, AgentCaller, AgentMachines, AgentRemoteChildren,
    AgentsDeps, RemoteChildrenDb,
};
use minicode_artifacts::ArtifactsService;
use minicode_context::notes::NotesService;
use minicode_git::removal::SessionsOf;
use minicode_git::worktrees::WorktreeService;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, SessionId};
use minicode_organization::Organization;
use minicode_platform::service::shell_quote;
use minicode_platform::store::{Store, StoreError};
use minicode_plugins::Badges;
use minicode_protocol::agent::{AgentCall, AgentCallParams, AgentErrorCode, AgentReply};
use minicode_protocol::context::{NoteUpsert, NotesListParams};
use minicode_protocol::history::SessionFolder;
use minicode_protocol::sessions::{
    AgentMessage, AgentMessageKind, Block, HostProject, HostSession, QueuePause, QueueStatus,
    Session, SessionStatus, SessionsCancel, SessionsDraft, SessionsQueue, SessionsSend,
    SessionsSteer, UserBlock,
};
use minicode_protocol::settings::FollowUpBehavior;
use minicode_protocol::worktrees::{WorktreesCreateParams, WorktreesRemoveParams};
use minicode_protocol::{AppId, Method};
use minicode_runtime::backend::presentation::Presentation;
use minicode_runtime::blobs::BlobStore;
use minicode_runtime::settings::SettingsService;
use minicode_runtime::storage::Storage;
use minicode_runtime::{CallContext, Events};
use minicode_sessions::agents::AgentMode;
use minicode_sessions::agents::grants::{GrantResolver, TurnGrant};
use minicode_sessions::api::{CommandContext, SessionPatch, SessionsApi};
use minicode_sessions::attributes::ModuleAttributes;
use minicode_sessions::errors::NO_AGENT_TURN;
use minicode_transcript::agent_app::agent_turn_text;
use minicode_transcript::session::session_needs_input;
use minicode_transcript::turns::{recorded_turn_block, since_reset};

pub(crate) const INPUT_BYTES: u64 = 262_144;

const REQUEST_ID_CHARS: usize = 128;

pub(super) const NO_TURN: &str = "No active Minicode agent turn";

const NOTES_PAGE: i64 = 30;
const NOTES_PAGE_MAX: i64 = 100;

pub(crate) struct AgentService {
    pub(crate) sessions: SessionsApi,
    pub(crate) organization: Organization,
    grants: GrantResolver,
    pub(crate) worktrees: WorktreeService,
    notes: NotesService,
    pub(crate) settings: SettingsService,
    pub(crate) presentation: Presentation,
    receipts: AgentReceipts,
    pub(crate) artifacts: ArtifactsService,
    pub(crate) models_dir: PathBuf,
    pub(crate) attributes: ModuleAttributes,
    pub(crate) badges: Badges,
    pub(crate) automations: Arc<dyn AgentAutomations>,
    pub(crate) account_usage: Arc<dyn AgentAccountUsage>,
    pub(crate) machines: Arc<dyn AgentMachines>,
    pub(crate) remote_children: Option<Arc<dyn AgentRemoteChildren>>,
    pub(crate) remote_db: Option<Arc<dyn RemoteChildrenDb>>,
    pub(crate) storage: Storage,
    pub(crate) blobs: Arc<dyn BlobStore>,
    pub(crate) note_changes: Events<String>,
}

impl AgentService {
    pub(crate) fn new(deps: AgentsDeps) -> AgentService {
        let AgentsDeps {
            sessions,
            organization,
            worktrees,
            notes,
            settings,
            presentation,
            links: _,
            artifacts,
            models_dir,
            attributes,
            badges,
            automations,
            account_usage,
            machines,
            remote_children,
            remote_db,
            storage,
            blobs,
        } = deps;
        AgentService {
            grants: sessions.grants(),
            receipts: AgentReceipts::new(sessions.store().clone()),
            sessions,
            organization,
            worktrees,
            notes,
            settings,
            presentation,
            artifacts,
            models_dir,
            attributes,
            badges,
            automations,
            account_usage,
            machines,
            remote_children,
            remote_db,
            storage,
            blobs,
            note_changes: Events::new(),
        }
    }

    pub(crate) fn caller_of(grant: &TurnGrant) -> AgentCaller {
        AgentCaller {
            app: grant.app,
            session: SessionId(grant.session_id.clone()),
            mode: grant.mode,
        }
    }

    async fn stop_remote(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
        request_id: &str,
    ) -> Result<Option<Value>, AgentFailure> {
        let Some(remote) = &self.remote_children else {
            return Ok(None);
        };
        remote
            .stop(
                &Self::caller_of(grant),
                &text(input, "sessionId"),
                &format!("stop:{}:{request_id}", grant.session_id),
            )
            .await
            .map_err(from_backend)
    }

    pub(crate) async fn drain(&self) {
        self.receipts.drain().await;
    }

    pub(crate) async fn call(
        self: Arc<Self>,
        ctx: CallContext,
        params: AgentCallParams,
    ) -> Result<AgentReply, BackendError> {
        let Some(scope) = ctx.grant else {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                format!("{} takes an agent connection's grant", AgentCall::NAME),
            )
            .with_reason("grant_required"));
        };
        let AgentCallParams {
            action,
            input,
            request_id,
        } = params;
        if !valid_request_id(&request_id) {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "Request IDs need 1-128 characters: letters, digits, - and _",
            )
            .with_reason("request_id_invalid"));
        }
        let action = contract::action_name(&action);
        let started = tokio::time::Instant::now();
        let session_id = self
            .grants
            .resolve(&scope.token)
            .map(|grant| grant.session_id);
        let reply = match self
            .dispatch(&scope.token, &action, input, &request_id)
            .await
        {
            Ok(reply) => reply,
            Err(failure) => receipts::failed(&request_id, failure),
        };
        tracing::info!(
            event = "agents.call",
            action = contract::known(&action).unwrap_or("unknown"),
            code = reply.code.map_or("ok", error_code),
            duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            session_id = session_id.as_deref(),
            request_id,
        );
        Ok(reply)
    }

    async fn dispatch(
        self: &Arc<Self>,
        token: &str,
        action: &str,
        mut input: Map<String, Value>,
        request_id: &str,
    ) -> Result<AgentReply, AgentFailure> {
        let bytes = Value::Object(input.clone()).to_string().len();
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        if bytes > INPUT_BYTES {
            return Err(AgentFailure::new(
                AgentErrorCode::Limit,
                format!(
                    "The input is too large: agent_input_bytes={INPUT_BYTES}, asked for {bytes}"
                ),
            ));
        }
        let grant = self
            .grants
            .resolve(token)
            .ok_or_else(|| AgentFailure::new(AgentErrorCode::Unauthorized, NO_TURN))?;
        self.guard(&grant)?;
        let action = contract::addressed(action, grant.mode, grant.app, &mut input)?;
        contract::coerce(action, &mut input);
        let (named, effectful) = validate_agent_input(grant.mode, grant.app, action, &input)?;
        if !effectful {
            let result = self.execute(&grant, named, &input, request_id).await?;
            return Ok(AgentReply::success(request_id, result));
        }
        let signature = receipts::signature(grant.app, action, &input);
        let service = Arc::clone(self);
        let (owned, request) = (grant.clone(), request_id.to_owned());
        let effect = async move {
            match service.execute(&owned, named, &input, &request).await {
                Ok(result) => AgentReply::success(&request, result),
                Err(failure) => receipts::failed(&request, failure),
            }
        };
        let recheck = || self.guard(&grant);
        Ok(self
            .receipts
            .run(&grant.session_id, request_id, signature, recheck, effect)
            .await)
    }

    pub(crate) fn guard(&self, grant: &TurnGrant) -> Result<(), AgentFailure> {
        let live = self.grants.resolve(grant.token.expose()).as_ref() == Some(grant)
            && !self
                .sessions
                .is_retiring(&SessionId(grant.session_id.clone()));
        if live {
            Ok(())
        } else {
            Err(AgentFailure::new(AgentErrorCode::Unauthorized, NO_TURN))
        }
    }

    pub(crate) fn still_allowed(&self, grant: &TurnGrant) -> Result<(), BackendError> {
        self.guard(grant).map_err(|failure| {
            BackendError::new(ErrorCode::Forbidden, failure.message).with_reason(NO_AGENT_TURN)
        })
    }

    async fn stop_all(
        &self,
        grant: &TurnGrant,
        id: &SessionId,
        request: Option<String>,
    ) -> Result<bool, AgentFailure> {
        let params = json!({ "sessionId": id.0, "agents": true });
        let mut context = Self::command_context(grant);
        context.stop_request = request;
        let cancelled = self
            .sessions
            .command(SessionsCancel::NAME, params, context)
            .await;
        match cancelled {
            Ok(_) => Ok(true),
            Err(error) if error.reason.as_deref() == Some("stale_run") => Ok(false),
            Err(error) => Err(from_backend(error)),
        }
    }

    pub(crate) fn command_context(grant: &TurnGrant) -> CommandContext {
        CommandContext {
            grant: Some(grant.clone()),
            ..CommandContext::system(CommandId(Uuid::new_v4().to_string()), grant.app)
        }
    }

    async fn execute(
        &self,
        grant: &TurnGrant,
        action: AgentAction,
        input: &Map<String, Value>,
        request_id: &str,
    ) -> Result<Value, AgentFailure> {
        self.guard(grant)?;
        let caller = self.session(grant.app, &grant.session_id).await?;
        match action {
            AgentAction::Help => self.help(grant, &caller, input).await,
            AgentAction::Whoami => self.whoami(grant, &caller).await,
            AgentAction::DeliveriesGet => self.get_delivery(grant, input).await,
            AgentAction::TeamList => self.team_list(grant, input).await,
            AgentAction::TeamUpdate => self.team_update(grant, input).await,
            AgentAction::TeamSend | AgentAction::TeamAsk => {
                self.team_message(grant, action, input, request_id).await
            }
            AgentAction::TeamRead => self.team_read(grant, input).await,
            AgentAction::AccountsUsage => {
                let usage = self
                    .account_usage
                    .list(
                        input.get("provider").and_then(Value::as_str),
                        input
                            .get("includeParked")
                            .and_then(Value::as_bool)
                            .unwrap_or_default(),
                    )
                    .await
                    .map_err(from_backend)?;
                self.guard(grant)?;
                Ok(usage)
            }
            AgentAction::MachinesList => self.machines_list(grant).await,
            AgentAction::MachinesStatus => self.machines_status(grant, input).await,
            AgentAction::ModelsList => self.models(grant, &caller, input).await,
            AgentAction::ArtifactsWrite => {
                self.write_artifact(grant, &caller, input, request_id).await
            }
            AgentAction::ArtifactsList => self.list_artifacts(grant).await,
            AgentAction::ArtifactsRead => self.read_artifact(grant, input).await,
            AgentAction::SessionsRead => self.read_session(grant, &caller, input).await,
            AgentAction::SessionsPause => {
                let (owner, request) = (grant.session_id.clone(), request_id.to_owned());
                self.sessions
                    .pause_tree(grant.clone(), move |tx, result| {
                        let reply = AgentReply::success(&request, result.clone());
                        receipts::finish(tx, &owner, &request, &json!(reply).to_string())
                    })
                    .await
                    .map_err(from_backend)
            }
            AgentAction::SessionsStop | AgentAction::SessionsArchive => {
                if action == AgentAction::SessionsStop
                    && let Some(stopped) = self.stop_remote(grant, input, request_id).await?
                {
                    return Ok(stopped);
                }
                self.stop_or_archive(
                    grant,
                    input,
                    request_id,
                    action == AgentAction::SessionsArchive,
                )
                .await
            }
            AgentAction::SessionsUnarchive => self.archive(grant, input, false, None).await,
            AgentAction::SessionsSend if input.contains_key("after") => {
                self.send_after(grant, input, request_id).await
            }
            AgentAction::SessionsSend
                if ["to", "mode"].iter().any(|key| input.contains_key(*key)) =>
            {
                self.coordinate(grant, action, input, request_id).await
            }
            AgentAction::SessionsSend => self.send(grant, input, request_id).await,
            AgentAction::SessionsAsk | AgentAction::SessionsAnswer => {
                self.coordinate(grant, action, input, request_id).await
            }
            AgentAction::SessionsDraft => self.draft(grant, input).await,
            AgentAction::SessionsRename => self.rename(grant, input).await,
            AgentAction::WorktreesList => {
                let project = self.project(grant, &caller, input).await?;
                let mut listed = self
                    .worktrees
                    .list(&project.id, &CancellationToken::new())
                    .await
                    .map_err(from_backend)?;
                self.worktrees
                    .scope(SessionsOf::App(grant.app), &mut listed.worktrees)
                    .await
                    .map_err(from_backend)?;
                self.guard(grant)?;
                Ok(with_field(listed, "cwd", Value::String(project.cwd)))
            }
            AgentAction::WorktreesCreate => self.create_worktree(grant, &caller, input).await,
            AgentAction::WorktreesRemove => {
                let project = self.project(grant, &caller, input).await?;
                self.guard(grant)?;
                let params = WorktreesRemoveParams {
                    project_id: project.id,
                    path: text(input, "path"),
                    force: None,
                    keep_sessions: None,
                    app: None,
                };
                let still_allowed = || self.still_allowed(grant);
                let foreign = not_children(self.sessions.store().clone(), grant.session_id.clone());
                let removed = self
                    .worktrees
                    .remove_as_agent(params, SessionsOf::App(grant.app), &foreign, &still_allowed)
                    .await
                    .map_err(from_backend)?;
                Ok(to_value(removed))
            }
            AgentAction::FoldersList => {
                let project = self.project(grant, &caller, input).await?;
                self.guard(grant)?;
                let folders = self
                    .organization
                    .folders()
                    .list(grant.app, &project.id)
                    .await
                    .map_err(from_backend)?;
                let folders: Vec<Value> = folders
                    .into_iter()
                    .map(|folder| {
                        json!({
                            "id": folder.id,
                            "name": folder.name,
                            "sessionIds": folder.session_ids,
                        })
                    })
                    .collect();
                Ok(json!({ "cwd": project.cwd, "folders": folders }))
            }
            AgentAction::FoldersMove => self.move_to_folder(grant, &caller, input).await,
            AgentAction::ProjectsList => {
                let inventory = self.project_inventory(grant.app).await?;
                self.guard(grant)?;
                Ok(inventory)
            }
            AgentAction::SessionsList => self.list(grant, input, &caller).await,
            AgentAction::SessionsGet => {
                if let Some(remote) = &self.remote_children {
                    let caller = Self::caller_of(grant);
                    let id = text(input, "sessionId");
                    if let Some(detail) = remote.get(&caller, &id).await.map_err(from_backend)? {
                        return Ok(detail);
                    }
                }
                let target = self.target(grant, input).await?;
                let mut detail = self.describe(&target, &grant.session_id).await?;
                detail["coordination"] = self.inspect(&target, &grant.session_id).await?;
                if detail["workReason"] == "waiting_for_prerequisites" {
                    let id = target.session.id.clone();
                    detail["after"] = self
                        .sessions
                        .store()
                        .read(move |conn| {
                            Ok(AgentStore::new(conn)
                                .waiting(&id)?
                                .map_or(Value::Null, |a| json!(a.sessions())))
                        })
                        .await?;
                }
                Ok(detail)
            }
            AgentAction::SessionsStart => self.start(grant, &caller, input, request_id).await,
            AgentAction::SessionsWatch | AgentAction::SessionsUnwatch => {
                let watching = action == AgentAction::SessionsWatch;
                let target = self.target(grant, input).await?;
                self.guard(grant)?;
                let watched = self
                    .sessions
                    .watch(grant.clone(), &target.session.id, watching)
                    .await
                    .map_err(from_backend)?;
                Ok(json!({
                    "sessionId": target.session.id,
                    "watching": watching,
                    "creation": watched.creation,
                }))
            }
            AgentAction::SessionsFocus => self.focus(grant, input).await,
            AgentAction::SessionsClose => self.close(grant, input).await,
            AgentAction::NotesList => self.notes_page(input).await,
            AgentAction::NotesRead => {
                let id = text(input, "id");
                if !actions::valid_note_id(&id) {
                    return Err(AgentFailure::new(
                        AgentErrorCode::InvalidInput,
                        "Invalid note ID",
                    ));
                }
                let note = self.notes.get(&id).await.map_err(from_backend)?;
                let note = note.ok_or_else(|| {
                    AgentFailure::new(AgentErrorCode::NotFound, "Note was not found")
                })?;
                Ok(to_value(note))
            }
            AgentAction::NotesWrite => self.write_note(grant, &caller, input, request_id).await,
            AgentAction::AutomationsList
            | AgentAction::AutomationsGet
            | AgentAction::AutomationsDelete
            | AgentAction::AutomationsRun
            | AgentAction::AutomationsRuns => self.automation_action(grant, action, input).await,
            AgentAction::AutomationsSave => self.save_automation(grant, &caller, input).await,
            AgentAction::BadgeSet => self.set_badge(grant, input).await,
            AgentAction::BadgeClear => self.clear_badge(grant, input).await,
            AgentAction::VisualsShow => self.show_visual(grant, input).await,
            AgentAction::StickyAdd | AgentAction::StickyAsyncAsk | AgentAction::StickyDecide => {
                self.add_sticky(grant, action, input).await
            }
            AgentAction::StickyResolve => self.resolve_sticky(grant, input).await,
            AgentAction::StickyList => self.list_stickies(grant, input).await,
        }
    }

    async fn notes_page(&self, input: &Map<String, Value>) -> Result<Value, AgentFailure> {
        let limit = input.get("limit").map_or(Some(NOTES_PAGE), Value::as_i64);
        let offset = input.get("offset").map_or(Some(0), Value::as_i64);
        let (Some(limit), Some(offset)) = (limit, offset) else {
            return Err(page_refused());
        };
        if !(1..=NOTES_PAGE_MAX).contains(&limit) || offset < 0 {
            return Err(page_refused());
        }
        let notes = self
            .notes
            .list(NotesListParams::default())
            .await
            .map_err(from_backend)?;
        let total = notes.len();
        let page: Vec<Value> = notes
            .into_iter()
            .skip(usize::try_from(offset).unwrap_or(usize::MAX))
            .take(usize::try_from(limit).unwrap_or(0))
            .map(|note| {
                json!({
                    "id": note.id,
                    "title": note.title,
                    "preview": actions::note_preview(&note.body),
                    "sourceCwd": note.source_cwd,
                })
            })
            .collect();
        Ok(json!({ "total": total, "offset": offset, "notes": page }))
    }

    async fn write_note(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
        input: &Map<String, Value>,
        request_id: &str,
    ) -> Result<Value, AgentFailure> {
        let invalid = |message: &str| AgentFailure::new(AgentErrorCode::InvalidInput, message);
        let id = input.get("id").and_then(Value::as_str);
        if id.is_some_and(|id| !actions::valid_note_id(id)) {
            return Err(invalid("Invalid note ID"));
        }
        let current =
            match id {
                Some(id) => Some(self.notes.get(id).await.map_err(from_backend)?.ok_or_else(
                    || AgentFailure::new(AgentErrorCode::NotFound, "Note was not found"),
                )?),
                None => None,
            };
        let (title, body) = (input.get("title"), input.get("body"));
        if id.is_some() && title.is_none() && body.is_none() {
            return Err(invalid("Supply title or body to update a note"));
        }
        if id.is_none() && body.is_none() {
            return Err(invalid("body is required to create a note"));
        }
        let title = title.and_then(Value::as_str);
        if title.is_some_and(|title| title.trim().is_empty() || title.chars().count() > TITLE_CHARS)
        {
            return Err(invalid("title must be nonempty and at most 200 characters"));
        }
        let body = body.and_then(Value::as_str);
        if body.is_some_and(|body| body.chars().count() > actions::NOTE_BODY_CHARS) {
            return Err(invalid("body must be at most 240000 characters"));
        }
        let body = match body {
            Some(body) => body.replace("\r\n", "\n").replace('\r', "\n"),
            None => current
                .as_ref()
                .map(|note| note.body.clone())
                .unwrap_or_default(),
        };
        let project = self
            .sessions
            .project(&caller.project_id)
            .await
            .map_err(from_backend)?;
        let upsert = NoteUpsert {
            id: id.map_or_else(
                || format!("app-{}-{request_id}", caller.session.id),
                str::to_owned,
            ),
            title: match title {
                Some(title) => title.to_owned(),
                None => current
                    .as_ref()
                    .map_or_else(|| actions::note_title(&body), |note| note.title.clone()),
            },
            source_session_id: match &current {
                Some(note) => note.source_session_id.clone(),
                None => Some(caller.session.id.clone()),
            },
            source_block_id: current
                .as_ref()
                .and_then(|note| note.source_block_id.clone()),
            source_cwd: match &current {
                Some(note) => note.source_cwd.clone(),
                None => Some(project.cwd),
            },
            scope: current.as_ref().and_then(|note| note.scope.clone()),
            finalize_slug: title.is_some(),
            body,
        };
        self.guard(grant)?;
        let note = self.notes.upsert(upsert).await.map_err(from_backend)?;
        Ok(to_value(note))
    }
}

impl AgentService {
    async fn sanitize_unread_session(&self, mut session: Session) -> Result<Session, AgentFailure> {
        if !actions::needs_unread_sanitization(&session) {
            return Ok(session);
        }
        Ok(self
            .sessions
            .store()
            .read(move |conn| {
                actions::sanitize_unread_session(conn, &mut session)?;
                Ok(session)
            })
            .await?)
    }

    async fn read_session(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let id = text(input, "sessionId");
        if id == grant.session_id {
            let mut own = caller.session.clone();
            own.blocks = since_reset(&own.blocks).to_vec();
            let own = self.sanitize_unread_session(own).await?;
            return actions::conversation_page(&own, input);
        }
        let known_parent = id == "parent"
            || caller
                .session
                .parent_session_id
                .as_deref()
                .is_some_and(|parent| parent == id);
        if grant.mode == AgentMode::Own {
            if known_parent && caller.session.parent_session_id.is_some() {
                return Err(AgentFailure::new(
                    AgentErrorCode::Forbidden,
                    "This session cannot read its parent session; sessions read only reads your \
                     own conversation. Use sessions ask --to parent or sessions send --to parent \
                     to coordinate.",
                )
                .with_data(json!({ "reason": "parent_not_readable" })));
            }
            return Err(AgentFailure::new(
                AgentErrorCode::Forbidden,
                format!(
                    "This session can read only its own conversation (--sessionId {}); it cannot \
                     read other sessions.",
                    grant.session_id
                ),
            )
            .with_data(json!({ "reason": "own_session_only" })));
        }
        if grant.mode == AgentMode::Orchestrate
            && known_parent
            && caller.session.parent_session_id.is_some()
        {
            return Err(AgentFailure::new(
                AgentErrorCode::Forbidden,
                format!(
                    "{id} is your parent session, not a child you started; sessions read reaches \
                     your own conversation and children in sessions list. Use sessions ask --to \
                     parent or sessions send --to parent to coordinate."
                ),
            )
            .with_data(json!({ "reason": "not_your_child" })));
        }
        if let Some(remote) = &self.remote_children {
            let caller = Self::caller_of(grant);
            let limit = input
                .get("limit")
                .and_then(Value::as_i64)
                .unwrap_or(3)
                .clamp(1, 3) as usize;
            let max_chars = input
                .get("maxChars")
                .and_then(Value::as_i64)
                .unwrap_or(1_200)
                .clamp(200, 6_000) as usize;
            if let Some(page) = remote
                .read(&caller, &id, limit, max_chars)
                .await
                .map_err(from_backend)?
            {
                return Ok(page);
            }
        }
        let target = self.target(grant, input).await?;
        let target = self.sanitize_unread_session(target.session).await?;
        actions::conversation_page(&target, input)
    }

    pub(crate) async fn target(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<HostSession, AgentFailure> {
        let id = text(input, "sessionId");
        let missing = || AgentFailure::new(AgentErrorCode::NotFound, "Session was not found");
        let target = self.session(grant.app, &id).await.map_err(|_| missing())?;
        if grant.mode == AgentMode::Orchestrate {
            let parent = self.parent_of(&id).await?;
            if parent.as_deref() != Some(grant.session_id.as_str()) {
                return Err(AgentFailure::new(
                    AgentErrorCode::Forbidden,
                    format!("{id} isn't a session this one started; sessions list shows yours"),
                )
                .with_data(json!({ "reason": "not_your_child" })));
            }
        }
        if self.sessions.is_retiring(&SessionId(id.clone())) {
            return Err(AgentFailure::new(
                AgentErrorCode::StaleRequest,
                format!("Session {id} was retired by subtree deletion"),
            ));
        }
        Ok(target)
    }

    pub(crate) async fn parent_of(&self, id: &str) -> Result<Option<String>, AgentFailure> {
        let id = id.to_owned();
        let creation = self
            .sessions
            .store()
            .read(move |conn| Ok(AgentStore::new(conn).creation(&id)?))
            .await?;
        Ok(creation.and_then(|creation| creation.parent_id))
    }

    pub(crate) async fn project(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
        input: &Map<String, Value>,
    ) -> Result<HostProject, AgentFailure> {
        let Some(cwd) = input.get("projectCwd") else {
            return self
                .sessions
                .project(&caller.project_id)
                .await
                .map_err(from_backend);
        };
        let cwd = cwd.as_str().unwrap_or_default();
        if cwd.starts_with("remote://") {
            return Err(AgentFailure::new(
                AgentErrorCode::Unsupported,
                "Agent actions cannot run in a remote project; projects.list marks it execution \
                 unsupported",
            ));
        }
        let invalid = || {
            AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "projectCwd must be a project folder",
            )
        };
        if !Path::new(cwd).is_absolute() {
            return Err(invalid());
        }
        match tokio::fs::metadata(cwd).await {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(invalid()),
            Err(_) => {
                return Err(AgentFailure::new(
                    AgentErrorCode::NotFound,
                    format!("Project folder {cwd} does not exist"),
                ));
            }
        }
        self.guard(grant)?;
        self.sessions
            .open_project(cwd.to_owned())
            .await
            .map_err(from_backend)
    }

    pub(crate) async fn caller_exchange(&self, grant: &TurnGrant) -> Option<String> {
        let caller = self.session(grant.app, &grant.session_id).await.ok()?;
        let index = recorded_turn_block(&caller.session.blocks, &grant.run_id)?;
        match &*caller.session.blocks[index] {
            Block::User(UserBlock {
                turn: Some(turn), ..
            }) => turn
                .provenance
                .as_ref()
                .map(|provenance| provenance.exchange_id.clone()),
            _ => None,
        }
    }

    pub(crate) async fn session(
        &self,
        owner: AppId,
        id: &str,
    ) -> Result<HostSession, AgentFailure> {
        self.sessions
            .session(owner, &SessionId(id.to_owned()))
            .await
            .map_err(from_backend)?
            .ok_or_else(|| AgentFailure::new(AgentErrorCode::NotFound, "Session was not found"))
    }
}

fn paused_reply(session: &Session) -> &'static str {
    if !session.uncertain_queue_ids.is_empty() {
        return "Queued: this session's queue is paused because an earlier message's delivery is \
                uncertain. It goes once the user discards that message and resumes the queue.";
    }
    match session.queue_pause {
        Some(QueuePause::Stopped) => {
            "Queued behind the user's pause: it waits in this session's paused queue until the \
             user presses Resume."
        }
        Some(QueuePause::Refused) => {
            "Queued: this session's queue is paused because its harness didn't take a queued \
             message. It goes when the user presses Resume."
        }
        _ => "Queued: this session's queue is paused. It goes when the user presses Resume.",
    }
}

fn paused_after(session: &Session) -> &'static str {
    if session.uncertain_queue_ids.is_empty() {
        " Its queue is paused, so it goes once the user presses Resume."
    } else {
        " Its queue is paused by a message whose delivery is uncertain, so it goes once the user \
         discards that message and resumes the queue."
    }
}

fn page_refused() -> AgentFailure {
    AgentFailure::new(
        AgentErrorCode::InvalidInput,
        "limit must be 1 to 100 and offset a non-negative integer",
    )
}

fn error_code(code: AgentErrorCode) -> &'static str {
    match code {
        AgentErrorCode::Unauthorized => "unauthorized",
        AgentErrorCode::Forbidden => "forbidden",
        AgentErrorCode::NotFound => "not_found",
        AgentErrorCode::Busy => "busy",
        AgentErrorCode::Limit => "limit",
        AgentErrorCode::Unsupported => "unsupported",
        AgentErrorCode::StaleRequest => "stale_request",
        AgentErrorCode::RequestConflict => "request_conflict",
        AgentErrorCode::Uncertain => "uncertain",
        AgentErrorCode::Blocked => "blocked",
        AgentErrorCode::InvalidInput => "invalid_input",
        AgentErrorCode::Unknown => "unknown",
    }
}

pub(crate) fn valid_request_id(id: &str) -> bool {
    (1..=REQUEST_ID_CHARS).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn not_children(
    store: Store,
    parent: String,
) -> impl Fn(Vec<String>) -> BoxFuture<'static, Result<Vec<String>, BackendError>> + Sync {
    move |ids: Vec<String>| {
        let (store, parent) = (store.clone(), parent.clone());
        async move {
            store
                .read(move |conn| {
                    let agents = AgentStore::new(conn);
                    let mut others = Vec::new();
                    for id in ids {
                        let creation = agents.creation(&id)?;
                        if creation.and_then(|creation| creation.parent_id).as_deref()
                            != Some(parent.as_str())
                        {
                            others.push(id);
                        }
                    }
                    Ok(others)
                })
                .await
                .map_err(|error| BackendError::new(ErrorCode::Internal, error.to_string()))
        }
        .boxed()
    }
}

pub(crate) fn text(input: &Map<String, Value>, key: &str) -> String {
    input
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

pub(crate) fn to_value(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn with_field(value: impl serde::Serialize, key: &str, field: Value) -> Value {
    let mut object = Map::new();
    object.insert(key.to_owned(), field);
    if let Value::Object(rest) = to_value(value) {
        object.extend(rest);
    }
    Value::Object(object)
}

impl From<StoreError> for AgentFailure {
    fn from(error: StoreError) -> AgentFailure {
        if error.is_storage_full() {
            return from_backend(error.internal("the agents store"));
        }
        AgentFailure::blocked("store_failed", error.to_string())
    }
}

mod after;
mod commands;
mod coordination;
pub(crate) mod team;
