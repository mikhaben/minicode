//! Session files: the images agents generated and the files sent with messages, read from the
//! transcripts of a session and of the agents it started. `files.list` names them across that
//! tree like `artifacts.list` names artifacts; `files.revision` changes whenever a save changes
//! a session's files, so an open view lists again.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::AppId;
use super::sessions::{Attachment, ImageRef};
use super::traits::{Attrs, Method, Topic, TopicKind};

/// One file in a transcript. Exactly one of `image` and `attachment` is present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionFile {
    /// The session whose transcript holds it.
    pub session_id: String,
    /// The block that carries it: an image block, or the message the file was sent with.
    pub block_id: String,
    /// The file's position among its message's attachments; 0 for a generated image.
    pub index: u32,
    /// When its turn started, in milliseconds since the Unix epoch: the time of the message that
    /// started the turn, else the session's creation.
    pub at: i64,
    /// An image an agent generated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageRef>,
    /// A file sent with a message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment: Option<Attachment>,
}

/// `files.list`: the files in the transcripts of session `sessionId` and of the agents it
/// started, below it to any depth. Newest turn first; within a turn, in transcript order. An
/// unknown session lists none.
pub struct FilesList;

impl Method for FilesList {
    const NAME: &'static str = "files.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = FilesListParams;
    type Result = FilesListed;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FilesListParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FilesListed {
    pub files: Vec<SessionFile>,
}

/// `files.revision`: a number that advances whenever a save adds, changes or removes a file in
/// any session's transcript, so an open view lists again. It starts again with each daemon start;
/// a subscriber compares it within one subscription only.
pub struct FilesRevisionTopic;

impl Topic for FilesRevisionTopic {
    const NAME: &'static str = "files.revision";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = FilesRevisionParams;
    type Snapshot = FilesRevision;
    type Event = FilesRevision;
}

/// No filters: every write counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilesRevisionParams {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilesRevision {
    pub revision: u64,
}
