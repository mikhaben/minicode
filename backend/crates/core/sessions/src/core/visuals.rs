use tokio::sync::oneshot;

use super::{CoreMsg, SessionCore, SessionCoreHandle};
use crate::agents::grants::TurnGrant;
use crate::decide;
use crate::errors::SessionError;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::sessions::SessionStatus;
use minicode_protocol::visuals::{Component, VisualBlock};
use minicode_transcript::visuals::{find_visual, show_visual};

pub(crate) struct VisualsMsg {
    grant: TurnGrant,
    show: VisualShow,
    reply: oneshot::Sender<Result<VisualBlock, SessionError>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VisualShow {
    pub id: String,
    pub revise: bool,
    pub title: Option<String>,
    pub blocks: Option<Vec<Component>>,
}

impl SessionCoreHandle {
    pub async fn show_visual(
        &self,
        grant: TurnGrant,
        show: VisualShow,
    ) -> Result<VisualBlock, BackendError> {
        let (reply, answer) = oneshot::channel();
        let message = VisualsMsg { grant, show, reply };
        self.inbox
            .send(CoreMsg::Visuals(message))
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }
}

fn refused(code: ErrorCode, reason: &'static str, message: String) -> SessionError {
    SessionError::Wire(BackendError::new(code, message).with_reason(reason))
}

impl SessionCore {
    pub(super) async fn visuals(&mut self, message: VisualsMsg) -> Option<String> {
        let VisualsMsg { grant, show, reply } = message;
        let session_id = grant.session_id.clone();
        let shown = self.show(&grant, show).await;
        let _ = reply.send(shown);
        Some(session_id)
    }

    fn turn_is_live(&self, grant: &TurnGrant) -> bool {
        let session_id = grant.session_id.as_str();
        !self.state.closing
            && !self.lifecycle.retiring.contains(session_id)
            && self.grants.resolve(grant.token.expose()).as_ref() == Some(grant)
            && self.state.sessions.get(session_id).is_some_and(|state| {
                state.value.status == SessionStatus::Running
                    && state.value.app == grant.app
                    && state.run.as_ref().is_some_and(|run| {
                        run.id == grant.run_id && !run.cancelled && !run.storage_failed
                    })
            })
    }

    async fn show(
        &mut self,
        grant: &TurnGrant,
        show: VisualShow,
    ) -> Result<VisualBlock, SessionError> {
        let session_id = grant.session_id.clone();
        self.load(&session_id).await?;
        self.flush(&session_id).await?;
        if !self.turn_is_live(grant) {
            return Err(SessionError::NoAgentTurn);
        }
        let Some(state) = self.state.sessions.get(&session_id) else {
            return Err(SessionError::SessionNotFound(session_id));
        };
        let mut next = state.clone();
        let current = find_visual(&next.value.session, &show.id).map(|(_, found)| found.clone());
        let visual = match (show.revise, current) {
            (true, Some(current)) => VisualBlock {
                id: current.id,
                title: show.title.unwrap_or(current.title),
                revision: current.revision.saturating_add(1),
                blocks: show.blocks.unwrap_or(current.blocks),
            },
            (true, None) => {
                return Err(refused(
                    ErrorCode::NotFound,
                    "visual_not_found",
                    format!("visual {} is not in this session", show.id),
                ));
            }
            (false, Some(_)) => {
                return Err(refused(
                    ErrorCode::Conflict,
                    "block_id_in_use",
                    format!("visual {} is shown already", show.id),
                ));
            }
            (false, None) => VisualBlock {
                id: show.id,
                title: show.title.unwrap_or_default(),
                revision: 1,
                blocks: show.blocks.unwrap_or_default(),
            },
        };
        let changed = show_visual(&mut next.value.session, visual.clone());
        next.pending.merge(changed);
        self.apply(&session_id, decide::save_now(next)).await?;
        Ok(visual)
    }
}
