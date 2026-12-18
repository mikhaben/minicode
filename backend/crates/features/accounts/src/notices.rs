use minicode_kernel::LogCause;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use super::AccountsChanged;
use minicode_protocol::accounts::{AccountStatus, AccountView};

use super::Provider;
use super::operations::AccountOperations;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountNotice {
    Failed {
        provider: Option<Provider>,
        detail: String,
    },
    NeedsAttention {
        provider: Provider,
        account_id: String,
        status: AccountStatus,
        refreshed_at: Option<i64>,
    },
}

pub type NoticeSink = Arc<dyn Fn(AccountNotice) -> BoxFuture<'static, ()> + Send + Sync>;

pub fn log_notice(notice: &AccountNotice) {
    match notice {
        AccountNotice::Failed { provider, detail } => tracing::error!(
            event = "accounts.failed",
            subsystem = "accounts",
            outcome = "error",
            provider = provider.map(Provider::as_str),
            "an account pass failed: {detail}"
        ),
        AccountNotice::NeedsAttention {
            provider,
            account_id,
            status,
            ..
        } => tracing::warn!(
            event = "accounts.attention",
            subsystem = "accounts",
            provider = provider.as_str(),
            account = %account_id,
            status = ?status,
            "an account needs attention"
        ),
    }
}

pub fn failure_id(detail: &str) -> String {
    let mut folded = String::with_capacity(detail.len());
    let mut in_digits = false;
    for c in detail.chars() {
        if c.is_ascii_digit() {
            if !in_digits {
                folded.push('#');
            }
            in_digits = true;
        } else {
            folded.push(c);
            in_digits = false;
        }
    }
    hex::encode(Sha256::digest(folded))
}

pub fn account_notice_id(
    provider: Provider,
    account_id: &str,
    status: AccountStatus,
    refreshed_at: Option<i64>,
) -> String {
    let key = json!([provider.as_str(), account_id, status, refreshed_at]).to_string();
    hex::encode(Sha256::digest(key))
}

pub struct Notices {
    sink: NoticeSink,
    seen: Mutex<HashSet<String>>,
}

impl Notices {
    pub fn new(sink: NoticeSink) -> Arc<Notices> {
        Arc::new(Notices {
            sink,
            seen: Mutex::default(),
        })
    }

    async fn send(&self, id: String, notice: AccountNotice) {
        let fresh = self
            .seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id);
        if fresh {
            (self.sink)(notice).await;
        }
    }

    pub fn sink(self: &Arc<Self>) -> NoticeSink {
        let notices = self.clone();
        Arc::new(move |notice| {
            let notices = notices.clone();
            let id = match &notice {
                AccountNotice::Failed { detail, .. } => format!("failed:{}", failure_id(detail)),
                AccountNotice::NeedsAttention {
                    provider,
                    account_id,
                    status,
                    refreshed_at,
                } => format!(
                    "account:{}",
                    account_notice_id(*provider, account_id, *status, *refreshed_at)
                ),
            };
            async move { notices.send(id, notice).await }.boxed()
        })
    }

    pub(crate) async fn accounts(&self, provider: Provider, accounts: &[AccountView]) {
        for account in accounts {
            if account.status == AccountStatus::Ok {
                continue;
            }
            let id = account_notice_id(provider, &account.id, account.status, account.refreshed_at);
            self.send(
                format!("account:{id}"),
                AccountNotice::NeedsAttention {
                    provider,
                    account_id: account.id.clone(),
                    status: account.status,
                    refreshed_at: account.refreshed_at,
                },
            )
            .await;
        }
    }

    pub(crate) async fn follow(
        self: Arc<Self>,
        ops: AccountOperations,
        mut events: broadcast::Receiver<AccountsChanged>,
        stop: CancellationToken,
    ) {
        loop {
            let event = tokio::select! {
                () = stop.cancelled() => return,
                event = events.recv() => event,
            };
            let providers: Vec<Provider> = match event {
                Ok(AccountsChanged { provider }) => {
                    match Provider::OAUTH
                        .into_iter()
                        .find(|known| known.harness() == provider)
                    {
                        Some(known) => vec![known],
                        None => continue,
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => Provider::OAUTH.to_vec(),
                Err(broadcast::error::RecvError::Closed) => return,
            };
            for provider in providers {
                match ops.snapshot(provider).await {
                    Ok(snapshot) => self.accounts(provider, &snapshot.accounts).await,
                    Err(error) => tracing::error!(
                        error_kind = %error.cause(),
                        event = "accounts.notice",
                        subsystem = "accounts",
                        outcome = "error",
                        provider = provider.as_str(),
                        "the account notices couldn't read the snapshot: {error}"
                    ),
                }
            }
        }
    }
}
