use std::fs;
use std::path::Path;
use std::time::Duration;

use futures::StreamExt;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::remote_agents::{
    RemoteAgentArchiveParams, RemoteAgentArchiveResult, RemoteAgentTurnStopParams,
    RemoteAgentsArchive, RemoteAgentsTurnStop,
};
use minicode_protocol::sessions::{
    HostSession, SessionStatus, SessionSync, SessionTopic, SessionTopicParams, SessionView,
    TurnState,
};
use minicode_protocol::{Method, Topic};
use serde_json::json;

use super::follow::{CollectOutcome, DriverProgress, apply_sync};
use super::{DriverStepError, is_machine_removed};
use crate::changes::remove_origin_start_ref;
use crate::service::RemoteAgentsService;
use crate::store::LinkRecord;
use crate::turn::{is_terminal_turn, latest_turn_anchor};

impl RemoteAgentsService {
    pub(super) async fn step_archive_child(
        &self,
        link: &LinkRecord,
    ) -> Result<DriverProgress, DriverStepError> {
        let now = self.clock.now_ms();
        if link.machine_removed {
            remove_origin_start_ref(&self.git, Path::new(&link.repo_common_dir), &link.child_id)
                .await;
            let staging = self.checkouts.upload_dir(&link.child_id);
            let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(staging)).await;
            self.store
                .mark_archived(&link.child_id, false, false, None, now)
                .await?;
            self.publish_links(link.app).await;
            return Ok(DriverProgress::Done);
        }

        let force_user = link.archive_force && link.archive_caller_is_user;

        if let Some(remote_sid) = link.remote_session_id.as_deref() {
            if !force_user
                && matches!(
                    self.stop_and_collect_before_archive(link, remote_sid)
                        .await?,
                    CollectOutcome::StillRunning
                )
            {
                return Ok(DriverProgress::Continue);
            }
        } else if !force_user {
            let _ = self
                .remote
                .call(
                    &link.remote_env,
                    link.app,
                    RemoteAgentsTurnStop::NAME,
                    json!(RemoteAgentTurnStopParams {
                        app: Some(link.app),
                        child_id: link.child_id.clone(),
                        session_id: None,
                        command_id: Some(format!("archive-stop:{}:prepare", link.child_id)),
                        target_turn: None,
                        target_command_id: Some(format!("remote-send:{}:0", link.child_id)),
                    }),
                )
                .await;
        }

        let arch_call = self
            .remote
            .call(
                &link.remote_env,
                link.app,
                RemoteAgentsArchive::NAME,
                json!(RemoteAgentArchiveParams {
                    app: Some(link.app),
                    child_id: link.child_id.clone(),
                    force: link.archive_force,
                    caller_is_user: link.archive_caller_is_user,
                }),
            )
            .await;

