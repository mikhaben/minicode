use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::actions::from_backend;
use crate::contract::AgentFailure;
use crate::service::{AgentService, text};
use minicode_kernel::{CommandId, SessionId};
use minicode_plugins::{badge_key, badge_text};
use minicode_sessions::agents::grants::TurnGrant;

impl AgentService {
    pub(crate) async fn set_badge(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let key = badge_key(&text(input, "key")).map_err(from_backend)?;
        let shown = badge_text(&text(input, "text")).map_err(from_backend)?;
        self.guard(grant)?;
        self.badges
            .set(
                grant.app,
                &SessionId(grant.session_id.clone()),
                CommandId(Uuid::new_v4().to_string()),
                &key,
                &shown,
            )
            .await
            .map_err(from_backend)?;
        Ok(json!({ "key": key, "text": shown }))
    }

    pub(crate) async fn clear_badge(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let key = badge_key(&text(input, "key")).map_err(from_backend)?;
        self.guard(grant)?;
        self.badges
            .clear(
                grant.app,
                &SessionId(grant.session_id.clone()),
                CommandId(Uuid::new_v4().to_string()),
                &key,
            )
            .await
            .map_err(from_backend)?;
        Ok(json!({ "key": key }))
    }
}
