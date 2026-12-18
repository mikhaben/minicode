use minicode_kernel::error::BackendError;
use minicode_kernel::{CommandId, SessionId, testing};
use minicode_protocol::minibot::{
    MinibotHome, MinibotHomeEnsureParams, MinibotProfile, MinibotProfileUpdateParams,
};
use minicode_protocol::sessions::{HostSessionSummary, SessionsCreate};
use minicode_protocol::{AppId, Method};
use minicode_sessions::api::{CommandContext, SessionPatch, read};
use serde_json::json;
use uuid::Uuid;

use super::MinibotModule;
use super::error::MinibotError;
use super::files;
use super::profile::{self, Row};

const ENSURE_ARRIVED: &str = "minibot.home.ensure";
const BEFORE_CREATE: &str = "minibot.home.before_create";

impl MinibotModule {
    pub(crate) async fn ensure(
        &self,
        app: AppId,
        params: MinibotHomeEnsureParams,
    ) -> Result<MinibotHome, MinibotError> {
        if testing::pause_armed(ENSURE_ARRIVED) {
            let _ = tokio::task::spawn_blocking(|| testing::pause_each(ENSURE_ARRIVED)).await;
        }
        let _held = self.lock.lock().await;
        let mut row = self.row(app).await?;
        let keep_in_mind = files::read_keep_in_mind(&self.home).await?;
        if let Some(summary) = self.home_summary(app, &row).await? {
            files::write(&self.home, &row.name, row.tone, &keep_in_mind)?;
            self.align(app, &summary, &row.name).await?;
            return self.home_of(summary.id, summary.project_id).await;
        }
        if testing::pause_armed(BEFORE_CREATE) {
            let _ = tokio::task::spawn_blocking(|| testing::pause(BEFORE_CREATE)).await;
        }
        files::write(&self.home, &row.name, row.tone, &keep_in_mind)?;
        let project = self.sessions.open_project(self.cwd()).await?;
        let project = self.organization.add(app, project).await?;
        let (command_id, create) = match row.pending.clone() {
            Some(pending) => pending,
            None => {
                let mut create = json!({
                    "projectId": project.id,
                    "harness": params.harness,
                    "model": params.model,
                    "runtimeMode": params.runtime_mode,
                    "presentation": { "title": row.name },
                });
                if let Some(settings) = &params.model_settings {
                    create["modelSettings"] = json!(settings);
                }
                (Uuid::now_v7().to_string(), create.to_string())
            }
        };
        row.home_session_id = None;
        row.home_project_id = None;
        row.pending = Some((command_id.clone(), create.clone()));
        self.save(app, &row).await?;
        let create = serde_json::from_str(&create).map_err(|error| {
            BackendError::new(
                minicode_kernel::error::ErrorCode::Internal,
                format!("MiniBot's reserved session params don't parse: {error}"),
            )
        })?;
        let created = self
            .sessions
            .command(
                SessionsCreate::NAME,
                create,
                CommandContext::system(CommandId(command_id), app),
            )
            .await;
        let receipt = match created {
            Ok(receipt) => receipt,
            Err(error) => {
                if !error.uncertain {
                    row.pending = None;
                    self.save(app, &row).await?;
                }
                return Err(error.into());
            }
        };
        let session = SessionId(receipt.session_id.clone());
        let summary = read::summary(self.sessions.store(), app, &session).await?;
        row.home_session_id = Some(receipt.session_id);
        row.home_project_id = Some(project.id);
        row.pending = None;
        self.save(app, &row).await?;
        let Some(summary) = summary else {
            return Err(BackendError::new(
                minicode_kernel::error::ErrorCode::Internal,
                format!("MiniBot's new home session {} is gone", session.0),
            )
            .into());
        };
        self.align(app, &summary, &row.name).await?;
        self.home_of(summary.id, summary.project_id).await
    }

    pub(crate) async fn update(
        &self,
        app: AppId,
        patch: MinibotProfileUpdateParams,
    ) -> Result<MinibotProfile, MinibotError> {
        let _held = self.lock.lock().await;
        let mut row = self.row(app).await?;
        row.apply(&patch)?;
        let keep_in_mind = patch
            .keep_in_mind
            .as_deref()
            .map(profile::keep_in_mind)
            .transpose()?;
        if let Some(Some(agent)) = &patch.side_chat_agent {
            profile::check_side_chat_agent(agent)?;
        }
        row.updated_at = self.clock.now_ms();
        let onboarding = patch.onboarded == Some(true);
        if patch.name.is_some() || patch.tone.is_some() || onboarding || keep_in_mind.is_some() {
            let text = match keep_in_mind {
                Some(text) => text.to_owned(),
                None => files::read_keep_in_mind(&self.home).await?,
            };
            files::write(&self.home, &row.name, row.tone, &text)?;
        }
        if let Some(text) = keep_in_mind {
            files::write_keep_in_mind(&self.home, text)?;
        }
        if let Some(agent) = &patch.side_chat_agent {
            files::write_side_chat_agent(&self.home, agent.as_ref())?;
        }
        if (patch.name.is_some() || onboarding)
            && let Some(summary) = self.home_summary(app, &row).await?
        {
            self.align(app, &summary, &row.name).await?;
        }
        self.save(app, &row).await?;
        self.profile_of(&row).await
    }

    pub(crate) async fn profile(&self, app: AppId) -> Result<MinibotProfile, MinibotError> {
        self.profile_of(&self.row(app).await?).await
    }

    async fn profile_of(&self, row: &Row) -> Result<MinibotProfile, MinibotError> {
        let home = match (&row.home_session_id, &row.home_project_id) {
            (Some(session_id), Some(project_id)) => {
                Some(self.home_of(session_id.clone(), project_id.clone()).await?)
            }
            _ => None,
        };
        Ok(row.profile(
            home,
            files::read_keep_in_mind(&self.home).await?,
            files::read_side_chat_agent(&self.home).await?,
        ))
    }

    async fn row(&self, app: AppId) -> Result<Row, MinibotError> {
        self.store
            .read(move |conn| Ok(profile::read(conn, app)))
            .await?
    }

    async fn save(&self, app: AppId, row: &Row) -> Result<(), MinibotError> {
        let row = row.clone();
        self.store
            .write_job(move |tx| profile::write(tx, app, &row))
            .await??;
        self.changes.send_modify(|revision| *revision += 1);
        Ok(())
    }

    async fn home_summary(
        &self,
        app: AppId,
        row: &Row,
    ) -> Result<Option<HostSessionSummary>, MinibotError> {
        let Some(id) = &row.home_session_id else {
            return Ok(None);
        };
        Ok(read::summary(self.sessions.store(), app, &SessionId(id.clone())).await?)
    }

    async fn align(
        &self,
        app: AppId,
        summary: &HostSessionSummary,
        name: &str,
    ) -> Result<(), MinibotError> {
        let patch = SessionPatch {
            archived: summary.archived.then_some(false),
            title: (summary.title != name).then(|| name.to_owned()),
            ..SessionPatch::default()
        };
        if patch != SessionPatch::default() {
            self.sessions
                .update_session(app, &SessionId(summary.id.clone()), patch)
                .await?;
        }
        Ok(())
    }

    fn cwd(&self) -> String {
        self.home.to_string_lossy().into_owned()
    }

    async fn home_of(
        &self,
        session_id: String,
        project_id: String,
    ) -> Result<MinibotHome, MinibotError> {
        let cwd = self.sessions.project(&project_id).await?.cwd;
        Ok(MinibotHome {
            session_id,
            project_id,
            cwd,
        })
    }
}
