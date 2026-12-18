use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{LimitExceeded, LogCause};
use minicode_platform::store::StoreError;

#[derive(Debug, thiserror::Error)]
pub enum OrganizationError {
    #[error("project {0} is not registered on this machine")]
    ProjectNotFound(String),
    #[error("{0}")]
    InvalidParams(String),
    #[error("{sentence} {limit}")]
    Limit {
        sentence: String,
        limit: LimitExceeded,
    },
    #[error("project {0} has no logo")]
    LogoNotFound(String),
    #[error("a folder needs a name")]
    BlankFolderName,
    #[error("folder {0} does not exist")]
    FolderNotFound(String),
    #[error("folder {0} belongs to another project")]
    FolderInOtherProject(String),
    #[error("expected folder revision {expected}, current revision is {current}")]
    StaleFolderRevision { expected: u64, current: u64 },
    #[error("session {0} belongs to another project")]
    SessionInOtherProject(String),
    #[error("the daemon is stopping")]
    Stopping,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Wire(#[from] BackendError),
}

impl From<rusqlite::Error> for OrganizationError {
    fn from(error: rusqlite::Error) -> OrganizationError {
        OrganizationError::Store(StoreError::Sqlite(error))
    }
}

impl LogCause for OrganizationError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            OrganizationError::Store(error) => error.cause(),
            OrganizationError::Wire(error) => error.cause(),
            OrganizationError::Limit { limit, .. } => limit.cause(),
            other => minicode_kernel::cause::variant("organization", other),
        }
    }
}

impl OrganizationError {
    pub fn code(&self) -> ErrorCode {
        match self {
            OrganizationError::ProjectNotFound(_)
            | OrganizationError::LogoNotFound(_)
            | OrganizationError::FolderNotFound(_) => ErrorCode::NotFound,
            OrganizationError::InvalidParams(_)
            | OrganizationError::BlankFolderName
            | OrganizationError::FolderInOtherProject(_)
            | OrganizationError::SessionInOtherProject(_) => ErrorCode::BadRequest,
            OrganizationError::StaleFolderRevision { .. } => ErrorCode::Conflict,
            OrganizationError::Limit { .. } => ErrorCode::LimitExceeded,
            OrganizationError::Stopping => ErrorCode::Unavailable,
            OrganizationError::Store(_) => ErrorCode::Internal,
            OrganizationError::Wire(error) => error.code,
        }
    }

    fn reason(&self) -> Option<&'static str> {
        Some(match self {
            OrganizationError::ProjectNotFound(_) => "project_not_found",
            OrganizationError::LogoNotFound(_) => "logo_not_found",
            OrganizationError::InvalidParams(_) => "invalid_params",
            OrganizationError::BlankFolderName => "blank_folder_name",
            OrganizationError::FolderNotFound(_) => "folder_not_found",
            OrganizationError::FolderInOtherProject(_) => "folder_in_other_project",
            OrganizationError::StaleFolderRevision { .. } => "stale_folder_revision",
            OrganizationError::SessionInOtherProject(_) => "session_in_other_project",
            OrganizationError::Stopping => "stopping",
            OrganizationError::Limit { .. }
            | OrganizationError::Store(_)
            | OrganizationError::Wire(_) => return None,
        })
    }
}

impl From<OrganizationError> for BackendError {
    fn from(error: OrganizationError) -> BackendError {
        let error = match error {
            OrganizationError::Limit { sentence, limit } => {
                return BackendError::limit(limit, &sentence);
            }
            OrganizationError::Wire(error) => return error,
            error => error,
        };
        let mut wire = BackendError::new(error.code(), error.to_string());
        if let Some(reason) = error.reason() {
            wire = wire.with_reason(reason);
        }
        match error {
            OrganizationError::Stopping => wire.retryable(),
            _ => wire,
        }
    }
}
