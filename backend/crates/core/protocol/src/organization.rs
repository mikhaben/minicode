//! How an app presents its own sessions beyond folders: pins (D320). Each app keeps its own set,
//! and a session's pins leave with it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::common::AppId;
use super::traits::{Attrs, Method, Topic, TopicKind};

/// `pins.set`: pins the session for the app, or unpins it; setting what is set changes nothing.
/// Answers the app's pins of the session's project. Fails `not_found` (`session_not_found`) for a
/// session that is not saved or is another app's.
pub struct PinsSet;

impl Method for PinsSet {
    const NAME: &'static str = "pins.set";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = PinsSetParams;
    type Result = PinsView;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PinsSetParams {
    pub session_id: String,
    pub pinned: bool,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `pins`: the app's pinned sessions of a project, then the whole set again after each change.
/// Ends `not_found` for an unknown project.
pub struct PinsTopic;

impl Topic for PinsTopic {
    const NAME: &'static str = "pins";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = PinsTopicParams;
    type Snapshot = PinsView;
    type Event = PinsView;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PinsTopicParams {
    pub project_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// An app's pinned sessions of one project, by session id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PinsView {
    pub project_id: String,
    pub session_ids: Vec<String>,
}
