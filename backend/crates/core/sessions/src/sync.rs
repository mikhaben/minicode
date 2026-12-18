use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::core::idle_compaction;
use super::errors::SessionError;
use super::store::{
    SessionStore, block_ids, block_rows, blocks, decode, decode_session, on_one_snapshot,
};
use minicode_protocol::MAX_FRAME_BYTES;
use minicode_protocol::sessions::{
    AssistantBlock, Block, HostSession, ReasoningBlock, SessionAppend, SessionSync, SessionView,
    SessionWindow, SnapshotWindow,
};
use minicode_transcript::turns::starts_turn;

pub const MAX_DELTA_BYTES: usize = MAX_FRAME_BYTES;

const CURSOR_VERSION: u64 = 2;

const WINDOW_CURSOR_VERSION: u64 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    pub revision: u64,
    pub first: Option<String>,
}

pub fn cursor(session_id: &str, held: &Base, window: Option<SessionWindow>) -> String {
    let session_id = Value::from(session_id);
    let revision = held.revision;
    URL_SAFE_NO_PAD.encode(match window {
        None => format!("[{CURSOR_VERSION},{session_id},{revision}]"),
        Some(SessionWindow { turns }) => format!(
            "[{WINDOW_CURSOR_VERSION},{session_id},{revision},{turns},{}]",
            Value::from(held.first.clone())
        ),
    })
}

pub fn read_cursor(session_id: &str, cursor: &str, window: Option<SessionWindow>) -> Option<Base> {
    let json = URL_SAFE_NO_PAD.decode(cursor).ok()?;
    match window {
        None => {
            let (version, named, revision): (u64, String, u64) =
                serde_json::from_slice(&json).ok()?;
            (version == CURSOR_VERSION && named == session_id).then_some(Base {
                revision,
                first: None,
            })
        }
        Some(SessionWindow { turns }) => {
            let (version, named, revision, served, first): (u64, String, u64, u32, Option<String>) =
                serde_json::from_slice(&json).ok()?;
            (version == WINDOW_CURSOR_VERSION && named == session_id && served == turns)
                .then_some(Base { revision, first })
        }
    }
}

impl SessionStore {
    pub fn sync(
        conn: &Connection,
        id: &str,
        base: Option<u64>,
        view: SessionView,
    ) -> Result<SessionSync, SessionError> {
        let base = base.map(|revision| Base {
            revision,
            first: None,
        });
        match Self::outgoing(conn, id, base.as_ref(), view, None)? {
            Outgoing::Sync(sync) => Ok(sync),
            Outgoing::Stored(stored) => {
                let window = stored.window.clone();
                Ok(SessionSync::Snapshot {
                    value: stored.decoded(id)?,
                    window,
                })
            }
        }
    }

    pub(crate) fn outgoing(
        conn: &Connection,
        id: &str,
        base: Option<&Base>,
        view: SessionView,
        window: Option<SessionWindow>,
    ) -> Result<Outgoing, SessionError> {
        on_one_snapshot(conn, |conn| {
            let (revision, body, order_revision) = synced_row(conn, id)?
                .ok_or_else(|| SessionError::SessionNotFound(id.to_owned()))?;
            if let Some(held) = base {
                if held.revision == revision {
                    return Ok(Outgoing::Sync(SessionSync::Unchanged { revision }));
                }
                if held.revision < revision
                    && let Some(from) = held_from(conn, id, held)?
                    && !changed_before(conn, id, held.revision, from)?
                {
                    let base = held.revision;
                    let reordered = order_revision.is_none_or(|order| base < order);
                    let delta = SessionSync::Delta {
                        base,
                        value: decode_session(id, &body)?,
                        block_ids: reordered.then(|| block_ids(conn, id, from)).transpose()?,
                        blocks: in_view(view, blocks(conn, id, Some(base))?),
                        appends: Vec::new(),
                    };
                    if json_len(&delta)? <= MAX_DELTA_BYTES {
                        return Ok(Outgoing::Sync(delta));
                    }
                }
            }
            let from = match window {
                Some(window) => window_start(conn, id, window)?,
                None => 0,
            };
            let blocks = stored_blocks(conn, id, view, from)?;
            let window = window.map(|_| SnapshotWindow {
                first_block_id: blocks.first().map(|block| block.id.clone()),
                has_older: from > 0,
            });
            Ok(Outgoing::Stored(StoredSnapshot {
                value: decode_session(id, &body)?,
                window,
                blocks,
            }))
        })
    }
}

