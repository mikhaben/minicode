use minicode_kernel::LogCause;
use std::io;
use std::path::PathBuf;

use minicode_harness::api::accounts::SlotError;
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::StoreError;

use super::Provider;

#[derive(Debug, thiserror::Error)]
pub enum AccountsError {
    #[error("{} is unreadable", path.display())]
    Unreadable { path: PathBuf },
    #[error("{what} is unreadable")]
    BadCredential { what: &'static str },
    #[error("{} is not private to this user: {detail}", path.display())]
    NotPrivate { path: PathBuf, detail: String },
    #[error("cannot {action} {}: {source}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    #[error("account store: {0}")]
    Store(#[from] StoreError),
    #[error("Unknown {} place {id}", provider.as_str())]
    UnknownPlace { provider: Provider, id: String },
    #[error("Unknown account id: {id}")]
    UnknownAccount { id: String },
    #[error("{}", managed_elsewhere(namespace.as_deref(), *pid))]
    ManagedElsewhere {
        namespace: Option<String>,
        pid: Option<u32>,
    },
    #[error("this daemon is still preparing to manage credentials; try again in a moment")]
    ManagerInitializing,
    #[error(
        "no daemon manages provider credentials right now; a dev daemon needs \
         accounts.manageCredentials on, and host.log says why the credential lock wasn't taken"
    )]
    Unmanaged,
    #[error("the account operation journal row {op_id} is malformed: {detail}")]
    MalformedJournal { op_id: String, detail: String },
    #[error("cannot encode {what}")]
    Encode { what: String },
    #[error("{} is outside {boundary}: {detail}", path.display())]
    Escapes {
        path: PathBuf,
        boundary: &'static str,
        detail: String,
    },
    #[error(transparent)]
    Slot(SlotError),
    #[error("{detail} ({})", path.display())]
    UnusableLogin { path: PathBuf, detail: &'static str },
    #[error("the harness changed its login in {} while it was being written", path.display())]
    SlotChanged { path: PathBuf },
    #[error("pi is holding {}; try again in a moment: {limit}", lock.display())]
    PiLockBusy { lock: PathBuf, limit: LimitExceeded },
    #[error("{message}")]
    Refused {
        code: Refusal,
        reason: &'static str,
        message: String,
    },
    #[error("{message}")]
    BadInput { message: String },
    #[error("{message}")]
    PlaceUnreadable { message: String },
    #[error("{note}: {source}")]
    Annotated {
        source: Box<AccountsError>,
        note: String,
    },
    #[error("{0}")]
    Backend(#[from] BackendError),
}

impl LogCause for AccountsError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            AccountsError::Io { source, .. } => source.cause(),
            AccountsError::Store(error) => error.cause(),
            AccountsError::PiLockBusy { limit, .. } => limit.cause(),
            AccountsError::Refused { reason, .. } => format!("accounts.Refused.{reason}").into(),
            other => minicode_kernel::cause::variant("accounts", other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Busy,
    Conflict,
}

fn managed_elsewhere(namespace: Option<&str>, pid: Option<u32>) -> String {
    let holder = match (namespace, pid) {
        (Some(namespace), Some(pid)) => format!("the {namespace} daemon (pid {pid})"),
        (Some(namespace), None) => format!("the {namespace} daemon"),
        (None, Some(pid)) => format!("another daemon (pid {pid})"),
        (None, None) => "another daemon".to_owned(),
    };
    format!("provider credentials are managed by {holder}")
}

impl AccountsError {
    pub(crate) fn io(action: &'static str, path: impl Into<PathBuf>, source: io::Error) -> Self {
        AccountsError::Io {
            action,
            path: path.into(),
            source,
        }
    }

    fn code(&self) -> (ErrorCode, Option<&'static str>) {
        match self {
            AccountsError::Unreadable { .. } | AccountsError::BadCredential { .. } => {
                (ErrorCode::Unavailable, Some("credential_unreadable"))
            }
            AccountsError::Slot(error) => error.code(),
            AccountsError::UnusableLogin { .. } => (ErrorCode::Conflict, Some("unusable_login")),
            AccountsError::SlotChanged { .. } => (ErrorCode::Conflict, Some("slot_changed")),
            AccountsError::PiLockBusy { .. } => (ErrorCode::LimitExceeded, None),
            AccountsError::Refused { code, reason, .. } => match code {
                Refusal::Busy => (ErrorCode::Busy, Some(*reason)),
                Refusal::Conflict => (ErrorCode::Conflict, Some(*reason)),
            },
            AccountsError::BadInput { .. } => (ErrorCode::BadRequest, None),
            AccountsError::PlaceUnreadable { .. } => {
                (ErrorCode::Unavailable, Some("place_unreadable"))
            }
            AccountsError::Annotated { source, .. } => source.code(),
            AccountsError::Backend(error) => (error.code, None),
            AccountsError::NotPrivate { .. } => {
                (ErrorCode::Unavailable, Some("credential_not_private"))
            }
            AccountsError::UnknownPlace { .. } => (ErrorCode::NotFound, Some("unknown_place")),
            AccountsError::UnknownAccount { .. } => (ErrorCode::NotFound, Some("unknown_account")),
            AccountsError::ManagedElsewhere { .. } => {
                (ErrorCode::Conflict, Some("credentials_managed_elsewhere"))
            }
            AccountsError::ManagerInitializing => {
                (ErrorCode::Unavailable, Some("credentials_initializing"))
            }
            AccountsError::Unmanaged => (ErrorCode::Conflict, Some("credentials_unmanaged")),
            AccountsError::Io { .. }
            | AccountsError::Store(_)
            | AccountsError::MalformedJournal { .. }
            | AccountsError::Encode { .. }
            | AccountsError::Escapes { .. } => (ErrorCode::Internal, None),
        }
    }
}

impl From<SlotError> for AccountsError {
    fn from(error: SlotError) -> AccountsError {
        match error {
            SlotError::Unreadable { path } => AccountsError::Unreadable { path },
            SlotError::BadCredential { what } => AccountsError::BadCredential { what },
            SlotError::Io {
                action,
                path,
                source,
            } => AccountsError::Io {
                action,
                path,
                source,
            },
            SlotError::Escapes {
                path,
                boundary,
                detail,
            } => AccountsError::Escapes {
                path,
                boundary,
                detail,
            },
            SlotError::UnusableLogin { path, detail } => {
                AccountsError::UnusableLogin { path, detail }
            }
            SlotError::SlotChanged { path } => AccountsError::SlotChanged { path },
            SlotError::PiLockBusy { lock, limit } => AccountsError::PiLockBusy { lock, limit },
            error @ (SlotError::KeychainUnreadable { .. }
            | SlotError::Keychain { .. }
            | SlotError::KeychainUnavailable { .. }
            | SlotError::FileBusy { .. }
            | SlotError::ReadLimit { .. }) => AccountsError::Slot(error),
        }
    }
}

impl From<AccountsError> for BackendError {
    fn from(error: AccountsError) -> BackendError {
        if let AccountsError::Backend(error) = error {
            return error;
        }
        if let AccountsError::Slot(
            error @ (SlotError::FileBusy { .. } | SlotError::ReadLimit { .. }),
        ) = error
        {
            return error.into();
        }
        if let AccountsError::PiLockBusy { lock, limit } = &error {
            let sentence = format!("pi is holding {}; try again in a moment:", lock.display());
            return BackendError::limit(*limit, &sentence).retryable();
        }
        let (code, reason) = error.code();
        let retry = matches!(
            error,
            AccountsError::ManagerInitializing | AccountsError::SlotChanged { .. }
        );
        let mut wire = BackendError::new(code, error.to_string());
        if let Some(reason) = reason {
            wire = wire.with_reason(reason);
        }
        if retry {
            wire = wire.retryable();
        }
        wire
    }
}
