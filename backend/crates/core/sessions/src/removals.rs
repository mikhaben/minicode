use minicode_kernel::LogCause;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Deserializer, Serialize};

use super::api::SessionEvents;
use super::decide::fields_changed;
use super::errors::SessionError;
use super::ports::{AgentLedger, Agents};
use super::store::{SaveEvent, SessionStore, publish_saved};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::checkpoint_files::open_seen;
use minicode_platform::fs::paths::expand_home;
use minicode_platform::fs::paths::{canonical_path, contains_path};
use minicode_platform::fs::write_atomic;
use minicode_platform::store::Store;
use minicode_platform::user_files::rename_no_replace;
use minicode_protocol::sessions::{ContextUsage, HostSession, QueueStatus};

const MARKER_PREFIX: &str = "minicode-removal-";

const TOKEN_BYTES: u64 = 36;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeIdentity {
    pub admin_dir: String,
    pub token: String,
}

impl WorktreeIdentity {
    pub fn staged_checkout(&self, path: &Path) -> Result<PathBuf, BackendError> {
        let parent = path
            .parent()
            .ok_or_else(|| malformed(path, "has no parent"))?;
        Ok(parent
            .join(format!(".{}", marker_name(&self.token)?))
            .join("checkout"))
    }

    pub async fn matches_staged(&self, path: &Path) -> Result<bool, BackendError> {
        let staged = self.staged_checkout(path)?;
        let (registered, identity) = (path.to_owned(), self.clone());
        tokio::task::spawn_blocking(move || {
            instance_at(&staged, &registered, &identity).map(|instance| instance == Instance::Same)
        })
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("the staged worktree check stopped: {error}"),
            )
        })?
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovalJournal {
    #[serde(deserialize_with = "present_identity")]
    pub identity: Option<WorktreeIdentity>,
    pub entries: Vec<RemovalJournalEntry>,
}

fn present_identity<'de, D>(deserializer: D) -> Result<Option<WorktreeIdentity>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::deserialize(deserializer)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instance {
    Same,
    Gone,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovalJournalEntry {
    pub id: String,
    pub cwd: String,
    pub worktree_cwd: Option<String>,
    pub branch: Option<String>,
    pub provider_session_id: Option<String>,
    pub provider_transcript: Option<String>,
    pub handoff_conversation: Option<String>,
    pub context: Option<ContextUsage>,
    pub queue_status: Option<QueueStatus>,
    pub detached_cwd: String,
}

pub(crate) fn detach(
    value: &HostSession,
    inside: bool,
    main: &str,
) -> (RemovalJournalEntry, HostSession) {
    let session = &value.session;
    let entry = RemovalJournalEntry {
        id: session.id.clone(),
        cwd: session.cwd.clone(),
        worktree_cwd: session.worktree_cwd.clone(),
        branch: session.branch.clone(),
        provider_session_id: session.provider_session_id.clone(),
        provider_transcript: session.provider_transcript.clone(),
        handoff_conversation: session
            .handoff
            .as_ref()
            .and_then(|handoff| handoff.conversation.clone()),
        context: session.context.clone(),
        queue_status: session.queue_status,
        detached_cwd: if inside {
            main.to_owned()
        } else {
            session.cwd.clone()
        },
    };
    let mut next = value.clone();
    next.revision += 1;
    let moved = &mut next.session;
    moved.cwd.clone_from(&entry.detached_cwd);
    moved.worktree_cwd = Some(
        session
            .worktree_cwd
            .clone()
            .filter(|cwd| !cwd.is_empty())
            .unwrap_or_else(|| session.cwd.clone()),
    );
    moved.worktree_removed = true;
    moved.branch = None;
    moved.provider_session_id = None;
    moved.provider_transcript = None;
    if let Some(handoff) = moved.handoff.as_mut() {
        handoff.conversation = None;
    }
    moved.context = None;
    moved.pending_question = None;
    moved.busy = false;
    if !moved.queued_messages.is_empty() {
        moved.queue_status = Some(QueueStatus::Paused);
    }
    (entry, next)
}

