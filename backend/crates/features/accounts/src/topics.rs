use async_trait::async_trait;
use minicode_kernel::LogCause;
use serde_json::Value;
use tokio::sync::{broadcast, watch};

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::EndReason;
use minicode_protocol::accounts::{AccountsTopic, AccountsTopicParams};
use minicode_runtime::{
    CallContext, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params,
};

use super::manager::ManagerStatus;
use super::operations::AccountOperations;
use super::{AccountEvents, AccountsChanged, Provider};

pub(crate) struct AccountsTopicHandler {
    pub ops: AccountOperations,
    pub events: AccountEvents,
}

#[async_trait]
impl TopicHandler for AccountsTopicHandler {
    async fn open(
        &self,
        _ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let AccountsTopicParams { provider } = topic_params::<AccountsTopic>(params)?;
        let provider = Provider::from_wire(provider)
            .ok_or_else(|| BackendError::new(ErrorCode::NotFound, "unknown account provider"))?;
        let events = self.events.subscribe();
        let views = self.ops.rotation_views().subscribe();
        let mut manager = self.ops.manager().subscribe();
        manager.borrow_and_update();
        let mut stream = AccountsStream {
            ops: self.ops.clone(),
            provider,
            events,
            views,
            manager,
            revision: 0,
        };
        let first = stream.item().await?;
        Ok((first, Box::new(stream)))
    }
}

struct AccountsStream {
    ops: AccountOperations,
    provider: Provider,
    events: broadcast::Receiver<AccountsChanged>,
    views: broadcast::Receiver<Provider>,
    manager: watch::Receiver<ManagerStatus>,
    revision: u64,
}

impl AccountsStream {
    async fn item(&mut self) -> Result<TopicItem, BackendError> {
        let snapshot = self.ops.snapshot(self.provider).await?;
        let data = serde_json::to_value(snapshot).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot encode the accounts snapshot: {error}"),
            )
        })?;
        self.revision += 1;
        Ok(TopicItem {
            data: data.into(),
            cursor: self.revision.to_string(),
        })
    }

    async fn changed(&mut self) -> bool {
        let wanted = self.provider.harness();
        loop {
            tokio::select! {
                event = self.events.recv() => match event {
                    Ok(AccountsChanged { provider }) if provider == wanted => break,
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => break,
                    Err(broadcast::error::RecvError::Closed) => return false,
                },
                view = self.views.recv() => match view {
                    Ok(provider) if provider == self.provider => break,
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => break,
                    Err(broadcast::error::RecvError::Closed) => return false,
                },
                changed = self.manager.changed() => match changed {
                    Ok(()) => {
                        self.manager.borrow_and_update();
                        break;
                    }
                    Err(_) => return false,
                },
            }
        }
        while matches!(
            self.views.try_recv(),
            Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_))
        ) {}
        loop {
            match self.events.try_recv() {
                Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => {}
                Err(_) => return true,
            }
        }
    }
}

#[async_trait]
impl TopicStream for AccountsStream {
    async fn next(&mut self) -> Option<TopicStep> {
        if !self.changed().await {
            return None;
        }
        Some(match self.item().await {
            Ok(item) => TopicStep::Event(item),
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "accounts.topic",
                    subsystem = "accounts",
                    outcome = "error",
                    provider = self.provider.as_str(),
                    "the accounts snapshot failed, so its subscription ends: {error}"
                );
                TopicStep::End {
                    reason: EndReason::Failed,
                    resume_cursor: None,
                }
            }
        })
    }
}
