use minicode_protocol::accounts::{
    AccountProvider, AccountRotationSetParams, AccountsActivateParams, AccountsAddTokenParams,
    AccountsForgetParams, AccountsMoveParams, AccountsParkParams, AccountsReplaceTokenParams,
    AccountsRevealTokenParams, ResetOutcome,
};

use super::jobs::{Op, Pending, PlaceChange};
use super::requests::ResetIntent;

pub const ACCOUNT_IN_USE: &str = "account_in_use";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandFailure {
    pub message: String,
    pub reason: Option<String>,
    pub uncertain: Option<String>,
}

impl CommandFailure {
    pub fn in_use(&self) -> bool {
        self.reason.as_deref() == Some(ACCOUNT_IN_USE)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AccountCall {
    Activate(AccountsActivateParams),
    Park(AccountsParkParams),
    Move(AccountsMoveParams),
    Forget(AccountsForgetParams),
    AddToken(AccountsAddTokenParams),
    ReplaceToken(AccountsReplaceTokenParams),
    Reveal(AccountsRevealTokenParams),
    Rotation(AccountRotationSetParams),
    ManageCredentials(bool),
    Rename {
        provider: AccountProvider,
        account: String,
        label: String,
    },
    Reset(ResetIntent),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallOutput {
    Done,
    Login(String),
    Token(String),
    Reset(ResetOutcome),
}

impl AccountCall {
    pub fn provider(&self) -> AccountProvider {
        match self {
            Self::Activate(params) => params.provider,
            Self::Park(params) => params.provider,
            Self::Move(params) => params.provider,
            Self::Forget(params) => params.provider,
            Self::AddToken(params) => params.provider,
            Self::ReplaceToken(params) => params.provider,
            Self::Reveal(params) => params.provider,
            Self::Rotation(
                AccountRotationSetParams::Provider { provider, .. }
                | AccountRotationSetParams::Account { provider, .. },
            ) => *provider,
            Self::Rotation(AccountRotationSetParams::Unknown) => AccountProvider::Unknown,
            Self::Rename { provider, .. } => *provider,
            Self::ManageCredentials(_) => AccountProvider::Claude,
            Self::Reset(intent) => intent.provider,
        }
    }

    pub fn op(&self, account: Option<&str>) -> Op {
        let owned = || account.unwrap_or_default().to_owned();
        match self {
            Self::Activate(params) => Op::Place(params.account_id.clone()),
            Self::Park(_) | Self::Move(_) => Op::Place(owned()),
            Self::Forget(params) => Op::Forget(params.account_id.clone()),
            Self::AddToken(_) => Op::Token(None),
            Self::ReplaceToken(params) => Op::Token(Some(params.account_id.clone())),
            Self::Reveal(params) => Op::Reveal(params.account_id.clone()),
            Self::Rotation(AccountRotationSetParams::Account { account_id, .. }) => {
                Op::RotationLogin(account_id.clone())
            }
            Self::Rotation(_) => Op::Rotation,
            Self::ManageCredentials(_) => Op::ManageCredentials,
            Self::Rename { account, .. } => Op::Label(account.clone()),
            Self::Reset(intent) => Op::Reset(intent.account.clone()),
        }
    }

    pub fn shown(&self, change: Option<PlaceChange>) -> Pending {
        let value = match self {
            Self::Rotation(AccountRotationSetParams::Provider { enabled, .. }) => Some(*enabled),
            Self::Rotation(AccountRotationSetParams::Account { included, .. }) => Some(*included),
            Self::ManageCredentials(enabled) => Some(*enabled),
            _ => None,
        };
        let text = match self {
            Self::Rename { label, .. } => Some(label.clone()),
            _ => None,
        };
        Pending {
            value,
            text,
            change,
            live: true,
        }
    }

    pub fn forced(self) -> Self {
        match self {
            Self::Activate(params) => Self::Activate(AccountsActivateParams {
                force: true,
                keep_running: false,
                ..params
            }),
            Self::Park(params) => Self::Park(AccountsParkParams {
                force: true,
                keep_running: false,
                ..params
            }),
            Self::Move(params) => Self::Move(AccountsMoveParams {
                force: true,
                ..params
            }),
            other => other,
        }
    }
}