pub(crate) fn restored(current: &HostSession, entry: &RemovalJournalEntry) -> Option<HostSession> {
    let session = &current.session;
    let removed_from = entry.worktree_cwd.as_deref().unwrap_or(&entry.cwd);
    if !session.worktree_removed
        || session.cwd != entry.detached_cwd
        || session.worktree_cwd.as_deref() != Some(removed_from)
    {
        return None;
    }
    let mut next = current.clone();
    next.revision += 1;
    let back = &mut next.session;
    back.cwd.clone_from(&entry.cwd);
    back.worktree_cwd.clone_from(&entry.worktree_cwd);
    back.worktree_removed = false;
    back.branch.clone_from(&entry.branch);
    back.provider_session_id
        .clone_from(&entry.provider_session_id);
    back.provider_transcript
        .clone_from(&entry.provider_transcript);
    if let Some(handoff) = back.handoff.as_mut() {
        handoff.conversation.clone_from(&entry.handoff_conversation);
    }
    back.context.clone_from(&entry.context);
    if back.queue_status == Some(QueueStatus::Paused) {
        back.queue_status = entry.queue_status;
    }
    Some(next)
}

pub(crate) fn working_inside(path: &Path, cwd: &str, home: Option<&Path>) -> bool {
    let cwd = match home {
        Some(home) => expand_home(cwd, home),
        None => cwd.into(),
    };
    contains_path(path, &cwd)
}

pub(crate) fn vanished(path: &Path, main: &Path) -> bool {
    if path == main || !path.is_absolute() {
        return false;
    }
    let gone = matches!(fs::symlink_metadata(path), Err(error) if absent(&error));
    if !gone || !path.parent().is_some_and(Path::is_dir) {
        return false;
    }
    let Ok(admins) = fs::read_dir(main.join(".git").join("worktrees")) else {
        return false;
    };
    let link = path.join(".git");
    admins.flatten().any(|admin| {
        fs::read_to_string(admin.path().join("gitdir"))
            .is_ok_and(|gitdir| Path::new(gitdir.trim_end()) == link)
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "the removal's inputs, each its own"
)]
pub(crate) fn detach_in(
    tx: &Transaction<'_>,
    path: &Path,
    main: &str,
    home: Option<&Path>,
    identity: Option<&WorktreeIdentity>,
    expected: Option<&[String]>,
    now: i64,
    agents: Option<&dyn AgentLedger>,
) -> Result<Vec<(RemovalJournalEntry, HostSession)>, SessionError> {
    let inside: Vec<String> = SessionStore::working_folders(tx)?
        .into_iter()
        .filter(|(_, cwd)| working_inside(path, cwd, home))
        .map(|(id, _)| id)
        .collect();
    if let Some(expected) = expected {
        let (mut found, mut checked) = (inside.clone(), expected.to_vec());
        found.sort();
        checked.sort();
        if found != checked {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                "The sessions in this worktree changed while it was being removed; try again",
            )
            .with_reason("sessions_changed")
            .into());
        }
    }
    let mut moved = Vec::new();
    for id in inside {
        let Some(current) = SessionStore::find(tx, &id)? else {
            continue;
        };
        let inside = working_inside(path, &current.session.cwd, home);
        let (entry, next) = detach(&current, inside, main);
        SessionStore::save(
            tx,
            &next,
            Some(&current),
            &fields_changed(),
            &SaveEvent::Changed,
            agents,
        )?;
        moved.push((entry, next));
    }
    let journal = RemovalJournal {
        identity: identity.cloned(),
        entries: moved.iter().map(|(entry, _)| entry.clone()).collect(),
    };
    write_journal(tx, &path.to_string_lossy(), &journal, now)?;
    Ok(moved)
}

pub(crate) fn write_journal(
    tx: &Transaction<'_>,
    path: &str,
    journal: &RemovalJournal,
    now: i64,
) -> Result<(), SessionError> {
    let journal = serde_json::to_string(journal).map_err(|source| SessionError::Encode {
        what: format!("the removal journal of {path}"),
        source,
    })?;
    tx.prepare_cached(
        "INSERT INTO worktree_removals (path, journal, created_at) VALUES (?1, ?2, ?3)",
    )?
    .execute(params![path, journal, now])?;
    Ok(())
}

pub(crate) fn journals(conn: &Connection) -> Result<Vec<(String, RemovalJournal)>, SessionError> {
    let mut statement =
        conn.prepare_cached("SELECT path, journal FROM worktree_removals ORDER BY created_at")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut journals = Vec::new();
    for row in rows {
        let (path, journal) = row?;
        let journal = super::store::decode(&journal, || format!("the removal journal of {path}"))?;
        journals.push((path, journal));
    }
    Ok(journals)
}

