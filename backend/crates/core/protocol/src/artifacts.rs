//! Artifacts (D240): the reports and pages a session's agent saves with `minicode-cli
//! artifacts write`, kept on the machine the session runs on. `artifacts.list` names a session's
//! artifacts and those of the agents it started, below it to any depth; `artifacts.get` returns
//! one with its body; `artifacts.revision` changes with every write, so an open view reloads.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::AppId;
use super::traits::{Attrs, Method, Topic, TopicKind};

/// What an artifact holds (monocode's `ArtifactKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactKind {
    /// Markdown.
    Document,
    /// One self-contained HTML page.
    Html,
    #[serde(other)]
    Unknown,
}

impl ArtifactKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ArtifactKind::Document => "document",
            ArtifactKind::Html => "html",
            ArtifactKind::Unknown => "unknown",
        }
    }
}

/// An artifact without its body, as `artifacts.list` names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactSummary {
    pub id: String,
    pub kind: ArtifactKind,
    pub title: String,
    /// The session whose agent wrote it.
    pub session_id: String,
    /// That session's project folder when it wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_cwd: Option<String>,
    /// Milliseconds since the Unix epoch.
    pub created_at: i64,
    pub updated_at: i64,
}

/// An artifact with its body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    #[serde(flatten)]
    pub summary: ArtifactSummary,
    pub body: String,
}

/// `artifacts.list`: the artifacts of session `sessionId` and of the agents it started, below it
/// to any depth, most recently updated first. Each names the session that wrote it. An unknown
/// session lists none.
pub struct ArtifactsList;

impl Method for ArtifactsList {
    const NAME: &'static str = "artifacts.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ArtifactsListParams;
    type Result = ArtifactsListed;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactsListParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactsListed {
    pub artifacts: Vec<ArtifactSummary>,
}

/// `artifacts.get`: one artifact with its body; `not_found` when there is none.
pub struct ArtifactsGet;

impl Method for ArtifactsGet {
    const NAME: &'static str = "artifacts.get";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ArtifactIdParams;
    type Result = Artifact;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactIdParams {
    #[schemars(pattern(r"^[A-Za-z0-9_-]{1,256}$"))]
    pub id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `artifacts.revision`: a number every artifact write advances, whoever wrote it, so an open
/// view lists again. It starts again with each daemon start; a subscriber compares it within one
/// subscription only.
pub struct ArtifactsRevisionTopic;

impl Topic for ArtifactsRevisionTopic {
    const NAME: &'static str = "artifacts.revision";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ArtifactsRevisionParams;
    type Snapshot = ArtifactsRevision;
    type Event = ArtifactsRevision;
}

/// No filters: every write counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactsRevisionParams {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactsRevision {
    pub revision: u64,
}
