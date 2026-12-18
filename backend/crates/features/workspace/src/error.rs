use std::io;
use std::path::PathBuf;

use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::process::command::CommandError;
use minicode_platform::process::git::timed_out;

#[derive(Debug, thiserror::Error)]
pub enum FilesError {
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
    #[error(
        "A file or folder {name} already exists at this location. Please choose a different name."
    )]
    Exists { name: String },
    #[error("File changed on the host; reload before saving")]
    FileChanged,
    #[error("{error}; undoing it failed too: {cleanup}")]
    Incomplete {
        error: Box<FilesError>,
        cleanup: Box<FilesError>,
    },
    #[error("{op} {}: {source}", path.display())]
    NoReplaceUnsupported {
        op: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{sentence} {limit}")]
    Limit {
        limit: LimitExceeded,
        sentence: String,
    },
}

impl FilesError {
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
}

impl From<FilesError> for BackendError {
    fn from(error: FilesError) -> Self {
        match error {
            FilesError::Command(CommandError::Cancelled) => {
                Self::new(ErrorCode::Cancelled, "command cancelled")
            }
            FilesError::Command(CommandError::Missing(error)) => {
                Self::new(ErrorCode::Unavailable, error.to_string())
            }
            FilesError::Command(CommandError::Limit(limit)) => {
                Self::limit(limit, "command output exceeded its limit")
            }
            FilesError::Command(CommandError::Refused(error)) => error,
            FilesError::Command(error) if timed_out(&error) => {
                Self::new(ErrorCode::Timeout, error.to_string())
            }
            FilesError::Io { ref source, .. } => {
                let code = match source.kind() {
                    io::ErrorKind::NotFound => ErrorCode::NotFound,
                    io::ErrorKind::PermissionDenied => ErrorCode::Forbidden,
                    io::ErrorKind::AlreadyExists => ErrorCode::Conflict,
                    _ => ErrorCode::Internal,
                };
                Self::new(code, error.to_string())
            }
            FilesError::Refused { reason, message } => {
                Self::new(ErrorCode::BadRequest, message).with_reason(reason)
            }
            FilesError::Exists { .. } => {
                Self::new(ErrorCode::Conflict, error.to_string()).with_reason("path_exists")
            }
            FilesError::FileChanged => {
                Self::new(ErrorCode::Conflict, error.to_string()).with_reason("file_changed")
            }
            FilesError::Limit { limit, sentence } => Self::limit(limit, &sentence),
            FilesError::NoReplaceUnsupported { .. } => {
                Self::new(ErrorCode::Unsupported, error.to_string())
                    .with_reason("no_replace_unsupported")
            }
            FilesError::Incomplete {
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