pub(crate) fn journal(
    conn: &Connection,
    path: &str,
) -> Result<Option<RemovalJournal>, SessionError> {
    let journal: Option<String> = conn
        .prepare_cached("SELECT journal FROM worktree_removals WHERE path = ?1")?
        .query_row([path], |row| row.get(0))
        .optional()?;
    journal
        .map(|journal| super::store::decode(&journal, || format!("the removal journal of {path}")))
        .transpose()
}

pub(crate) fn finish_in(
    tx: &Transaction<'_>,
    path: &str,
    restore: &[RemovalJournalEntry],
    agents: Option<&dyn AgentLedger>,
) -> Result<Vec<HostSession>, SessionError> {
    let mut saved = Vec::new();
    for entry in restore {
        let Some(current) = SessionStore::find(tx, &entry.id)? else {
            continue;
        };
        if let Some(next) = restored(&current, entry) {
            SessionStore::save(
                tx,
                &next,
                Some(&current),
                &fields_changed(),
                &SaveEvent::Changed,
                agents,
            )?;
            saved.push(next);
        }
    }
    tx.prepare_cached("DELETE FROM worktree_removals WHERE path = ?1")?
        .execute([path])?;
    Ok(saved)
}

pub(crate) async fn reconcile(
    store: &Store,
    events: &SessionEvents,
    agents: &Agents,
) -> Result<(), BackendError> {
    for (path, journal) in SessionStore::read(store, journals).await? {
        let found = check(Path::new(&path), journal.identity.as_ref()).await?;
        let restore = if found == Instance::Same {
            journal.entries
        } else {
            Vec::new()
        };
        let (finished, agents) = (path.clone(), agents.clone());
        let saved = SessionStore::write(store, move |tx| {
            finish_in(tx, &finished, &restore, agents.as_deref())
        })
        .await?;
        for value in &saved {
            publish_saved(events, value);
        }
        if let (Instance::Same, Some(identity)) = (found, journal.identity) {
            forget_marker(identity).await;
        }
    }
    Ok(())
}

pub async fn check(
    path: &Path,
    identity: Option<&WorktreeIdentity>,
) -> Result<Instance, BackendError> {
    let Some(identity) = identity else {
        return Ok(Instance::Gone);
    };
    let (checked, named) = (path.to_owned(), identity.clone());
    let found = tokio::task::spawn_blocking(move || recover_staged(&checked, &named))
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("the removal check of {} stopped: {error}", path.display()),
            )
        })?;
    found.map_err(|error| {
        BackendError::new(
            error.code,
            format!(
                "cannot tell whether worktree {} is the one its removal journal names, so its \
                 sessions stay as they are: {}",
                path.display(),
                error.message
            ),
        )
    })
}

pub async fn mark(path: &Path, admin: &Path) -> Result<WorktreeIdentity, BackendError> {
    let (path, admin) = (path.to_owned(), admin.to_owned());
    tokio::task::spawn_blocking(move || mark_instance(&path, &admin))
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("marking the worktree stopped: {error}"),
            )
        })?
}

pub async fn forget_marker(identity: WorktreeIdentity) {
    let removed = tokio::task::spawn_blocking(move || {
        let marker = Path::new(&identity.admin_dir)
            .join(marker_name(&identity.token).map_err(|error| error.cause())?);
        match fs::remove_file(&marker) {
            Err(error) if !absent(&error) => Err(error.cause()),
            _ => Ok(()),
        }
    })
    .await;
    if let Ok(Err(error)) = removed {
        tracing::warn!(
            error_kind = %error,
            event = "worktrees.remove",
            subsystem = "sessions",
            outcome = "error",
            "a settled removal's token stays"
        );
    }
}

pub(crate) fn instance(path: &Path, identity: &WorktreeIdentity) -> Result<Instance, BackendError> {
    instance_at(path, path, identity)
}

