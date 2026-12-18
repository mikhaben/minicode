//! Skills and commands (part 4 task 6.1; behavior `MC/host/modules/context/{skills,commands}.ts`),
//! notes, MCP servers and Claude's shell history (task 6.2; `MC/host/modules/context/{notes,mcp,
//! nativeHistory}.ts`).
//!
//! Skills are the `SKILL.md` folders Claude Code, Codex, OpenCode and Pi load, each from the
//! folders its own discovery reads, and from enabled Claude plugins. A file reached through
//! several folders or links is one skill naming every harness that loads it. The list stops at
//! 300 skills (`max_skills`, Node's value) and then says `truncated`. An unknown session or
//! project is `not_found`.
//!
//! Turns are prepared in process before they reach the harness (`@file` legend, `@note/<slug>`
//! and `/skill` bodies); no client calls a preparation method.
//!
//! A note's id and a provider session id match `[A-Za-z0-9_-]+` (`bad_request` otherwise). Note
//! images are blobs the note owns; a client reads one with `blobs.read`, never by a path.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::automations::Acknowledged;
use super::common::{AppId, HarnessId};
use super::traits::{Attrs, Method, Topic, TopicKind};

/// Where a skill was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SkillScope {
    /// Under the project's folder, or a Claude plugin installed for it.
    Project,
    /// Under the home folder.
    User,
    #[serde(other)]
    Unknown,
}

/// A skill: a folder holding `SKILL.md` (or `skill.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    /// The frontmatter's `name`, else the folder's name made a slug; a Claude plugin's skill is
    /// `<plugin>:<name>`.
    pub name: String,
    pub description: String,
    /// The skill file.
    pub path: String,
    pub scope: SkillScope,
    /// The harnesses whose own discovery loads this file, in registration order.
    pub harnesses: Vec<HarnessId>,
}

/// The skills a folder sees, sorted by name; two files of one name are two skills.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillList {
    pub skills: Vec<Skill>,
    /// More than `maxSkills` skills were found; the first ones found are listed.
    pub truncated: bool,
    /// The most skills listed, given when `truncated`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_skills: Option<u64>,
}

/// `skills`: the skills of a project's folder, or of the home folder without `projectId`, whole,
/// read as the topic opens. A list that fails refuses the subscription instead of sending a
/// partial one.
pub struct SkillsTopic;

impl Topic for SkillsTopic {
    const NAME: &'static str = "skills";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SkillsTopicParams;
    type Snapshot = SkillList;
    type Event = SkillList;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillsTopicParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
}

/// What a command is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CommandKind {
    /// A skill file.
    File,
    /// A command the harness itself runs.
    Native,
    /// A command the app handles.
    App,
    #[serde(other)]
    Unknown,
}

/// One entry of the `/` picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    pub name: String,
    pub description: String,
    /// What follows the `/` when the command is picked.
    pub invocation: String,
    /// `minicode`, or the session's harness id.
    pub source: String,
    pub kind: CommandKind,
    /// A skill's file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Where a skill was found; absent for the app's and the harness's own commands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<SkillScope>,
    /// What a native command takes after its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_hint: Option<String>,
}

/// `commands.list`: the commands a session's composer offers: the app's own, then the harness's
/// native commands where it has them (Pi), else the skills of the session's folder that its
/// harness loads; a skill named like an app command is left out.
pub struct CommandsList;