fn held_from(conn: &Connection, id: &str, held: &Base) -> Result<Option<u64>, SessionError> {
    let Some(first) = &held.first else {
        return Ok(Some(0));
    };
    Ok(conn
        .prepare_cached("SELECT ord FROM session_blocks WHERE session_id = ?1 AND block_id = ?2")?
        .query_row([id, first.as_str()], |row| row.get::<_, i64>(0))
        .optional()?
        .map(|ord| ord as u64))
}

fn changed_before(conn: &Connection, id: &str, base: u64, from: u64) -> Result<bool, SessionError> {
    if from == 0 {
        return Ok(false);
    }
    Ok(conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM session_blocks \
             WHERE session_id = ?1 AND revision > ?2 AND ord < ?3)",
        )?
        .query_row(rusqlite::params![id, base as i64, from as i64], |row| {
            row.get(0)
        })?)
}

fn window_start(conn: &Connection, id: &str, window: SessionWindow) -> Result<u64, SessionError> {
    let mut stmt = conn.prepare_cached(
        "SELECT ord, block_id, body FROM session_blocks \
         WHERE session_id = ?1 AND body LIKE '{\"role\":\"user\"%' ORDER BY ord DESC",
    )?;
    let mut rows = stmt.query([id])?;
    let mut turns = 0;
    while let Some(row) = rows.next()? {
        let (ord, block_id, body): (i64, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let block: Block = decode(&body, || format!("block {block_id} of session {id}"))?;
        if let Block::User(user) = &block
            && starts_turn(user)
        {
            turns += 1;
            if turns == window.turns {
                return Ok(ord as u64);
            }
        }
    }
    Ok(0)
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Outgoing {
    Sync(SessionSync),
    Stored(StoredSnapshot),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StoredSnapshot {
    pub value: HostSession,
    pub window: Option<SnapshotWindow>,
    pub blocks: Vec<StoredBlock>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StoredBlock {
    pub id: String,
    pub json: Arc<str>,
}

impl StoredSnapshot {
    fn decoded(self, id: &str) -> Result<HostSession, SessionError> {
        let mut value = self.value;
        value.session.blocks = self
            .blocks
            .iter()
            .map(|block| block.decoded(id))
            .collect::<Result<_, _>>()?;
        Ok(value)
    }

    pub(crate) fn to_json(&self) -> Result<String, SessionError> {
        let marker = Arc::new(Block::Assistant(AssistantBlock {
            id: Uuid::new_v4().to_string(),
            text: String::new(),
            streaming: false,
        }));
        let marker_json = json_text(&*marker)?;
        let mut value = self.value.clone();
        value.session.blocks = vec![marker];
        let json = json_text(&SessionSync::Snapshot {
            value,
            window: self.window.clone(),
        })?;
        let at = json
            .find(&marker_json)
            .expect("the marker block is in the snapshot's JSON");
        let blocks: usize = self.blocks.iter().map(|block| block.json.len() + 1).sum();
        let mut out = String::with_capacity(json.len() + blocks);
        out.push_str(&json[..at]);
        for (n, block) in self.blocks.iter().enumerate() {
            if n > 0 {
                out.push(',');
            }
            out.push_str(&block.json);
        }
        out.push_str(&json[at + marker_json.len()..]);
        Ok(out)
    }
}

impl StoredBlock {
    fn decoded(&self, session_id: &str) -> Result<Arc<Block>, SessionError> {
        decode(&self.json, || {
            format!("block {} of session {session_id}", self.id)
        })
        .map(Arc::new)
    }

    fn chat_as_stored(json: &str) -> bool {
        stored_role(json).is_some_and(|role| {
            [
                "user",
                "assistant",
                "image",
                "reasoning",
                "approval",
                "tasks",
                "system",
            ]
            .contains(&role)
        })
    }

    fn is_text(&self) -> bool {
        stored_role(&self.json).is_some_and(|role| role == "assistant" || role == "reasoning")
    }

    fn is_streaming_text(&self) -> bool {
        if !self.is_text() {
            return false;
        }
        if self.json.ends_with(",\"streaming\":true}") {
            return true;
        }
        self.json.contains("\"streaming\"")
            && decode(&self.json, || format!("block {}", self.id))
                .ok()
                .and_then(|block| text_of(&block).map(|(_, kind)| kind.streaming()))
                .unwrap_or(false)
    }
}

fn stored_role(json: &str) -> Option<&str> {
    let rest = json.strip_prefix("{\"role\":\"")?;
    let (role, _) = rest.split_once('"')?;
    Some(role)
}

fn stored_blocks(
    conn: &Connection,
    id: &str,
    view: SessionView,
    from: u64,
) -> Result<Vec<StoredBlock>, SessionError> {
    block_rows(conn, id, from)?
        .into_iter()
        .map(|(block_id, body)| {
            let chat = view == SessionView::Chat && !StoredBlock::chat_as_stored(&body);
            let json = if chat || idle_compaction::command_is_maintenance(&block_id) {
                let mut block: Block =
                    decode(&body, || format!("block {block_id} of session {id}"))?;
                let projected = idle_compaction::project_origin(&mut block);
                let block = Arc::new(block);
                let shown = in_view(view, vec![Arc::clone(&block)]).remove(0);
                if !projected && Arc::ptr_eq(&block, &shown) {
                    body
                } else {
                    json_text(&*shown)?
                }
            } else {
                body
            };
            Ok(StoredBlock {
                id: block_id,
                json: json.into(),
            })
        })
        .collect()
}

fn json_text<T: Serialize + ?Sized>(value: &T) -> Result<String, SessionError> {
    serde_json::to_string(value).map_err(|source| SessionError::Encode {
        what: "a session snapshot".to_owned(),
        source,
    })
}

pub(crate) fn in_view(view: SessionView, blocks: Vec<Arc<Block>>) -> Vec<Arc<Block>> {
    match view {
        SessionView::Full => blocks,
        SessionView::Chat => blocks.into_iter().map(chat_form).collect(),
    }
}

fn chat_form(block: Arc<Block>) -> Arc<Block> {
    let Block::Tool(tool) = &*block else {
        return block;
    };
    let detail = tool.detail.is_some() && tool.approval.is_none();
    let preview = tool
        .preview
        .as_ref()
        .is_some_and(|preview| preview.lines.is_some() || preview.output.is_some());
    if !detail && !preview {
        return block;
    }
    let Block::Tool(mut tool) = Arc::unwrap_or_clone(block) else {
        unreachable!("matched as a tool call above");
    };
    if tool.approval.is_none() {
        tool.detail = None;
    }
    if let Some(preview) = &mut tool.preview {
        preview.lines = None;
        preview.output = None;
    }
    Arc::new(Block::Tool(tool))
}

#[derive(Default)]
pub(crate) struct ChatState {
    value: Option<HostSession>,
    sent: HashMap<String, [u8; 32]>,
}

enum Sent {
    Block(Arc<Block>),
    Stored(Arc<str>),
}

struct HashWriter(Sha256);

impl io::Write for HashWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn json_digest(json: &str) -> [u8; 32] {
    Sha256::digest(json.as_bytes()).into()
}

fn block_digest(block: &Block) -> Option<[u8; 32]> {
    let mut writer = HashWriter(Sha256::new());
    serde_json::to_writer(&mut writer, block).ok()?;
    Some(writer.0.finalize().into())
}

impl ChatState {
    #[cfg(test)]
    pub(crate) fn retained_entries(&self) -> usize {
        self.sent.len()
    }

    #[cfg(test)]
    pub(crate) fn retained_payload_bytes(&self) -> usize {
        self.sent.len() * 32
    }

    pub(crate) fn apply(&mut self, sync: &mut Outgoing) -> bool {
        match sync {
            Outgoing::Stored(stored) => {
                self.sent = stored
                    .blocks
                    .iter()
                    .map(|block| (block.id.clone(), json_digest(&block.json)))
                    .collect();
                self.value = Some(fields_of(&stored.value));
                true
            }
            Outgoing::Sync(SessionSync::Snapshot { value, .. }) => {
                self.sent = value
                    .session
                    .blocks
                    .iter()
                    .filter_map(|block| Some((block.id().to_owned(), block_digest(block)?)))
                    .collect();
                self.value = Some(fields_of(value));
                true
            }
            Outgoing::Sync(SessionSync::Delta {
                value,
                block_ids,
                blocks,
                ..
            }) => {
                let fields = fields_of(value);
                let fields_changed = self.value.as_ref() != Some(&fields);
                self.value = Some(fields);
                if let Some(order) = block_ids {
                    let ids: HashSet<&str> = order.iter().map(String::as_str).collect();
                    self.sent.retain(|id, _| ids.contains(id.as_str()));
                }
                blocks.retain(|block| {
                    let Some(digest) = block_digest(block) else {
                        self.sent.remove(block.id());
                        return true;
                    };
                    if self.sent.get(block.id()) == Some(&digest) {
                        return false;
                    }
                    self.sent.insert(block.id().to_owned(), digest);
                    true
                });
                fields_changed || block_ids.is_some() || !blocks.is_empty()
            }
            Outgoing::Sync(SessionSync::Unchanged { .. } | SessionSync::Unknown) => true,
        }
    }
}

fn fields_of(value: &HostSession) -> HostSession {
    let mut fields = value.clone();
    fields.session.blocks = Vec::new();
    fields.revision = 0;
    fields.updated_at = 0;
    fields
}

#[derive(Default)]
pub(crate) struct AppendState {
    sent: HashMap<String, SentText>,
}

struct SentText {
    block: Sent,
    utf16_len: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextKind {
    Assistant { streaming: bool },
    Reasoning { streaming: bool },
}

impl TextKind {
    fn streaming(self) -> bool {
        match self {
            TextKind::Assistant { streaming } | TextKind::Reasoning { streaming } => streaming,
        }
    }
}

fn text_of(block: &Block) -> Option<(&str, TextKind)> {
    match block {
        Block::Assistant(AssistantBlock {
            text, streaming, ..
        }) => Some((
            text,
            TextKind::Assistant {
                streaming: *streaming,
            },
        )),
        Block::Reasoning(ReasoningBlock {
            text, streaming, ..
        }) => Some((
            text,
            TextKind::Reasoning {
                streaming: *streaming,
            },
        )),
        _ => None,
    }
}

fn utf16_len(text: &str) -> u64 {
    minicode_display::text::utf16_len(text) as u64
}

impl AppendState {
    #[cfg(test)]
    pub(crate) fn retained_entries(&self) -> usize {
        self.sent.len()
    }

    #[cfg(test)]
    pub(crate) fn retained_payload_bytes(&self) -> usize {
        self.sent
            .values()
            .map(|sent| match &sent.block {
                Sent::Stored(json) => json.len(),
                Sent::Block(block) => json_text(&**block).map_or(0, |text| text.len()),
            })
            .sum()
    }

    pub(crate) fn apply(&mut self, sync: &mut Outgoing) -> Result<(), SessionError> {
        let sync = match sync {
            Outgoing::Stored(stored) => {
                self.sent.clear();
                for block in stored
                    .blocks
                    .iter()
                    .filter(|block| block.is_streaming_text())
                {
                    self.sent.insert(
                        block.id.clone(),
                        SentText {
                            block: Sent::Stored(Arc::clone(&block.json)),
                            utf16_len: None,
                        },
                    );
                }
                return Ok(());
            }
            Outgoing::Sync(sync) => sync,
        };
        match sync {
            SessionSync::Snapshot { value, .. } => {
                self.sent.clear();
                for block in &value.session.blocks {
                    if text_of(block).is_some_and(|(_, kind)| kind.streaming()) {
                        self.sent.insert(
                            block.id().to_owned(),
                            SentText {
                                block: Sent::Block(Arc::clone(block)),
                                utf16_len: None,
                            },
                        );
                    }
                }
            }
            SessionSync::Delta {
                block_ids,
                blocks,
                appends,
                ..
            } => {
                if let Some(order) = block_ids {
                    let ids: HashSet<&str> = order.iter().map(String::as_str).collect();
                    self.sent.retain(|id, _| ids.contains(id.as_str()));
                }
                for block in std::mem::take(blocks) {
                    let Some((text, kind)) = text_of(&block) else {
                        self.sent.remove(block.id());
                        blocks.push(block);
                        continue;
                    };
                    if let Some(previous) = self.sent.get_mut(block.id())
                        && let Sent::Stored(json) = &previous.block
                    {
                        let decoded = decode(json, || format!("block {} as sent", block.id()))?;
                        previous.block = Sent::Block(Arc::new(decoded));
                    }
                    let from = self.sent.get(block.id()).and_then(|previous| {
                        let Sent::Block(sent) = &previous.block else {
                            return None;
                        };
                        let (sent, sent_kind) = text_of(sent)?;
                        (text.len() > sent.len()
                            && kind == sent_kind
                            && text.as_bytes().starts_with(sent.as_bytes()))
                        .then(|| {
                            (
                                sent.len(),
                                previous.utf16_len.unwrap_or_else(|| utf16_len(sent)),
                            )
                        })
                    });
                    let utf16 = match from {
                        Some((byte_len, from)) => {
                            let suffix = &text[byte_len..];
                            appends.push(SessionAppend {
                                block_id: block.id().to_owned(),
                                from,
                                append: suffix.to_owned(),
                            });
                            Some(from + utf16_len(suffix))
                        }
                        None => None,
                    };
                    if kind.streaming() {
                        self.sent.insert(
                            block.id().to_owned(),
                            SentText {
                                block: Sent::Block(Arc::clone(&block)),
                                utf16_len: utf16,
                            },
                        );
                    } else {
                        self.sent.remove(block.id());
                    }
                    if from.is_none() {
                        blocks.push(block);
                    }
                }
            }
            SessionSync::Unchanged { .. } | SessionSync::Unknown => {}
        }
        Ok(())
    }
}

fn synced_row(
    conn: &Connection,
    id: &str,
) -> Result<Option<(u64, String, Option<u64>)>, SessionError> {
    Ok(conn
        .prepare_cached("SELECT revision, body, order_revision FROM sessions WHERE id = ?1")?
        .query_row([id], |row| {
            Ok((
                row.get::<_, i64>(0)? as u64,
                row.get(1)?,
                row.get::<_, Option<i64>>(2)?.map(|order| order as u64),
            ))
        })
        .optional()?)
}

pub(crate) fn json_len(sync: &SessionSync) -> Result<usize, SessionError> {
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, sync).map_err(|source| SessionError::Encode {
        what: "a session delta".to_owned(),
        source,
    })?;
    Ok(counter.0)
}

struct Counter(usize);

impl io::Write for Counter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::fixtures::value;
    use minicode_protocol::sessions::{
        PreviewKind, PreviewLine, PreviewLineKind, RequestId, ToolApproval, ToolBlock, ToolPreview,
    };

    fn tool(id: &str, output: &str, approval: Option<ToolApproval>) -> Block {
        Block::Tool(ToolBlock {
            id: id.to_owned(),
            call_id: Some(format!("call-{id}")),
            title: "Run tests".to_owned(),
            kind: Some("execute".to_owned()),
            status: Some("in_progress".to_owned()),
            detail: Some(format!("$ cargo test\n{output}")),
            preview: Some(ToolPreview {
                lines: Some(vec![PreviewLine {
                    number: Some(1),
                    kind: PreviewLineKind::Context,
                    text: output.to_owned(),
                }]),
                output: Some(output.to_owned()),
                ..ToolPreview::new(PreviewKind::Shell)
            }),
            background: false,
            streaming: true,
            approval,
            agent_run: None,
        })
    }

    fn approval() -> Option<ToolApproval> {
        Some(ToolApproval {
            request_id: RequestId("perm-1".to_owned()),
            decided: None,
        })
    }

    #[test]
    fn the_chat_form_leaves_out_tool_output_but_not_an_approvals_text() {
        let Block::Tool(full) = tool("t", "ok", None) else {
            unreachable!()
        };
        let Block::Tool(chat) = &*chat_form(Arc::new(Block::Tool(full.clone()))) else {
            panic!("the chat form changed the block's role");
        };
        let mut expected = full.clone();
        expected.detail = None;
        expected.preview = Some(ToolPreview::new(PreviewKind::Shell));
        assert_eq!(*chat, expected);

        let asking = tool("t", "ok", approval());
        let Block::Tool(chat) = &*chat_form(Arc::new(asking.clone())) else {
            panic!("the chat form changed the block's role");
        };
        assert_eq!(chat.detail.as_deref(), Some("$ cargo test\nok"));
        assert_eq!(chat.preview, Some(ToolPreview::new(PreviewKind::Shell)));

        let reasoning = Arc::new(Block::Reasoning(ReasoningBlock {
            id: "r".to_owned(),
            text: "Thinking it over".to_owned(),
            streaming: true,
        }));
        assert!(Arc::ptr_eq(&chat_form(Arc::clone(&reasoning)), &reasoning));
    }

    #[test]
    fn a_chat_subscriber_skips_a_delta_that_changes_only_tool_output() {
        let chat = |blocks: Vec<Block>| -> Vec<Arc<Block>> {
            blocks.into_iter().map(|b| chat_form(Arc::new(b))).collect()
        };
        let delta = |revision: u64, blocks: Vec<Arc<Block>>| {
            let mut value = value("s", Vec::new());
            value.revision = revision;
            value.updated_at = 100 + revision as i64;
            Outgoing::Sync(SessionSync::Delta {
                base: 1,
                value,
                block_ids: None,
                blocks,
                appends: Vec::new(),
            })
        };
        fn parts(
            sync: &mut Outgoing,
        ) -> (
            &mut HostSession,
            &mut Option<Vec<String>>,
            &mut Vec<Arc<Block>>,
        ) {
            let Outgoing::Sync(SessionSync::Delta {
                value,
                block_ids,
                blocks,
                ..
            }) = sync
            else {
                unreachable!()
            };
            (value, block_ids, blocks)
        }
        for stored in [false, true] {
            let mut state = ChatState::default();
            let first = chat(vec![tool("t", "1", None), tool("a", "1", approval())]);
            let mut snapshot = if stored {
                Outgoing::Stored(StoredSnapshot {
                    value: value("s", Vec::new()),
                    window: None,
                    blocks: first
                        .iter()
                        .map(|block| StoredBlock {
                            id: block.id().to_owned(),
                            json: serde_json::to_string(&**block).unwrap().into(),
                        })
                        .collect(),
                })
            } else {
                let mut value = value("s", Vec::new());
                value.session.blocks = first;
                Outgoing::Sync(SessionSync::Snapshot {
                    value,
                    window: None,
                })
            };
            assert!(state.apply(&mut snapshot));

            let mut grown = delta(2, chat(vec![tool("t", "1\n2", None)]));
            assert!(!state.apply(&mut grown), "{grown:?}");

            let mut asked = delta(3, chat(vec![tool("a", "1\n2", approval())]));
            assert!(state.apply(&mut asked), "an approval's text changed");

            let mut titled = delta(4, chat(vec![tool("t", "1\n2\n3", None)]));
            parts(&mut titled).0.session.title = "Renamed".to_owned();
            assert!(state.apply(&mut titled), "the title changed");
            let blocks = parts(&mut titled).2;
            assert!(
                blocks.is_empty(),
                "the subscriber has this block: {blocks:?}"
            );

            let mut reordered = delta(5, Vec::new());
            let (value, block_ids, _) = parts(&mut reordered);
            value.session.title = "Renamed".to_owned();
            *block_ids = Some(vec!["a".to_owned()]);
            assert!(state.apply(&mut reordered), "the block order changed");
            let mut back = delta(6, chat(vec![tool("t", "1", None)]));
            let (value, block_ids, _) = parts(&mut back);
            value.session.title = "Renamed".to_owned();
            *block_ids = Some(vec!["a".to_owned(), "t".to_owned()]);
            assert!(state.apply(&mut back));
            assert_eq!(parts(&mut back).2.len(), 1, "the subscriber lacks `t`");
        }
    }

    #[tokio::test]
    async fn a_stored_snapshot_is_the_encoded_snapshot() {
        use crate::store::SaveEvent;
        use minicode_platform::store::{ModuleSchema, Store};
        use minicode_protocol::sessions::{UnknownBlock, UserBlock};
        use minicode_transcript::apply::ChangedBlocks;

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            &dir.path().join("host.db"),
            &[
                ModuleSchema {
                    id: "backend",
                    schema: minicode_runtime::backend::SCHEMA,
                    migrations: &[],
                },
                ModuleSchema {
                    id: "sessions",
                    schema: crate::SCHEMA,
                    migrations: &[],
                },
            ],
        )
        .unwrap();
        let mut session = value("s", Vec::new());
        session.session.title = r#"{"role":"assistant","id":"x","text":""} "blocks":[]"#.to_owned();
        let unknown: Block = serde_json::from_value(serde_json::json!({
            "id": "f", "role": "future", "blocks": [], "text": "later"
        }))
        .unwrap();
        session.session.blocks = [
            Block::User(UserBlock {
                id: "u".to_owned(),
                text: "Run \"it\"\n\u{e9}\u{1F642}".to_owned(),
                ..UserBlock::default()
            }),
            Block::Reasoning(ReasoningBlock {
                id: "r".to_owned(),
                text: "Thinking".to_owned(),
                streaming: false,
            }),
            tool("t", "1\n2", None),
            tool("a", "ok", approval()),
            Block::Assistant(AssistantBlock {
                id: "s".to_owned(),
                text: "Done \\ \u{1F642}".to_owned(),
                streaming: true,
            }),
            serde_json::from_value(serde_json::json!({
                "role": "system", "id": "y", "text": "Compacted"
            }))
            .unwrap(),
            unknown,
        ]
        .into_iter()
        .map(Arc::new)
        .collect();
        assert!(matches!(
            &*session.session.blocks[6],
            Block::Unknown(UnknownBlock { .. })
        ));
        let saved = session.clone();
        SessionStore::write(&store, move |tx| {
            tx.execute(
                "INSERT INTO projects (id, cwd, name) VALUES ('p1', '/repo', 'repo')",
                [],
            )?;
            SessionStore::save(
                tx,
                &saved,
                None,
                &ChangedBlocks::default(),
                &SaveEvent::Changed,
                None,
            )
        })
        .await
        .unwrap();
        for view in [SessionView::Full, SessionView::Chat] {
            let outgoing = SessionStore::read(&store, move |conn| {
                SessionStore::outgoing(conn, "s", None, view, None)
            })
            .await
            .unwrap();
            let Outgoing::Stored(stored) = &outgoing else {
                panic!("expected a stored snapshot, got {outgoing:?}");
            };
            let mut expected = session.clone();
            expected.session.blocks = in_view(view, session.session.blocks.clone());
            let expected = SessionSync::Snapshot {
                value: expected,
                window: None,
            };
            assert_eq!(
                stored.to_json().unwrap(),
                serde_json::to_string(&expected).unwrap(),
                "{view:?}"
            );
            let decoded = SessionStore::read(&store, move |conn| {
                SessionStore::sync(conn, "s", None, view)
            })
            .await
            .unwrap();
            assert_eq!(decoded, expected, "{view:?}");
        }
    }

    #[test]
    fn a_cursor_reads_back_only_for_its_session_and_window() {
        let id = "0190f0c2-7d2a-7000-8000-000000000001";
        let full = |revision| Base {
            revision,
            first: None,
        };
        let read = |session: &str, cursor: &str| read_cursor(session, cursor, None);
        assert_eq!(read(id, &cursor(id, &full(42), None)), Some(full(42)));
        assert_eq!(read(id, &cursor(id, &full(0), None)), Some(full(0)));
        assert_eq!(read("another", &cursor(id, &full(42), None)), None);
        assert_eq!(read("a\"b", &cursor("a\"b", &full(7), None)), Some(full(7)));
        for unreadable in [
            String::new(),
            "not base64!".to_owned(),
            format!("{}=", cursor(id, &full(42), None)),
            URL_SAFE_NO_PAD.encode(format!("[\"{id}\",-1]")),
            URL_SAFE_NO_PAD.encode(format!("[\"{id}\",1.5]")),
            URL_SAFE_NO_PAD.encode(format!("{{\"{id}\":3}}")),
            URL_SAFE_NO_PAD.encode(format!("[\"{id}\"]")),
            URL_SAFE_NO_PAD.encode(format!("[\"{id}\",42]")),
            URL_SAFE_NO_PAD.encode(format!("[1,\"{id}\",42]")),
        ] {
            assert_eq!(read(id, &unreadable), None, "{unreadable:?}");
        }

        let ten = Some(SessionWindow { turns: 10 });
        let held = Base {
            revision: 9,
            first: Some("block \"7\"".to_owned()),
        };
        let windowed = cursor(id, &held, ten);
        assert_eq!(read_cursor(id, &windowed, ten), Some(held));
        assert_eq!(read_cursor(id, &windowed, None), None);
        assert_eq!(
            read_cursor(id, &windowed, Some(SessionWindow { turns: 20 })),
            None
        );
        assert_eq!(read_cursor("another", &windowed, ten), None);
        assert_eq!(read_cursor(id, &cursor(id, &full(9), None), ten), None);
        assert_eq!(
            read_cursor(id, &cursor(id, &full(9), ten), ten),
            Some(full(9)),
            "a window that held every block"
        );
    }
}