fn recover_staged(path: &Path, identity: &WorktreeIdentity) -> Result<Instance, BackendError> {
    let staged = identity.staged_checkout(path)?;
    if present(&staged)?.is_none() {
        return instance(path, identity);
    }
    if instance_at(&staged, path, identity)? == Instance::Same {
        match rename_no_replace(&staged, path) {
            Ok(()) => {
                if let Some(parent) = staged.parent() {
                    let _ = fs::remove_dir(parent);
                }
                return instance(path, identity);
            }
            Err(error) => tracing::warn!(
                event = "worktrees.remove",
                subsystem = "sessions",
                outcome = "error",
                error_kind = %error.cause(),
                "The interrupted worktree removal kept its checkout at {}: {error}",
                staged.display()
            ),
        }
    }
    Ok(Instance::Other)
}

fn instance_at(
    path: &Path,
    registered: &Path,
    identity: &WorktreeIdentity,
) -> Result<Instance, BackendError> {
    let marker_name = marker_name(&identity.token)?;
    let admin = match link_at(path, registered)? {
        Link::Gone => return Ok(Instance::Gone),
        Link::Other => return Ok(Instance::Other),
        Link::Linked(admin) => admin,
    };
    if admin != Path::new(&identity.admin_dir) {
        return Ok(Instance::Other);
    }
    let marker = admin.join(marker_name);
    let Some(meta) = present(&marker)? else {
        return Ok(Instance::Other);
    };
    let mut token = Vec::new();
    identity_file(&marker, &meta)?
        .take(TOKEN_BYTES + 1)
        .read_to_end(&mut token)
        .map_err(|error| unreadable(&marker, &error))?;
    if token == identity.token.as_bytes() {
        Ok(Instance::Same)
    } else {
        Err(malformed(&marker, "holds another removal's token"))
    }
}

fn mark_instance(path: &Path, admin: &Path) -> Result<WorktreeIdentity, BackendError> {
    let reported = canonical(admin)?.ok_or_else(|| malformed(admin, "is missing"))?;
    let not_linked = || {
        BackendError::new(
            ErrorCode::Internal,
            format!(
                "worktree {} and its Git admin dir {} don't link to each other",
                path.display(),
                admin.display()
            ),
        )
    };
    let Link::Linked(linked) = link(path)? else {
        return Err(not_linked());
    };
    if linked != reported {
        return Err(not_linked());
    }
    let admin_dir = linked
        .to_str()
        .ok_or_else(|| malformed(&linked, "isn't valid UTF-8"))?
        .to_owned();
    let token = uuid::Uuid::new_v4().to_string();
    let marker = linked.join(marker_name(&token)?);
    write_atomic(&marker, token.as_bytes()).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot write {}: {error}", marker.display()),
        )
    })?;
    Ok(WorktreeIdentity { admin_dir, token })
}

fn marker_name(token: &str) -> Result<String, BackendError> {
    match uuid::Uuid::parse_str(token) {
        Ok(parsed) if parsed.hyphenated().to_string() == token => {
            Ok(format!("{MARKER_PREFIX}{token}"))
        }
        _ => Err(BackendError::new(
            ErrorCode::Internal,
            format!("the removal token {token:?} isn't a UUID, so it names no token file"),
        )),
    }
}

enum Link {
    Gone,
    Other,
    Linked(PathBuf),
}

fn link(path: &Path) -> Result<Link, BackendError> {
    link_at(path, path)
}

fn link_at(path: &Path, registered: &Path) -> Result<Link, BackendError> {
    let dot_git = path.join(".git");
    let Some(meta) = present(&dot_git)? else {
        return Ok(Link::Gone);
    };
    if meta.is_dir() {
        return Ok(Link::Other);
    }
    let text = read_text(&dot_git, &meta)?;
    let target = text
        .strip_prefix("gitdir: ")
        .map(str::trim_end)
        .filter(|target| !target.is_empty() && !target.contains('\n'))
        .ok_or_else(|| malformed(&dot_git, "isn't a `gitdir:` link"))?;
    let admin = registered.join(target);
    let admin = if path == registered {
        admin
    } else {
        canonical_path(&admin)
    };
    let Some(admin) = canonical(&admin)? else {
        return Ok(Link::Other);
    };
    let back = admin.join("gitdir");
    let Some(meta) = present(&back)? else {
        return Ok(Link::Other);
    };
    let text = read_text(&back, &meta)?;
    let linked = text.trim_end();
    if linked.is_empty() || linked.contains('\n') {
        return Err(malformed(&back, "isn't a path"));
    }
    let matches = if path == registered {
        matches!((canonical(&admin.join(linked))?, canonical(&dot_git)?), (Some(linked), Some(here)) if linked == here)
    } else {
        canonical_path(&admin.join(linked)) == canonical_path(&registered.join(".git"))
    };
    Ok(if matches {
        Link::Linked(admin)
    } else {
        Link::Other
    })
}