impl Method for CommandsList {
    const NAME: &'static str = "commands.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = CommandsListParams;
    type Result = Vec<Command>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CommandsListParams {
    #[schemars(length(min = 1))]
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// A note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: String,
    /// Unique; what `@note/<slug>` names in a prompt.
    pub slug: String,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<String>,
    /// The block of the source session the note was saved from; only with `sourceSessionId`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_block_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_cwd: Option<String>,
    /// Absent for a note on the machine, for all its projects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<NoteScope>,
    /// In ms since the Unix epoch.
    pub created_at: i64,
    /// Unchanged by a write that changes only `sourceCwd`.
    pub updated_at: i64,
}

/// A note as a client writes it. The title is trimmed to 200 characters, or `Untitled`; CRLF
/// becomes LF. A body over 1,000,000 UTF-8 bytes fails `limit_exceeded` (`note_body_bytes`).
///
/// `sourceSessionId` and `sourceBlockId` are kept from the first write; a later write's are
/// ignored. `sourceBlockId` needs `sourceSessionId` and is not empty, else `bad_request` with
/// reason `note_source_incomplete`; it has at most 128 characters (`note_source_block_chars`). A
/// new note for a block another note was saved from fails `conflict` with reason
/// `note_source_taken`, naming that note. `scope` replaces the note's scope when given and keeps
/// it when absent; a new note without one is on the machine. A project scope names a project of
/// this machine, else `not_found` with reason `unknown_project`; `{kind: "unknown"}` fails
/// `bad_request` with reason `unknown_note_scope`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NoteUpsert {
    #[schemars(pattern(r"^[A-Za-z0-9_-]+$"))]
    pub id: String,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_block_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<NoteScope>,
    /// The title is final, as when its field loses focus: a note whose slug is still the
    /// `untitled` it was created with takes one from this title, once.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub finalize_slug: bool,
}

/// Where a note applies: the whole machine, or one of its projects.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NoteScope {
    /// Every project of the machine.
    Machine,
    /// One project.
    #[serde(rename_all = "camelCase")]
    Project { project_id: String },
    /// A scope from a newer peer.
    #[serde(other)]
    Unknown,
}

/// `notes.list`: the notes, most recently updated first: every note, or with `sourceSessionId`
/// those saved from that session, and with `projectId` the machine's notes and that project's.
pub struct NotesList;

impl Method for NotesList {
    const NAME: &'static str = "notes.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NotesListParams;
    type Result = Vec<Note>;
}

/// The filters of `notes.list`; the `notes.revision` topic ignores them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotesListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
}

/// One note's id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NoteIdParams {
    #[schemars(pattern(r"^[A-Za-z0-9_-]+$"))]
    pub id: String,
}

/// `notes.upsert`: creates the note under its id, or rewrites it; returns it as saved. A new
/// note's slug comes from its title: lower-case letters and digits, other runs one `-`, at most
/// 48 characters, `note` when nothing is left; a slug in use gets `-2`, `-3`… and after 1,000
/// tries `-<ms>`. Every write advances `notes.revision`.
pub struct NotesUpsert;

