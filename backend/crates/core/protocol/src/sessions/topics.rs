use super::*;

/// `session`: one session and its transcript. Every item, the first included, is a
/// [`SessionSync`] the daemon chose for the subscriber's cursor: `unchanged`, a `delta` since it,
/// or a `snapshot`. Cursors stay valid across restarts (D82). A deleted session ends the
/// subscription `not_found`.
pub struct SessionTopic;

impl Topic for SessionTopic {
    const NAME: &'static str = "session";
    const KIND: TopicKind = TopicKind::Delta;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SessionTopicParams;
    type Snapshot = SessionSync;
    type Event = SessionSync;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionTopicParams {
    pub session_id: String,
    /// How much of each block the items carry; absent, the full view.
    #[serde(default, skip_serializing_if = "SessionView::is_full")]
    pub view: SessionView,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    /// Only the latest turns' blocks; absent, every block (D335).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<SessionWindow>,
}

/// The latest `turns` turns of a session, from the user block that starts the oldest of them;
/// a session with fewer has every block. At most [`SESSION_WINDOW_TURNS`], and at least one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionWindow {
    pub turns: u32,
}

/// The most turns a `session` window holds (D335). Policy on the 8.1 measurements
/// (`minicode-sessions perf::tests::history_sizes`): at J2's density a turn is about 5,669 bytes
/// in the chat view, so a 500-turn chat window (about 2.8 MB) fits one 4 MiB frame part
/// (`MAX_FRAME_BYTES`); a client that wants more takes the whole history, without a window.
pub const SESSION_WINDOW_TURNS: u32 = 500;

/// How much of each block a `session` subscription carries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SessionView {
    /// Every block whole.
    #[default]
    Full,
    /// What a chat that shows replies reads: a tool call without its `detail`, unless it holds
    /// an approval, and without its preview's `lines` and `output`. Every other field and block
    /// is as in the full view.
    Chat,
}

impl SessionView {
    pub fn is_full(&self) -> bool {
        *self == SessionView::Full
    }
}

/// `sessions.list`: a project's sessions, newest first, blank ones included. Each event upserts
/// a changed session or removes a deleted one.
pub struct SessionsListTopic;

impl Topic for SessionsListTopic {
    const NAME: &'static str = "sessions.list";
    const KIND: TopicKind = TopicKind::Delta;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SessionsListParams;
    type Snapshot = SessionsListSnapshot;
    type Event = SessionsListEvent;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionsListParams {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accept_unchanged: Option<bool>,
    /// Only the sessions holding this attribute, blank ones included (K7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<AttributeFilter>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    /// The topic's resume: every row the subscriber holds, at its revision. The snapshot is then
    /// `unchanged`, or `changed` with the rows it lacks and the ids that left the list; this
    /// takes precedence over the cursor and `acceptUnchanged`. The `sessions.list` method
    /// ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known: Option<Vec<KnownSession>>,
}

/// A session row a `sessions.list` subscriber holds: its id and the revision it holds it at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct KnownSession {
    pub id: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum SessionsListSnapshot {
    List(Vec<HostSessionSummary>),
    Resume(SessionsListResume),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SessionsListResume {
    Unchanged,
    /// The answer to `known`: each listed session the subscriber doesn't hold at its current
    /// revision, in list order, and each held id no longer listed. Apply them as upserts and
    /// removes.
    Changed {
        sessions: Vec<HostSessionSummary>,
        removed: Vec<String>,
    },
    #[serde(other)]
    Unknown,
}