fn present(path: &Path) -> Result<Option<fs::Metadata>, BackendError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if absent(&error) => Ok(None),
        Err(error) => Err(unreadable(path, &error)),
    }
}

fn identity_file(path: &Path, meta: &fs::Metadata) -> Result<fs::File, BackendError> {
    if !meta.is_file() {
        return Err(malformed(path, "isn't a regular file"));
    }
    open_seen(path, meta, false)
        .map_err(|error| unreadable(path, &error))?
        .ok_or_else(|| malformed(path, "changed while it was read"))
}

fn read_text(path: &Path, meta: &fs::Metadata) -> Result<String, BackendError> {
    let mut text = String::new();
    identity_file(path, meta)?
        .read_to_string(&mut text)
        .map_err(|error| unreadable(path, &error))?;
    Ok(text)
}

fn canonical(path: &Path) -> Result<Option<PathBuf>, BackendError> {
    match fs::canonicalize(path) {
        Ok(path) => Ok(Some(path)),
        Err(error) if absent(&error) => Ok(None),
        Err(error) => Err(unreadable(path, &error)),
    }
}

fn absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn unreadable(path: &Path, error: &io::Error) -> BackendError {
    BackendError::new(
        ErrorCode::Internal,
        format!("cannot read {}: {error}", path.display()),
    )
}