impl Method for NotesUpsert {
    const NAME: &'static str = "notes.upsert";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NotesUpsertParams;
    type Result = Note;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotesUpsertParams {
    pub note: NoteUpsert,
}

/// `notes.delete`: removes the note and the images it owns. A note that isn't there reads
/// `deleted: false`.
pub struct NotesDelete;

impl Method for NotesDelete {
    const NAME: &'static str = "notes.delete";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NoteIdParams;
    type Result = NoteDeleted;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NoteDeleted {
    pub id: String,
    pub deleted: bool,
}

/// `notes.saveImage`: makes an image the note's, from exactly one of `path`, an absolute host
/// path (or one starting with `~`) to a regular file, and `blobId`, an uploaded blob. A PNG,
/// JPG, GIF, WebP or SVG by its name's extension, at most 20 MiB (`note_image_bytes`). The note
/// need not be saved yet: an image added before its first `notes.upsert` belongs to its id, and
/// `notes.delete` of that id removes it. Returns the name to show and `ref`, `blob:<blobId>`, for
/// the note's Markdown; the bytes are read with `blobs.read`.
pub struct NotesSaveImage;

impl Method for NotesSaveImage {
    const NAME: &'static str = "notes.saveImage";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NotesSaveImageParams;
    type Result = NoteImage;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotesSaveImageParams {
    #[schemars(pattern(r"^[A-Za-z0-9_-]+$"))]
    pub note_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob_id: Option<String>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NoteImage {
    /// The image's file name as given.
    pub name: String,
    /// `blob:<blobId>`.
    #[serde(rename = "ref")]
    pub reference: String,
}

/// `notes.revision`: a number every note write advances, whoever wrote it, so an open notes view
/// reloads. It starts again with each daemon start; a subscriber compares it within one
/// subscription only.
pub struct NotesRevisionTopic;

impl Topic for NotesRevisionTopic {
    const NAME: &'static str = "notes.revision";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NotesListParams;
    type Snapshot = NotesRevision;
    type Event = NotesRevision;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NotesRevision {
    pub revision: u64,
}

/// An MCP server a config file lists. It carries no credential: no command line, environment,
/// header or URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpConnection {
    /// The harness whose config lists it (D75).
    pub provider: HarnessId,
    pub name: String,
    /// `user`, `project` or `local` (Claude's per-project entries in `~/.claude.json`).
    pub scope: String,
    pub config_path: String,
    /// The entry's `type`, else `http` for one with a URL, else `stdio`.
    pub transport: String,
    pub enabled: bool,
}

/// An MCP server on the `mcp` topic: its config row and, for a Claude server `claude mcp list`
/// named, its health.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpServer {
    #[serde(flatten)]
    pub connection: McpConnection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<McpHealth>,
}

/// How a server's connection stands, as `claude mcp list` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum McpHealthState {
    Connected,
    /// The server needs the user to sign in, in the harness.
    NeedsAuth,
    /// Claude couldn't connect, hit an error connecting, or connected but couldn't list the
    /// server's tools.
    Failed,
    /// A project's server waiting for the user to approve it in Claude.
    Pending,
    /// The user turned the server off for this folder in Claude's `/mcp`.
    Disabled,
    /// The server lacks configuration Claude needs before it can connect.
    NotConfigured,
    /// A status the daemon doesn't classify; `status` says it.
    #[serde(other)]
    Unknown,
}

/// A server's health: its state, and the status as Claude printed it, with the reason Claude
/// gave after it ("✔ Connected", "✘ Failed to connect — HTTP 404").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpHealth {
    pub state: McpHealthState,
    pub status: String,
}

/// The `mcp` topic's value: the servers the config files list, sorted by provider, name, scope
/// and path, each Claude server with its health, then the servers Claude reports that no config
/// file lists (scope `local`, no `configPath`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpServers {
    pub servers: Vec<McpServer>,
    /// When the health shown was read, in milliseconds since the Unix epoch; absent before the
    /// first read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<i64>,
    /// Why the last health read failed; the health shown, if any, is an earlier read's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_error: Option<String>,
}

/// `mcp {cwd}`: the MCP servers Claude Code, Codex and OpenCode see from `cwd`, at once: each
/// user config, then each folder from `cwd` up, stopping below the home folder, at a folder
/// holding `.git`, or at the root, read as the topic opens (unreadable files are skipped), with
/// the folder's last health read. Then again after each health read or rediscovery. The daemon
/// reads Claude's health with `claude mcp list` in the background, one folder at a time and
/// never while a request waits: when a session's turn starts in the folder, when the topic opens,
/// when the servers found change, and every 15 minutes while the topic has a subscriber, each
/// only when the last read is older than 15 minutes or was for other servers; and on
/// `mcp.refresh`.
pub struct McpTopic;

impl Topic for McpTopic {
    const NAME: &'static str = "mcp";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = McpCwdParams;
    type Snapshot = McpServers;
    type Event = McpServers;
}

/// `mcp.refresh {cwd}`: reads `cwd`'s config files and Claude's health of its servers again,
/// whatever the last read's age, and answers at once; the `mcp` topic carries the result. The
/// read waits for one running for another folder; a refresh while one runs for `cwd` reads again
/// after it.
pub struct McpRefresh;

impl Method for McpRefresh {
    const NAME: &'static str = "mcp.refresh";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = McpCwdParams;
    type Result = Acknowledged;
}

/// One project folder: absolute, or starting with `~`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpCwdParams {
    #[schemars(length(min = 1))]
    pub cwd: String,
}

/// `history.claudeShellCommands`: the shell command each of `toolIds` ran in Claude
/// conversation `providerSessionId`, by tool id, read from that conversation's file in Claude's
/// folder. An id the conversation doesn't show as a `Bash` call is left out.
pub struct HistoryClaudeShellCommands;

impl Method for HistoryClaudeShellCommands {
    const NAME: &'static str = "history.claudeShellCommands";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = HistoryClaudeShellCommandsParams;
    type Result = BTreeMap<String, String>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HistoryClaudeShellCommandsParams {
    #[schemars(pattern(r"^[A-Za-z0-9_-]+$"))]
    pub provider_session_id: String,
    pub tool_ids: Vec<String>,
}
