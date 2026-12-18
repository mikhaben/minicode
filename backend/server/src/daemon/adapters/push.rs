use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use futures::FutureExt;
use futures::future::BoxFuture;
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

use crate::auth::DeviceStore;
use minicode_kernel::SessionId;
use minicode_kernel::error::BackendError;
use minicode_notifications::producers::pending_keys;
use minicode_notifications::service::{InsertedNotification, NotificationSink};
use minicode_protocol::AppId;
use minicode_protocol::notifications::{Notification, NotificationKind};
use minicode_protocol::sessions::{HostSessionSummary, SessionAttention, SessionStatus, TurnState};
use minicode_push::{ChangeFeed, DeviceDirectory, PushEvent, PushService, RowFreshness};
use minicode_sessions::api::{SessionEvent, SessionsApi};

pub(crate) struct PushSink(pub PushService);

impl NotificationSink for PushSink {
    fn inserted(&self, event: InsertedNotification) {
        self.0.enqueue(PushEvent {
            row: event.row,
            app: event.app,
            failed: event.failed,
            background_running: event.background_running,
            alert_text: event.alert_text,
        });
    }
}

pub(crate) struct PairedDevices(pub Arc<DeviceStore>);

#[async_trait]
impl DeviceDirectory for PairedDevices {
    async fn name(&self, device_id: &str) -> Result<Option<String>, BackendError> {
        let devices = self.0.list().await?;
        Ok(devices
            .into_iter()
            .find(|device| device.device_id == device_id)
            .map(|device| device.name))
    }
}

pub(crate) struct SessionRows(pub SessionsApi);

#[async_trait]
impl RowFreshness for SessionRows {
    async fn current(&self, row: &Notification) -> Result<bool, BackendError> {
        let Some(session) = &row.session_id else {
            return Ok(true);
        };
        let Some(host) = self.0.session_any_app(&SessionId(session.clone())).await? else {
            return Ok(false);
        };
        Ok(match row.kind {
            NotificationKind::Finished => host.status != SessionStatus::Running,
            NotificationKind::Approval | NotificationKind::Question => {
                pending_keys(&host).contains(&row.id)
            }
            _ => true,
        })
    }
}

pub(crate) struct SessionChanges(pub SessionsApi);

#[derive(PartialEq, Eq)]
struct WidgetFace {
    status: SessionStatus,
    attention: Option<SessionAttention>,
    archived: bool,
    title: String,
    turn: Option<(String, TurnState)>,
    seen_at: Option<i64>,
    background: bool,
}

impl WidgetFace {
    fn of(summary: &HostSessionSummary) -> WidgetFace {
        WidgetFace {
            status: summary.status,
            attention: summary.attention.clone(),
            archived: summary.archived,
            title: summary.title.clone(),
            turn: summary
                .latest_turn
                .as_ref()
                .map(|turn| (turn.run_id.clone(), turn.state)),
            seen_at: summary.seen_at,
            background: summary.background_tasks.is_some(),
        }
    }
}

impl ChangeFeed for SessionChanges {
    fn follow<'a>(
        &'a self,
        changed: &'a (dyn Fn(AppId) + Send + Sync),
        stop: CancellationToken,
    ) -> BoxFuture<'a, ()> {
        async move {
            let mut events = self.0.events();
            let mut faces: HashMap<String, WidgetFace> = HashMap::new();
            loop {
                let event = tokio::select! {
                    () = stop.cancelled() => return,
                    event = events.recv() => event,
                };
                match event {
                    Ok(SessionEvent::Changed {
                        session_id, app, ..
                    }) if app == AppId::MINICODE => {
                        let face = match self.0.summary_any_app(&session_id).await {
                            Ok(summary) => summary.as_ref().map(WidgetFace::of),
                            Err(_) => {
                                changed(app);
                                continue;
                            }
                        };
                        let id = session_id.0;
                        let before = match face {
                            Some(face) => faces.insert(id.clone(), face),
                            None => faces.remove(&id),
                        };
                        if before.as_ref() != faces.get(&id) {
                            changed(app);
                        }
                    }
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => changed(AppId::MINICODE),
                    Err(RecvError::Closed) => return,
                }
            }
        }
        .boxed()
    }
}
