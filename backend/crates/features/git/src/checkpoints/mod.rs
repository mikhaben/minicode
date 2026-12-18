mod receipt;
pub mod service;
pub(crate) mod store;
#[cfg(test)]
mod tests;

use minicode_kernel::LogCause;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use self::service::CheckpointService;
use crate::error::GitServiceError;
use minicode_kernel::LimitExceeded;
use minicode_kernel::SessionId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::Store;
use minicode_protocol::AppId;
use minicode_protocol::checkpoints::{
    CheckpointStatus, CheckpointsFileDiff, CheckpointsKeep, CheckpointsStatus, CheckpointsUndo,
};
use minicode_runtime::{CallContext, Module, ModuleId, Registrar};
use minicode_sessions::api::read;

#[derive(Debug, thiserror::Error)]
pub enum CheckpointError {
    #[error("Invalid session id")]
    InvalidSession,
    #[error("Invalid path")]
    InvalidPath,
    #[error("{0}")]
    InvalidCwd(String),
    #[error("{message}")]
    Refused {
        reason: &'static str,
        message: String,
    },
    #[error("{0}")]
    Corrupt(String),
    #[error("cannot {op} {}: {source}", path.display())]
    Io {
        op: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("A checkpoint tracks too many files: {0}")]
    Limit(LimitExceeded),
    #[error("git {command} ran past the checkpoint ceiling checkpoint_git_ms={}", service::GIT_CEILING.as_millis())]
    GitTimeout { command: String },
    #[error("{0}")]
    Git(String),
    #[error(transparent)]
    Service(#[from] GitServiceError),
    #[error("the checkpoint operation stopped: {0}")]
    Stopped(String),
}

impl LogCause for CheckpointError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            CheckpointError::Refused { reason, .. } => format!("checkpoint.{reason}").into(),
            CheckpointError::Io { source, .. } => source.cause(),
            CheckpointError::Limit(limit) => limit.cause(),
            CheckpointError::Service(error) => error.cause(),
            other => minicode_kernel::cause::variant("checkpoint", other),
        }
    }
}

impl From<CheckpointError> for BackendError {
    fn from(error: CheckpointError) -> Self {
        match error {
            CheckpointError::InvalidSession => Self::new(ErrorCode::BadRequest, error.to_string())
                .with_reason("invalid_session_id"),
            CheckpointError::InvalidPath => {
                Self::new(ErrorCode::BadRequest, error.to_string()).with_reason("invalid_path")
            }
            CheckpointError::InvalidCwd(message) => {
                Self::new(ErrorCode::BadRequest, message).with_reason("invalid_cwd")
            }
            CheckpointError::Refused { reason, message } => {
                Self::new(ErrorCode::Conflict, message).with_reason(reason)
            }
            CheckpointError::Corrupt(message) => {
                Self::new(ErrorCode::Internal, message).with_reason("checkpoint_corrupt")
            }
            CheckpointError::Limit(limit) => {
                Self::limit(limit, "A checkpoint tracks too many files:")
            }
            CheckpointError::GitTimeout { .. } => Self::new(ErrorCode::Timeout, error.to_string()),
            CheckpointError::Service(error) => Self::from(error),
            CheckpointError::Io { .. } | CheckpointError::Git(_) | CheckpointError::Stopped(_) => {
                Self::new(ErrorCode::Internal, error.to_string())
            }
        }
    }
}

pub struct CheckpointsModule {
    service: CheckpointService,
    sessions: Store,
}

impl CheckpointsModule {
    pub fn new(service: CheckpointService, sessions: Store) -> Arc<CheckpointsModule> {
        Arc::new(CheckpointsModule { service, sessions })
    }

    async fn foreign(
        &self,
        ctx: &CallContext,
        app: Option<&AppId>,
        session_id: &str,
    ) -> Result<bool, BackendError> {
        let owner = ctx.owner(app)?;
        let session = SessionId(session_id.to_owned());
        let app = read::app(&self.sessions, &session).await?;
        Ok(app.is_some_and(|app| app != owner))
    }
}

impl Module for CheckpointsModule {
    const ID: ModuleId = "checkpoints";

    fn api(api: &mut Registrar<Self>) {
        api.method::<CheckpointsStatus, _, _>(|m, ctx, params| async move {
            if m.foreign(&ctx, params.app.as_ref(), &params.session_id)
                .await?
            {
                return Ok(CheckpointStatus::default());
            }
            Ok(m.service.status(&params.session_id, &params.cwd).await?)
        });
        api.method::<CheckpointsFileDiff, _, _>(|m, ctx, params| async move {
            if m.foreign(&ctx, params.app.as_ref(), &params.session_id)
                .await?
            {
                return Err(service::no_checkpoint().into());
            }
            let diff = m
                .service
                .file_diff(&params.session_id, &params.cwd, &params.relative)
                .await?;
            Ok(diff)
        });
        api.method::<CheckpointsKeep, _, _>(|m, ctx, params| async move {
            if m.foreign(&ctx, params.app.as_ref(), &params.session_id)
                .await?
            {
                return Ok(CheckpointStatus::default());
            }
            let relative = params.relative.as_deref();
            let expected = params.expected_revision.as_deref();
            Ok(m.service
                .keep(&params.session_id, &params.cwd, relative, expected)
                .await?)
        });
        api.method::<CheckpointsUndo, _, _>(|m, ctx, params| async move {
            if m.foreign(&ctx, params.app.as_ref(), &params.session_id)
                .await?
            {
                return Ok(CheckpointStatus::default());
            }
            let relative = params.relative.as_deref();
            let expected = params.expected_revision.as_deref();
            Ok(m.service
                .undo(&params.session_id, &params.cwd, relative, expected)
                .await?)
        });
    }
}