fn malformed(path: &Path, what: &str) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("{} {what}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::fixtures::value;
    use minicode_protocol::sessions::QueuedMessage;

    fn in_worktree() -> HostSession {
        let mut value = value("s", Vec::new());
        value.session.cwd = "/wt".into();
        value.session.branch = Some("feature".into());
        value.session.provider_session_id = Some("thread".into());
        value.session.provider_transcript = Some("/transcripts/thread.jsonl".into());
        value.session.handoff = Some(minicode_protocol::sessions::SessionHandoff {
            from: minicode_integrations::pi::ID,
            model: "model".into(),
            conversation: Some("previous-thread".into()),
            transcript: Some("/transcripts/previous.jsonl".into()),
            reason: Default::default(),
        });
        value.session.context = Some(ContextUsage {
            used: 12,
            window: Some(100),
        });
        value.session.busy = true;
        value
    }

    #[test]
    fn a_detached_session_comes_back_only_while_still_as_detached() {
        let before = in_worktree();
        let (entry, moved) = detach(&before, true, "/repo");
        assert_eq!(moved.revision, before.revision + 1);
        assert_eq!(moved.updated_at, before.updated_at);
        let session = &moved.session;
        assert_eq!(
            (session.cwd.as_str(), session.worktree_cwd.as_deref()),
            ("/repo", Some("/wt"))
        );
        assert!(session.worktree_removed && !session.busy);
        assert!(session.provider_transcript.is_none());
        assert!(session.handoff.as_ref().unwrap().conversation.is_none());
        assert_eq!(
            (
                &session.branch,
                &session.provider_session_id,
                &session.context
            ),
            (&None, &None, &None)
        );

        let back = restored(&moved, &entry).unwrap();
        assert_eq!(back.revision, moved.revision + 1);
        let mut expected = before.session.clone();
        expected.busy = false;
        assert_eq!(back.session, expected);
        let persisted: RemovalJournalEntry =
            serde_json::from_slice(&serde_json::to_vec(&entry).unwrap()).unwrap();
        assert_eq!(restored(&moved, &persisted).unwrap().session, expected);

        let mut reattached = moved.clone();
        reattached.session.worktree_removed = false;
        assert_eq!(restored(&reattached, &entry), None);
        let mut elsewhere = moved.clone();
        elsewhere.session.cwd = "/other".into();
        assert_eq!(restored(&elsewhere, &entry), None);

        let mut shared = before.clone();
        shared.session.cwd = "/repo".into();
        shared.session.worktree_cwd = Some("/wt".into());
        let (entry, moved) = detach(&shared, false, "/repo");
        assert_eq!(entry.detached_cwd, "/repo");
        assert_eq!(moved.session.worktree_cwd.as_deref(), Some("/wt"));
        assert_eq!(
            restored(&moved, &entry)
                .unwrap()
                .session
                .worktree_cwd
                .as_deref(),
            Some("/wt")
        );
    }

    #[test]
    fn a_removal_pauses_only_a_waiting_queue_and_its_restore_lifts_that_pause() {
        let (_, moved) = detach(&in_worktree(), true, "/repo");
        assert_eq!(moved.session.queue_status, None);

        let mut waiting = in_worktree();
        waiting.session.queued_messages = vec![QueuedMessage {
            id: "q".into(),
            text: "Next".into(),
            attachments: Vec::new(),
            note_card: None,
            ci_context: None,
            follow_up: None,
            ..QueuedMessage::default()
        }];
        waiting.session.queue_status = Some(QueueStatus::Active);
        let (entry, moved) = detach(&waiting, true, "/repo");
        assert_eq!(moved.session.queue_status, Some(QueueStatus::Paused));
        let back = restored(&moved, &entry).unwrap();
        assert_eq!(back.session.queue_status, Some(QueueStatus::Active));
    }

    fn linked(root: &Path, name: &str, relative: bool) -> (PathBuf, PathBuf) {
        let tree = root.join("tree");
        let admin = root.join("admin").join(name);
        fs::create_dir_all(&tree).unwrap();
        fs::create_dir_all(&admin).unwrap();
        let (forward, back) = if relative {
            (format!("../admin/{name}"), "../../tree/.git".to_owned())
        } else {
            (
                admin.display().to_string(),
                tree.join(".git").display().to_string(),
            )
        };
        fs::write(tree.join(".git"), format!("gitdir: {forward}\n")).unwrap();
        fs::write(admin.join("gitdir"), format!("{back}\n")).unwrap();
        (tree, admin)
    }

    fn root(dir: &tempfile::TempDir) -> PathBuf {
        fs::canonicalize(dir.path()).unwrap()
    }

    fn token_file(admin: &Path, identity: &WorktreeIdentity) -> PathBuf {
        admin.join(marker_name(&identity.token).unwrap())
    }

    fn token_files(dir: &Path) -> usize {
        fs::read_dir(dir)
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(MARKER_PREFIX)
            })
            .count()
    }

    #[test]
    fn only_the_marked_instance_linked_both_ways_is_the_same() {
        for relative in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (tree, admin) = linked(&root(&dir), "wt", relative);
            let identity = mark_instance(&tree, &admin).unwrap();
            assert_eq!(Path::new(&identity.admin_dir), admin);
            assert_eq!(identity.token.len() as u64, TOKEN_BYTES);
            assert_eq!(instance(&tree, &identity).unwrap(), Instance::Same);

            fs::remove_file(token_file(&admin, &identity)).unwrap();
            assert_eq!(instance(&tree, &identity).unwrap(), Instance::Other);
            fs::remove_file(tree.join(".git")).unwrap();
            assert_eq!(instance(&tree, &identity).unwrap(), Instance::Gone);
        }
    }

    #[test]
    fn a_new_association_at_the_path_is_another_instance() {
        let dir = tempfile::tempdir().unwrap();
        let root = root(&dir);
        let (tree, old) = linked(&root, "wt", false);
        let identity = mark_instance(&tree, &old).unwrap();
        linked(&root, "wt1", false);
        assert!(token_file(&old, &identity).exists());
        assert_eq!(instance(&tree, &identity).unwrap(), Instance::Other);

        let elsewhere = root.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::write(elsewhere.join(".git"), "gitdir: x\n").unwrap();
        fs::write(tree.join(".git"), format!("gitdir: {}\n", old.display())).unwrap();
        fs::write(
            old.join("gitdir"),
            format!("{}\n", elsewhere.join(".git").display()),
        )
        .unwrap();
        assert_eq!(instance(&tree, &identity).unwrap(), Instance::Other);

        fs::remove_file(tree.join(".git")).unwrap();
        fs::create_dir(tree.join(".git")).unwrap();
        assert_eq!(instance(&tree, &identity).unwrap(), Instance::Other);
    }

    #[test]
    fn an_identity_that_cannot_be_read_fails_naming_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = root(&dir);
        let (tree, admin) = linked(&root, "wt", false);
        let identity = mark_instance(&tree, &admin).unwrap();
        let fails = |worktree: &Path, file: &Path| {
            let error = instance(worktree, &identity).unwrap_err();
            assert_eq!(error.code, ErrorCode::Internal);
            assert!(
                error.message.contains(&file.display().to_string()),
                "{}",
                error.message
            );
        };

        let marker = token_file(&admin, &identity);
        fs::write(&marker, "x".repeat(36)).unwrap();
        fails(&tree, &marker);
        let kept = root.join("kept");
        fs::write(&kept, &identity.token).unwrap();
        fs::remove_file(&marker).unwrap();
        std::os::unix::fs::symlink(&kept, &marker).unwrap();
        fails(&tree, &marker);
        fs::remove_file(&marker).unwrap();
        fs::write(&marker, &identity.token).unwrap();
        assert_eq!(instance(&tree, &identity).unwrap(), Instance::Same);

        let dot_git = tree.join(".git");
        fs::write(&dot_git, "not a link\n").unwrap();
        fails(&tree, &dot_git);
        fs::remove_file(&dot_git).unwrap();
        std::os::unix::fs::symlink(&admin, &dot_git).unwrap();
        fails(&tree, &dot_git);

        let looped = root.join("loop");
        std::os::unix::fs::symlink(&looped, &looped).unwrap();
        fails(&looped, &looped);
    }

    #[test]
    fn a_worktree_is_marked_only_while_it_and_its_admin_dir_link_both_ways() {
        let dir = tempfile::tempdir().unwrap();
        let root = root(&dir);
        let (tree, admin) = linked(&root, "wt", false);
        fs::write(
            admin.join("gitdir"),
            format!("{}\n", root.join("other/.git").display()),
        )
        .unwrap();
        assert!(mark_instance(&tree, &admin).is_err());
        assert_eq!(token_files(&admin), 0);

        let (tree, admin) = linked(&root, "wt", false);
        let named = root.join("named");
        fs::create_dir(&named).unwrap();
        assert!(mark_instance(&tree, &named).is_err());
        assert_eq!(token_files(&admin) + token_files(&named), 0);
    }

    #[tokio::test]
    async fn each_journal_keeps_its_own_token_file_and_only_a_uuid_names_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = root(&dir);
        let (tree, admin) = linked(&root, "wt", false);
        let first = mark_instance(&tree, &admin).unwrap();
        let second = mark_instance(&tree, &admin).unwrap();
        assert_ne!(first.token, second.token);
        assert_eq!(token_files(&admin), 2);
        assert_eq!(instance(&tree, &second).unwrap(), Instance::Same);
        forget_marker(second.clone()).await;
        assert_eq!(instance(&tree, &second).unwrap(), Instance::Other);
        assert_eq!(instance(&tree, &first).unwrap(), Instance::Same);

        let escaping = WorktreeIdentity {
            admin_dir: admin.display().to_string(),
            token: "../../tree/.git".to_owned(),
        };
        assert!(instance(&tree, &escaping).is_err());
        forget_marker(escaping).await;
        assert!(tree.join(".git").exists());
        let uppercase = WorktreeIdentity {
            token: "A0000000-0000-4000-8000-000000000000".to_owned(),
            ..first.clone()
        };
        assert!(instance(&tree, &uppercase).is_err());
    }

    #[test]
    fn a_journal_without_an_instance_is_told_apart() {
        let entry = detach(&in_worktree(), true, "/repo").0;
        let journal = RemovalJournal {
            identity: Some(WorktreeIdentity {
                admin_dir: "/repo/.git/worktrees/wt".to_owned(),
                token: "token".to_owned(),
            }),
            entries: vec![entry.clone()],
        };
        let stored: RemovalJournal =
            serde_json::from_str(&serde_json::to_string(&journal).unwrap()).unwrap();
        assert_eq!(stored, journal);

        let absent = RemovalJournal {
            identity: None,
            entries: vec![entry.clone()],
        };
        let written = serde_json::to_string(&absent).unwrap();
        assert!(written.contains("\"identity\":null"), "{written}");
        let stored: RemovalJournal =
            crate::store::decode(&written, || "absent".to_owned()).unwrap();
        assert_eq!(stored, absent);
        let entries = serde_json::to_string(&vec![entry.clone()]).unwrap();
        let omitted = format!("{{\"entries\":{entries}}}");
        let decoded: Result<RemovalJournal, _> =
            crate::store::decode(&omitted, || "omitted".to_owned());
        assert!(decoded.is_err(), "{omitted} decoded as {decoded:?}");
    }
}
