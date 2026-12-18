use std::path::PathBuf;

use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::StoreError;
use minicode_protocol::AppId;
use minicode_protocol::minibot::MINIBOT_APP_ONLY;

#[derive(Debug, thiserror::Error)]
pub(crate) enum MinibotError {
    #[error(
        "MiniBot's methods serve the minibot app; this connection acts for {0}. Pair MiniBot with \
         this machine again."
    )]
    WrongApp(AppId),
    #[error("{0}")]
    Invalid(String),
    #[error("{sentence} {limit}")]
    Limit {
        sentence: &'static str,
        limit: LimitExceeded,
    },
    #[error("cannot write MiniBot's {}: {source}", path.display())]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot read MiniBot's {}: {source}", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Wire(#[from] BackendError),
}

impl From<rusqlite::Error> for MinibotError {
    fn from(error: rusqlite::Error) -> MinibotError {
        MinibotError::Store(StoreError::Sqlite(error))
    }
}

impl From<MinibotError> for BackendError {
    fn from(error: MinibotError) -> BackendError {
        match error {
            MinibotError::Wire(error) => error,
            MinibotError::Limit { sentence, limit } => BackendError::limit(limit, sentence),
            MinibotError::WrongApp(_) => BackendError::new(ErrorCode::Forbidden, error.to_string())
                .with_reason(MINIBOT_APP_ONLY),
            MinibotError::Invalid(_) => BackendError::new(ErrorCode::BadRequest, error.to_string())
                .with_reason("invalid_params"),
            MinibotError::Write { .. } | MinibotError::Read { .. } | MinibotError::Store(_) => {
                BackendError::new(ErrorCode::Internal, error.to_string())
            }
        }
    }
}