        let res: RemoteAgentArchiveResult = match arch_call {
            Ok(val) => serde_json::from_value(val).map_err(|e| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot decode remoteAgents.archive: {e}"),
                )
            })?,
            Err(error) if is_machine_removed(&error) => RemoteAgentArchiveResult {
                archived: true,
                checkout_released: true,
                kept_reason: None,
                session_id: None,
            },
            Err(error) => return Err(DriverStepError::Transient(error)),
        };

        if link.remote_session_id.is_none()
            && !force_user
            && !res.checkout_released
            && let Some(sid) = res.session_id.clone()
        {
            self.store
                .set_remote_started(&link.child_id, &sid, self.clock.now_ms())
                .await?;
            self.publish_links(link.app).await;
            return Ok(DriverProgress::Continue);
        }

        if !res.archived {
            return Err(DriverStepError::Transient(BackendError::new(
                ErrorCode::Unavailable,
                res.kept_reason
                    .unwrap_or_else(|| "remote child still running".to_owned()),
            )));
        }

        let now = self.clock.now_ms();
        if !res.checkout_released {
            let kept = res.kept_reason.unwrap_or_else(|| {
                "checkout kept until latest changes are returned to origin".to_owned()
            });
            let stored = self
                .store
                .mark_archived(&link.child_id, true, force_user, Some(kept), now)
                .await?;
            if !stored {
                return Ok(DriverProgress::Continue);
            }
            self.publish_links(link.app).await;
            return Ok(DriverProgress::Done);
        }

        remove_origin_start_ref(&self.git, Path::new(&link.repo_common_dir), &link.child_id).await;
        let staging = self.checkouts.upload_dir(&link.child_id);
        let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(staging)).await;
        self.store
            .mark_archived(&link.child_id, false, force_user, None, now)
            .await?;
        self.publish_links(link.app).await;
        Ok(DriverProgress::Done)
    }

    async fn stop_and_collect_before_archive(
        &self,
        link: &LinkRecord,
        remote_sid: &str,
    ) -> Result<CollectOutcome, DriverStepError> {
        let mut stream = match self
            .remote
            .subscribe(
                &link.remote_env,
                link.app,
                SessionTopic::NAME,
                json!(SessionTopicParams {
                    app: Some(link.app),
                    session_id: remote_sid.to_owned(),
                    view: SessionView::Full,
                    window: None,
                }),
            )
            .await
        {
            Ok(stream) => stream,
            Err(error) if is_machine_removed(&error) => {
                return Err(DriverStepError::MachineRemoved(error));
            }
            Err(error) if error.reason.as_deref() == Some("session_not_found") => {
                return Ok(CollectOutcome::Done);
            }
            Err(error) => return Err(DriverStepError::Transient(error)),
        };

        let mut known: Option<HostSession> = None;
        let mut stop_sent = false;
        let settled_host = loop {
            let next_val = tokio::time::timeout(Duration::from_secs(15), stream.next())
                .await
                .map_err(|_| {
                    DriverStepError::Transient(BackendError::new(
                        ErrorCode::Timeout,
                        "timed out waiting for remote child to stop before archive",
                    ))
                })?
                .ok_or_else(|| {
                    DriverStepError::Transient(BackendError::new(
                        ErrorCode::Unavailable,
                        "remote session stream ended during archive",
                    ))
                })?;
            let sync = serde_json::from_value::<SessionSync>(next_val).map_err(|error| {
                DriverStepError::Transient(BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot decode remote session topic update during archive: {error}"),
                ))
            })?;
            let Some(host) = apply_sync(known.as_ref(), sync) else {
                continue;
            };
            known = Some(host.clone());
            let anchor = latest_turn_anchor(&host.session);
            let turn_running = anchor
                .as_ref()
                .is_some_and(|(_, st)| *st == TurnState::Running);
            if host.status == SessionStatus::Running || turn_running {
                if !stop_sent {
                    stop_sent = true;
                    let (target_turn, target_command_id, suffix) = match &anchor {
                        Some((turn_id, _)) => (Some(turn_id.clone()), None, turn_id.clone()),
                        None => (
                            None,
                            Some(format!("remote-send:{}:0", link.child_id)),
                            "0".to_owned(),
                        ),
                    };
                    let _ = self
                        .remote
                        .call(
                            &link.remote_env,
                            link.app,
                            RemoteAgentsTurnStop::NAME,
                            json!(RemoteAgentTurnStopParams {
                                app: Some(link.app),
                                child_id: link.child_id.clone(),
                                session_id: Some(remote_sid.to_owned()),
                                command_id: Some(format!(
                                    "archive-stop:{}:{suffix}",
                                    link.child_id
                                )),
                                target_turn,
                                target_command_id,
                            }),
                        )
                        .await;
                }
                continue;
            }
            break host;
        };

        let fresh = self
            .store
            .get_link(&link.child_id)
            .await?
            .unwrap_or_else(|| link.clone());
        if let Some((turn_id, turn_state)) = latest_turn_anchor(&settled_host.session)
            && is_terminal_turn(turn_state)
            && fresh.last_observed_turn.as_deref() != Some(turn_id.as_str())
        {
            return self
                .collect_and_deliver_turn(&fresh, &settled_host, &turn_id, turn_state)
                .await;
        }
        Ok(CollectOutcome::Done)
    }
}
