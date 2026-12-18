use std::hash::{DefaultHasher, Hash, Hasher};
use std::panic;

use async_trait::async_trait;
use rusqlite::{Connection, Transaction};
use serde_json::Value;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use super::error::OrganizationError;
use super::folders::check_project;
use super::{read, write};
use minicode_kernel::LogCause;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::Store;
use minicode_protocol::organization::{PinsTopic, PinsTopicParams, PinsView};
use minicode_protocol::{AppId, EndReason};
use minicode_runtime::{
    CallContext, Events, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params,
};
use minicode_sessions::api::tx;
use minicode_sessions::errors::SessionError;
use minicode_sessions::ports::AutoArchiveKeep;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PinsWake(pub Option<String>);

#[derive(Clone)]
pub(crate) struct Pins {
    store: Store,
    wakes: Events<PinsWake>,
}

impl Pins {
    pub(crate) fn new(store: Store) -> Pins {
        Pins {
            store,
            wakes: Events::new(),
        }
    }

    pub(crate) fn wake(&self, project_id: Option<String>) {
        self.wakes.publish(PinsWake(project_id));
    }

    pub(crate) async fn set(
        &self,
        app: AppId,
        session_id: String,
        pinned: bool,
    ) -> Result<PinsView, OrganizationError> {
        let pins = self.clone();
        let task = tokio::spawn(async move {
            let (view, changed) = write(&pins.store, move |tx| {
                let project_id = owned_project(tx, app, &session_id)?;
                let statement = if pinned {
                    "INSERT OR IGNORE INTO organization_pins (app, session_id) VALUES (?1, ?2)"
                } else {
                    "DELETE FROM organization_pins WHERE app = ?1 AND session_id = ?2"
                };
                let changed = tx
                    .prepare_cached(statement)?
                    .execute([app.as_str(), &session_id])?
                    > 0;
                Ok((view(tx, app, &project_id)?, changed))
            })
            .await?;
            if changed {
                pins.wake(Some(view.project_id.clone()));
            }
            Ok(view)
        });
        match task.await {
            Ok(result) => result,
            Err(error) if error.is_panic() => panic::resume_unwind(error.into_panic()),
            Err(_) => Err(OrganizationError::Stopping),
        }
    }

    async fn view(&self, app: AppId, project_id: &str) -> Result<PinsView, OrganizationError> {
        let project_id = project_id.to_owned();
        read(&self.store, move |conn| {
            check_project(conn, &project_id)?;
            view(conn, app, &project_id)
        })
        .await
    }
}

impl AutoArchiveKeep for Pins {
    fn kept(
        &self,
        conn: &Connection,
        app: AppId,
        session_ids: &[String],
    ) -> Result<bool, SessionError> {
        let mut pinned = conn
            .prepare_cached("SELECT 1 FROM organization_pins WHERE app = ?1 AND session_id = ?2")?;
        for id in session_ids {
            if pinned.exists([app.as_str(), id])? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn owned_project(
    tx: &Transaction<'_>,
    app: AppId,
    session_id: &str,
) -> Result<String, OrganizationError> {
    let not_found = || {
        OrganizationError::Wire(
            BackendError::new(
                ErrorCode::NotFound,
                format!("session {session_id} is not on this machine"),
            )
            .with_reason("session_not_found"),
        )
    };
    if tx::app(tx, session_id)? != Some(app) {
        return Err(not_found());
    }
    Ok(tx::summary(tx, session_id)?
        .ok_or_else(not_found)?
        .project_id)
}

fn view(conn: &Connection, app: AppId, project_id: &str) -> Result<PinsView, OrganizationError> {
    let session_ids = conn
        .prepare_cached(
            "SELECT p.session_id FROM organization_pins p JOIN sessions s ON s.id = p.session_id \
             WHERE p.app = ?1 AND s.project_id = ?2 ORDER BY p.session_id",
        )?
        .query_map([app.as_str(), project_id], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(PinsView {
        project_id: project_id.to_owned(),
        session_ids,
    })
}

pub(crate) struct PinsHandler {
    pub pins: Pins,
}

#[async_trait]
impl TopicHandler for PinsHandler {
    async fn open(
        &self,
        ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let PinsTopicParams { project_id, app } = topic_params::<PinsTopic>(params)?;
        let app = ctx.owner(app.as_ref())?;
        let wakes = self.pins.wakes.subscribe();
        let view = self.pins.view(app, &project_id).await?;
        let first = item(&view)?;
        let stream = PinsStream {
            pins: self.pins.clone(),
            wakes,
            app,
            project_id,
            sent: view.session_ids,
        };
        Ok((first, Box::new(stream)))
    }
}

struct PinsStream {
    pins: Pins,
    wakes: Receiver<PinsWake>,
    app: AppId,
    project_id: String,
    sent: Vec<String>,
}

#[async_trait]
impl TopicStream for PinsStream {
    async fn next(&mut self) -> Option<TopicStep> {
        loop {
            if !self.changed().await {
                return None;
            }
            match self.pins.view(self.app, &self.project_id).await {
                Ok(view) if view.session_ids != self.sent => {
                    self.sent = view.session_ids.clone();
                    return Some(match item(&view) {
                        Ok(item) => TopicStep::Event(item),
                        Err(error) => failed(&self.project_id, &error),
                    });
                }
                Ok(_) => {}
                Err(OrganizationError::ProjectNotFound(_)) => {
                    return Some(TopicStep::End {
                        reason: EndReason::NotFound,
                        resume_cursor: None,
                    });
                }
                Err(error) => return Some(failed(&self.project_id, &error)),
            }
        }
    }
}

impl PinsStream {
    async fn changed(&mut self) -> bool {
        loop {
            match self.wakes.recv().await {
                Ok(PinsWake(Some(project_id))) if project_id != self.project_id => {}
                Ok(_) | Err(RecvError::Lagged(_)) => break,
                Err(RecvError::Closed) => return false,
            }
        }
        loop {
            match self.wakes.try_recv() {
                Ok(_) | Err(TryRecvError::Lagged(_)) => {}
                Err(TryRecvError::Empty | TryRecvError::Closed) => return true,
            }
        }
    }
}

fn item(view: &PinsView) -> Result<TopicItem, BackendError> {
    let data = serde_json::to_value(view).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the pins: {error}"),
        )
    })?;
    let mut digest = DefaultHasher::new();
    view.session_ids.hash(&mut digest);
    Ok(TopicItem {
        data: data.into(),
        cursor: format!("{:016x}", digest.finish()),
    })
}

fn failed(project_id: &str, error: &dyn LogCause) -> TopicStep {
    tracing::warn!(
        event = "organization.subscription_failed",
        subject = project_id,
        error_kind = %error.cause(),
        "a pins subscription failed"
    );
    TopicStep::End {
        reason: EndReason::Failed,
        resume_cursor: None,
    }
}
