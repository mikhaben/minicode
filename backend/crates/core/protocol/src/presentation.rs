//! Presentation intents: what the daemon would like a UI to show, published on the
//! `presentation.intents` topic (M6). Any connected UI may act on an intent; the daemon neither
//! waits for one nor needs one attached. Intents are live hints, never stored or replayed.
//!
//! Fields are camelCase and absent optionals are omitted, never `null`. Every enum that can grow
//! decodes a value from a newer peer as its `Unknown` variant (D63).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::AppId;
use super::traits::{Attrs, Topic, TopicKind};

/// `presentation.intents`: the intents published while the subscription is open. The snapshot is
/// empty and carries no history; a lagging subscriber may miss intents, and a cursor from an
/// earlier subscription is ignored.
pub struct PresentationIntents;

impl Topic for PresentationIntents {
    const NAME: &'static str = "presentation.intents";
    const KIND: TopicKind = TopicKind::Stream;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = PresentationIntentsParams;
    type Snapshot = PresentationIntentsSnapshot;
    type Event = PresentationIntent;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PresentationIntentsParams {
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PresentationIntentsSnapshot {}

/// One thing a UI is asked to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", content = "params", rename_all = "camelCase")]
pub enum PresentationIntent {
    /// Show session `sessionId` in a view.
    OpenSession(OpenSessionParams),
    /// Bring session `sessionId` forward where it is shown: its view, or for a child session the
    /// view of its parent (D237).
    FocusSession(SessionViewParams),
    /// Close the view of session `sessionId`, never its history (D237).
    CloseSession(SessionViewParams),
    #[serde(other)]
    Unknown,
}

/// The session an intent is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionViewParams {
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenSessionParams {
    pub session_id: String,
    /// Where the view opens; a new tab when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<SessionPlacement>,
    /// The session whose view a `right` or `down` split goes beside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside_session_id: Option<String>,
    /// The `remote://` project of a session on a connected machine; only a `background` open
    /// uses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// Where an opened session's view goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SessionPlacement {
    /// A new tab that takes focus.
    Tab,
    /// A tab that leaves the current view focused.
    Background,
    /// A split to the right of `besideSessionId`.
    Right,
    /// A split below `besideSessionId`.
    Down,
    #[serde(other)]
    Unknown,
}
