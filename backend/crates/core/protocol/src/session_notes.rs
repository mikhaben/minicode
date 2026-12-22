//! Session notes: sticky notes a Minicode session's agent puts beside its own session with
//! `minicode-cli sticky`, without blocking its turn. A `note` is something to remember, a
//! `question` asks the user and a `decision` proposes something the user approves or changes. The
//! daemon keeps them with the session on its machine; an open one stays until the user answers,
//! approves, changes or dismisses it, or the agent resolves it. A response reaches the agent as a
//! message to its session; a dismissal sends nothing. MiniBot sessions have none.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::AppId;
use super::sessions::Attachment;
use super::traits::{Attrs, Method, Topic, TopicKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SessionNoteKind {
    Note,
    Question,
    Decision,
    #[serde(other)]
    Unknown,
}

impl SessionNoteKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionNoteKind::Note => "note",
            SessionNoteKind::Question => "question",
            SessionNoteKind::Decision => "decision",
            SessionNoteKind::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SessionNoteState {
    Open,
    Answered,
    Approved,
    Changed,
    Dismissed,
    Resolved,
    #[serde(other)]
    Unknown,
}

impl SessionNoteState {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionNoteState::Open => "open",
            SessionNoteState::Answered => "answered",
            SessionNoteState::Approved => "approved",
            SessionNoteState::Changed => "changed",
            SessionNoteState::Dismissed => "dismissed",
            SessionNoteState::Resolved => "resolved",
            SessionNoteState::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SessionNoteResolver {
    User,
    Agent,
    #[serde(other)]
    Unknown,
}

impl SessionNoteResolver {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionNoteResolver::User => "user",
            SessionNoteResolver::Agent => "agent",
            SessionNoteResolver::Unknown => "unknown",
        }
    }
}

/// One sticky note of a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionNote {
    pub id: String,
    pub session_id: String,
    pub kind: SessionNoteKind,
    /// The note, the question or the proposal: at most 1000 characters.
    pub text: String,
    /// A question's suggested answers: at most 4, each at most 80 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
    /// A question whose user may pick several of its choices.
    #[serde(default, skip_serializing_if = "is_false")]
    pub multi_select: bool,
    pub state: SessionNoteState,
    /// The user's answer or reason, or the agent's outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<String>,
    /// Milliseconds since the Unix epoch.
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<SessionNoteResolver>,
}

/// A session's notes, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionNotesView {
    pub session_id: String,
    pub notes: Vec<SessionNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionNotesParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessionNotes.list`: every note of the session, open and resolved, oldest first. Fails
/// `not_found` (`session_not_found`) for a session that is not saved or is another app's.
pub struct SessionNotesList;

impl Method for SessionNotesList {
    const NAME: &'static str = "sessionNotes.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SessionNotesParams;
    type Result = SessionNotesView;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SessionNoteAction {
    Answer,
    Approve,
    Change,
}

/// `sessionNotes.respond`: the user answers an open question (`answer` with picked `choices`,
/// `text` in their own words, `files`, or several of these), or approves (`approve`, `text` an
/// optional reason) or changes (`change` with `text`, `files` or both) an open decision. The
/// note's `response` names the files, one per line; the agent also gets their paths on this
/// machine. In the same transaction the note becomes `answered`, `approved` or `changed` and a message quoting the note's id and its prompt, cut to 512 characters, with the
/// response waits for the session: it steers a running turn, starts an idle session's turn, and
/// waits while the user paused the session's queue. Returns the note. The same response to a note
/// it already resolved returns the note again and sends nothing. Fails `bad_request`
/// (`session_note_action`) for an action the note's kind doesn't take, a missing `text`, `files`
/// on an `approve`, a pick that isn't one of the question's choices, or several picks for a
/// question that takes one, `limit_exceeded` past 1000 characters of `text` (`session_note_text_chars`) or 20 `files`
/// (`attachments`), `not_found`
/// (`session_note_not_found`) for a note that isn't there or is another app's, and `conflict`
/// (`session_note_resolved`) once the note was resolved otherwise, the agent's resolution included.
pub struct SessionNotesRespond;

impl Method for SessionNotesRespond {
    const NAME: &'static str = "sessionNotes.respond";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SessionNotesRespondParams;
    type Result = SessionNote;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionNotesRespondParams {
    #[schemars(length(min = 1, max = 128))]
    pub note_id: String,
    pub action: SessionNoteAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// An answer's picked choices, each one of the question's `choices`; more than one only for a
    /// `multiSelect` question.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 4))]
    pub choices: Vec<String>,
    /// Files that go with an answer's or a change's own words, at most 20, shaped as a message's
    /// attachments. The agent reads their paths on this machine after the text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Attachment>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessionNotes.dismiss`: the user closes an open note of any kind without a response; the agent
/// is told nothing. Returns the note; dismissing a dismissed note returns it unchanged. Fails
/// `not_found` (`session_note_not_found`) like `sessionNotes.respond`, and `conflict`
/// (`session_note_resolved`) for a note resolved otherwise.
pub struct SessionNotesDismiss;

impl Method for SessionNotesDismiss {
    const NAME: &'static str = "sessionNotes.dismiss";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SessionNoteIdParams;
    type Result = SessionNote;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionNoteIdParams {
    #[schemars(length(min = 1, max = 128))]
    pub note_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessionNotes.changed`: the session's notes, then all of them again after each change, whoever
/// made it. Fails `not_found` (`session_not_found`) like `sessionNotes.list`.
pub struct SessionNotesChangedTopic;

impl Topic for SessionNotesChangedTopic {
    const NAME: &'static str = "sessionNotes.changed";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SessionNotesParams;
    type Snapshot = SessionNotesView;
    type Event = SessionNotesView;
}

fn is_false(value: &bool) -> bool {
    !*value
}
