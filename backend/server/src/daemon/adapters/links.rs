use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::{Value, json};

use minicode_automations::remote::{REMOTE_PROTOCOL, RemoteHost, RemoteHosts, SESSION_NOT_FOUND};
use minicode_client::{CallError, RawRequest, RawStep, RawSubscribe};
use minicode_kernel::CommandId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::backend::{BackendStatus, BackendStatusTopic, MachineStorage};
use minicode_protocol::sessions::{HostSession, SessionSync, SessionTopic};
use minicode_protocol::{AppId, ENVIRONMENT_OFFLINE, EndReason, Topic};
use minicode_remote::gateway::call_failure;
use minicode_remote::setup::{ConnectedLink, RemoteService};

const SESSION_READ_ENDED: &str = "session_read_ended";

pub(crate) struct MachineLinks(pub(crate) RemoteService);

impl RemoteHosts for MachineLinks {
    fn open<'a>(
        &'a self,
        environment_id: &'a str,
        app: AppId,
    ) -> BoxFuture<'a, Result<Arc<dyn RemoteHost>, BackendError>> {
        async move {
            let link = self.0.link_of(environment_id).await?;
            Ok(Arc::new(Machine(link, app)) as Arc<dyn RemoteHost>)
        }
        .boxed()
    }
}

struct Machine(ConnectedLink, AppId);

impl RemoteHost for Machine {
    fn name(&self) -> &str {
        &self.0.name
    }

    fn capabilities(&self) -> &[String] {
        &self.0.client.welcome().capabilities
    }

    fn methods(&self) -> &[String] {
        &self.0.client.welcome().methods
    }

    fn topics(&self) -> &[String] {
        &self.0.client.welcome().topics
    }

    fn call<'a>(
        &'a self,
        method: &'a str,
        mut params: Value,
        command_id: Option<CommandId>,
    ) -> BoxFuture<'a, Result<Value, BackendError>> {
        async move {
            if let Some(fields) = params.as_object_mut() {
                fields.insert("app".to_owned(), json!(self.1));
            }
            self.0
                .client
                .request(RawRequest {
                    method: method.to_owned(),
                    params,
                    command_id,
                    env: None,
                })
                .await
                .map_err(|error| self.failed(&format!("answered {method}"), error))
        }
        .boxed()
    }

    fn session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<HostSession, BackendError>> {
        async move {
            let what = format!("sent conversation {session_id}");
            let mut subscription = self
                .0
                .client
                .subscribe_raw(RawSubscribe {
                    topic: SessionTopic::NAME.to_owned(),
                    params: json!({ "sessionId": session_id, "app": self.1 }),
                    cursor: None,
                    env: None,
                })
                .await
                .map_err(|error| self.failed(&what, error))?;
            let unreadable = |why: String| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!(
                        "{} sent conversation {session_id} as something this daemon can't \
                         read: {why}",
                        self.0.name
                    ),
                )
                .with_reason(REMOTE_PROTOCOL)
            };
            match subscription.next().await {
                None => Err(self.offline(&what, false)),
                Some(RawStep::Error { error }) => Err(self.failed(&what, error)),
                Some(RawStep::Snapshot { data, .. }) => {
                    match serde_json::from_value::<SessionSync>(data) {
                        Ok(SessionSync::Snapshot { value, .. }) => Ok(value),
                        Ok(
                            SessionSync::Unchanged { .. }
                            | SessionSync::Delta { .. }
                            | SessionSync::Unknown,
                        ) => Err(unreadable(
                            "its first item was not a full snapshot".to_owned(),
                        )),
                        Err(error) => Err(unreadable(error.to_string())),
                    }
                }
                Some(RawStep::Event { .. }) => {
                    Err(unreadable("its first item was an event".to_owned()))
                }
                Some(RawStep::Bytes { .. } | RawStep::Replay { .. }) => {
                    Err(unreadable("its first item was terminal output".to_owned()))
                }
                Some(RawStep::End { reason, .. }) => Err(self.ended(session_id, reason)),
            }
        }
        .boxed()
    }

    fn storage(&self) -> BoxFuture<'_, Result<Option<MachineStorage>, BackendError>> {
        self.read_storage().boxed()
    }
}

impl Machine {
    async fn read_storage(&self) -> Result<Option<MachineStorage>, BackendError> {
        let what = "sent its status";
        let mut subscription = self
            .0
            .client
            .subscribe_raw(RawSubscribe {
                topic: BackendStatusTopic::NAME.to_owned(),
                params: json!({}),
                cursor: None,
                env: None,
            })
            .await
            .map_err(|error| self.failed(what, error))?;
        let unreadable = |why: String| {
            BackendError::new(
                ErrorCode::Internal,
                format!(
                    "{} sent its status as something this daemon can't read: {why}",
                    self.0.name
                ),
            )
            .with_reason(REMOTE_PROTOCOL)
        };
        match subscription.next().await {
            Some(RawStep::Snapshot { data, .. }) => serde_json::from_value::<BackendStatus>(data)
                .map(|status| status.storage)
                .map_err(|error| unreadable(error.to_string())),
            Some(RawStep::Error { error }) => Err(self.failed(what, error)),
            None | Some(RawStep::End { .. }) => Err(self.offline(what, false)),
            Some(RawStep::Event { .. } | RawStep::Bytes { .. } | RawStep::Replay { .. }) => {
                Err(unreadable("its first item was not a snapshot".to_owned()))
            }
        }
    }

    fn offline(&self, what: &str, uncertain: bool) -> BackendError {
        let error = BackendError::new(
            ErrorCode::Unavailable,
            format!("{} went offline before it {what}", self.0.name),
        )
        .with_reason(ENVIRONMENT_OFFLINE);
        if uncertain { error.uncertain() } else { error }
    }

    fn failed(&self, what: &str, error: CallError) -> BackendError {
        call_failure(
            error,
            &self.0.name,
            what,
            &format!("{what} as something"),
            Some(REMOTE_PROTOCOL),
        )
    }

    fn ended(&self, session_id: &str, reason: EndReason) -> BackendError {
        let name = &self.0.name;
        match reason {
            EndReason::NotFound => BackendError::new(
                ErrorCode::NotFound,
                format!("{name} has no conversation {session_id}"),
            )
            .with_reason(SESSION_NOT_FOUND),
            EndReason::EnvironmentOffline | EndReason::Shutdown => {
                self.offline(&format!("sent conversation {session_id}"), false)
            }
            EndReason::Forbidden => BackendError::new(
                ErrorCode::Forbidden,
                format!("{name} refused to send conversation {session_id}"),
            )
            .with_reason(SESSION_READ_ENDED),
            EndReason::Unsubscribed
            | EndReason::Overflow
            | EndReason::Gap
            | EndReason::LimitExceeded
            | EndReason::Failed
            | EndReason::Unknown => BackendError::new(
                ErrorCode::Internal,
                format!(
                    "{name} ended the read of conversation {session_id} before its snapshot: \
                     {reason:?}"
                ),
            )
            .with_reason(SESSION_READ_ENDED),
        }
    }
}
