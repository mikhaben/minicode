use minicode_kernel::LogCause;
use std::io;
use std::path::PathBuf;

use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::process::command::CommandError;
use minicode_platform::process::git::GitError;
use minicode_platform::process::git::timed_out;

#[derive(Debug, thiserror::Error)]
pub enum GitServiceError {
    #[error(transparent)]
    Command(#[from] CommandError),
    #[error("{0}")]
    Failed(String),
    #[error("{op} {}: {source}", path.display())]
    Io {
        op: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{message}")]
    Refused {
        reason: &'static str,
        message: String,
    },
    #[error("{message}")]
    NotFound {
        reason: &'static str,
        message: String,
    },
    #[error("{message}")]
    Conflict {
        reason: &'static str,
        message: String,
    },
    #[error(transparent)]
    Backend(#[from] BackendError),
    #[error("GitHub CLI (`gh`) is not installed.")]
    GhMissing,
    #[error("{error}; undoing it failed too: {cleanup}")]
    Incomplete {
        error: Box<GitServiceError>,
        cleanup: Box<GitServiceError>,
    },
    #[error("{sentence} {limit}")]
    Limit {
        limit: LimitExceeded,
        sentence: String,
    },
    #[error("{message}")]
    PathTooLong {
        message: String,
        exceeded: Option<LimitExceeded>,
    },
}

impl LogCause for GitServiceError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            GitServiceError::Command(error) => error.cause(),
            GitServiceError::Io { source, .. } => source.cause(),
            GitServiceError::Refused { reason, .. }
            | GitServiceError::NotFound { reason, .. }
            | GitServiceError::Conflict { reason, .. } => format!("git.{reason}").into(),
            GitServiceError::Backend(error) => error.cause(),
            GitServiceError::Incomplete { error, .. } => error.cause(),
            GitServiceError::Limit { limit, .. } => limit.cause(),
            other => minicode_kernel::cause::variant("git", other),
        }
    }
}

impl GitServiceError {
    pub(crate) fn io(op: &'static str, path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            op,
            path: path.into(),
            source,
        }
    }

    pub(crate) fn refused(reason: &'static str, message: impl Into<String>) -> Self {
        Self::Refused {
            reason,
            message: message.into(),
        }
    }

    pub(crate) fn not_found(reason: &'static str, message: impl Into<String>) -> Self {
        Self::NotFound {
            reason,
            message: message.into(),
        }
    }

    pub(crate) fn conflict(reason: &'static str, message: impl Into<String>) -> Self {
        Self::Conflict {
            reason,
            message: message.into(),
        }
    }
}

impl From<GitError> for GitServiceError {
    fn from(error: GitError) -> Self {
        match error {
            GitError::Command(error) => Self::Command(error),
            GitError::Truncated(limit) => Self::Limit {
                limit,
                sentence: "Git output exceeded its limit".to_owned(),
            },
            GitError::Failed(message) => Self::Failed(message),
        }
    }
}

impl From<GitServiceError> for BackendError {
    fn from(error: GitServiceError) -> Self {
        match error {
            GitServiceError::Command(CommandError::Cancelled) => {
                Self::new(ErrorCode::Cancelled, "command cancelled")
            }
            GitServiceError::Command(CommandError::Missing(error)) => {
                Self::new(ErrorCode::Unavailable, error.to_string())
            }
            GitServiceError::Command(CommandError::Limit(limit)) => {
                Self::limit(limit, "command output exceeded its limit")
            }
            GitServiceError::Command(CommandError::Refused(error)) => error,
            GitServiceError::Command(error) if timed_out(&error) => {
                Self::new(ErrorCode::Timeout, error.to_string())
            }
            GitServiceError::Io { ref source, .. } => {
                let code = match source.kind() {
                    io::ErrorKind::NotFound => ErrorCode::NotFound,
                    io::ErrorKind::PermissionDenied => ErrorCode::Forbidden,
                    io::ErrorKind::AlreadyExists => ErrorCode::Conflict,
                    _ => ErrorCode::Internal,
                };
                Self::new(code, error.to_string())
            }
            GitServiceError::Refused { reason, message } => {
                Self::new(ErrorCode::BadRequest, message).with_reason(reason)
            }
            GitServiceError::NotFound { reason, message } => {
                Self::new(ErrorCode::NotFound, message).with_reason(reason)
            }
            GitServiceError::Conflict { reason, message } => {
                Self::new(ErrorCode::Conflict, message).with_reason(reason)
            }
            GitServiceError::Backend(error) => error,
            GitServiceError::GhMissing => {
                Self::new(ErrorCode::Unavailable, error.to_string()).with_reason("gh_not_installed")
            }
            GitServiceError::Limit { limit, sentence } => Self::limit(limit, &sentence),
            GitServiceError::PathTooLong { message, exceeded } => match exceeded {
                Some(exceeded) => Self::limit(exceeded, &message),
                None => Self::new(ErrorCode::LimitExceeded, message),
            }
            .with_reason("worktree_path_too_long"),
            GitServiceError::Incomplete {
                error: first,
                cleanup,
            } => {
                let message = format!("{first}; undoing it failed too: {cleanup}");
                let mut wire = Self::from(*first);
                wire.message = message;
                wire.uncertain()
            }
            other => Self::new(ErrorCode::Internal, other.to_string()),
        }
    }
}
