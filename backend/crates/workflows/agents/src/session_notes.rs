use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use uuid::Uuid;

use crate::actions::from_backend;
use crate::contract::AgentFailure;
use crate::service::{AgentService, text, to_value};
use crate::store::{AgentStore, ChangedNote, NewSessionNote};
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::StoreError;
use minicode_protocol::agent::AgentErrorCode;
use minicode_protocol::session_notes::{
    SessionNote, SessionNoteAction, SessionNoteKind, SessionNoteResolver, SessionNoteState,
    SessionNotesChangedTopic, SessionNotesRespondParams, SessionNotesView,
};
use minicode_protocol::{AppId, EndReason};
use minicode_runtime::{
    CallContext, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params,
};
use minicode_sessions::agents::grants::TurnGrant;
use minicode_sessions::media::AnswerFiles;

const TEXT_CHARS: usize = 1000;
const OPEN_NOTES: u64 = 20;
const MIN_CHOICES: usize = 2;
const CHOICES: usize = 4;
const CHOICE_CHARS: usize = 80;
const QUOTE_CHARS: usize = 512;

fn too_long(name: &'static str, limit: u64, actual: u64, sentence: &str) -> BackendError {
    BackendError::limit(
        LimitExceeded {
            name,
            limit,
            actual,
        },
        sentence,
    )
}

fn bounded_text(raw: &str, what: &str) -> Result<String, BackendError> {
    let text = raw.trim();
    let chars = text.chars().count();
    if chars > TEXT_CHARS {
        return Err(too_long(
            "session_note_text_chars",
            TEXT_CHARS as u64,
            chars as u64,
            &format!("The {what} is too long."),
        ));
    }
    Ok(text.to_owned())
}

fn choices(input: &Map<String, Value>) -> Result<Vec<String>, BackendError> {
    let listed = input
        .get("choices")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if listed.len() < MIN_CHOICES {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "An async question needs {MIN_CHOICES} to {CHOICES} --choices. Ask one thing per \
                 question: split several picks into several questions, and ask an open question \
                 in your reply instead. Example: minicode-cli sticky async-ask --prompt 'Keep the \
                 CSV export?' --choices '[\"Keep it\",\"Drop it\"]'"
            ),
        ));
    }
    if listed.len() > CHOICES {
        return Err(too_long(
            "session_note_choices",
            CHOICES as u64,
            listed.len() as u64,
            "A question takes fewer choices.",
        ));
    }
    let mut kept = Vec::with_capacity(listed.len());
    for choice in listed.iter().filter_map(Value::as_str).map(str::trim) {
        let chars = choice.chars().count();
        if chars == 0 {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "A choice needs text.",
            ));
        }
        if chars > CHOICE_CHARS {
            return Err(too_long(
                "session_note_choice_chars",
                CHOICE_CHARS as u64,
                chars as u64,
                "A choice is too long.",
            ));
        }
        kept.push(choice.to_owned());
    }
    Ok(kept)
}

fn quote(text: &str) -> String {
    if text.chars().count() <= QUOTE_CHARS {
        return text.to_owned();
    }
    let cut: String = text.chars().take(QUOTE_CHARS).collect();
    format!("{cut}…")
}

fn response_message(note: &SessionNote, text: &str, paths: &str) -> String {
    let id = &note.id;
    let asked = quote(&note.text);
    let text = &[text, paths]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if text.contains('\n') || !paths.is_empty() {
        format!("Async ask {id} answered:\n{text}\n\nYou asked: {asked}")
    } else {
        format!("Async ask {id} answered: {text}\n\nYou asked: {asked}")
    }
}

fn postponed_message(note: &SessionNote) -> String {
    format!(
        "Async ask {} postponed: the user will answer later. Keep going without it.\n\n\
         You asked: {}",
        note.id,
        quote(&note.text)
    )
}

fn answer_text(note: &SessionNote, picks: &[String], words: &str) -> Result<String, BackendError> {
    let offered = note.choices.as_deref().unwrap_or_default();
    let mut kept: Vec<&str> = Vec::with_capacity(picks.len());
    for pick in picks.iter().map(|pick| pick.trim()) {
        if !offered.iter().any(|choice| choice == pick) {
            return Err(wrong_action(&format!(
                "\"{pick}\" isn't one of the question's choices."
            )));
        }
        if !kept.contains(&pick) {
            kept.push(pick);
        }
    }
    if kept.len() > 1 && !note.multi_select {
        return Err(wrong_action("This question takes one choice."));
    }
    Ok(kept
        .into_iter()
        .chain((!words.is_empty()).then_some(words))
        .collect::<Vec<_>>()
        .join("\n"))
}

fn session_not_found() -> BackendError {
    BackendError::new(ErrorCode::NotFound, "Session was not found").with_reason("session_not_found")
}

fn note_not_found() -> BackendError {
    BackendError::new(ErrorCode::NotFound, "Session note was not found")
        .with_reason("session_note_not_found")
}

fn already_resolved(note: &SessionNote) -> BackendError {
    BackendError::new(
        ErrorCode::Conflict,
        format!(
            "Session note {} is already {}; it takes no other response.",
            note.id,
            note.state.as_str()
        ),
    )
    .with_reason("session_note_resolved")
    .with_current(json!(note))
}

fn wrong_action(message: &str) -> BackendError {
    BackendError::new(ErrorCode::BadRequest, message.to_owned()).with_reason("session_note_action")
}

fn stored(error: StoreError) -> BackendError {
    error.internal("the session notes")
}

enum NoteOutcome {
    Unchanged(SessionNote),
    Changed(ChangedNote),
}

impl AgentService {
    pub(crate) async fn add_sticky(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let body = bounded_text(&text(input, "prompt"), "question").map_err(from_backend)?;
        if body.is_empty() {
            return Err(AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "The question needs text.",
            ));
        }
        let choices = choices(input).map_err(from_backend)?;
        let multi_select = input.get("multiSelect") == Some(&Value::Bool(true));
        self.guard(grant)?;
        let id = Uuid::new_v4().to_string();
        let session = grant.session_id.clone();
        let app = grant.app;
        let added = self
            .sessions
            .store()
            .write(move |tx| {
                let store = AgentStore::new(tx);
                let open = store.open_session_notes(&session)?;
                if open >= OPEN_NOTES {
                    return Ok(Err(too_long(
                        "session_open_notes",
                        OPEN_NOTES,
                        open + 1,
                        "This session has too many open questions; resolve one first.",
                    )));
                }
                store.add_session_note(&NewSessionNote {
                    id: &id,
                    session_id: &session,
                    kind: SessionNoteKind::Question,
                    text: &body,
                    choices: Some(&choices),
                    multi_select,
                })?;
                Ok(store.changed_note(&id, app)?.ok_or_else(note_not_found))
            })
            .await?
            .map_err(from_backend)?;
        Ok(to_value(self.notes_changed(added)))
    }

    pub(crate) async fn resolve_sticky(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let id = text(input, "id");
        let outcome = bounded_text(&text(input, "text"), "outcome").map_err(from_backend)?;
        self.guard(grant)?;
        let session = grant.session_id.clone();
        let app = grant.app;
        let resolved = self
            .sessions
            .store()
            .write(move |tx| {
                let store = AgentStore::new(tx);
                let Some(note) = store
                    .session_note(&id, app)?
                    .filter(|note| note.session_id == session)
                else {
                    return Ok(Err(AgentFailure::new(
                        AgentErrorCode::NotFound,
                        format!("Sticky note {id} isn't one of this session's; sticky list --all shows them"),
                    )));
                };
                if !note.state.waits() {
                    return Ok(Err(AgentFailure::new(
                        AgentErrorCode::StaleRequest,
                        format!(
                            "Sticky note {id} is already {}{}",
                            note.state.as_str(),
                            note.response
                                .as_deref()
                                .map(|response| format!(": {response}"))
                                .unwrap_or_default()
                        ),
                    )
                    .with_data(
                        json!({ "reason": "session_note_resolved", "note": note }),
                    )));
                }
                let response = (!outcome.is_empty()).then_some(outcome.as_str());
                store.resolve_session_note(
                    &id,
                    SessionNoteState::Resolved,
                    response,
                    SessionNoteResolver::Agent,
                )?;
                Ok(store
                    .changed_note(&id, app)?
                    .ok_or_else(|| from_backend(note_not_found())))
            })
            .await??;
        Ok(to_value(self.notes_changed(resolved)))
    }

    pub(crate) async fn list_stickies(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let open_only = input.get("all") != Some(&Value::Bool(true));
        let session = grant.session_id.clone();
        let notes = self
            .sessions
            .store()
            .read(move |conn| Ok(AgentStore::new(conn).session_notes(&session, open_only)?))
            .await?;
        Ok(json!({ "notes": notes }))
    }

    pub(crate) async fn session_notes_view(
        &self,
        app: AppId,
        session: String,
    ) -> Result<SessionNotesView, BackendError> {
        self.sessions
            .store()
            .read(move |conn| {
                let store = AgentStore::new(conn);
                if !store.owns_session(&session, app)? {
                    return Ok(Err(session_not_found()));
                }
                let notes = store.session_notes(&session, false)?;
                Ok(Ok(SessionNotesView {
                    session_id: session,
                    notes,
                }))
            })
            .await
            .map_err(stored)?
    }

    pub(crate) async fn respond_to_note(
        &self,
        app: AppId,
        params: SessionNotesRespondParams,
    ) -> Result<SessionNote, BackendError> {
        let SessionNotesRespondParams {
            note_id: id,
            action: SessionNoteAction::Answer,
            text,
            choices: picks,
            files,
            app: _,
        } = params;
        let words = bounded_text(text.as_deref().unwrap_or_default(), "response")?;
        let files = AnswerFiles::check(&files, Arc::clone(&self.blobs)).await?;
        let outcome = self
            .sessions
            .store()
            .write_job(move |tx| {
                let respond = || {
                    let mut store = AgentStore::new(tx);
                    let Some(note) = store.session_note(&id, app)? else {
                        return Ok(Err(note_not_found()));
                    };
                    if note.kind != SessionNoteKind::Question {
                        return Ok(Err(wrong_action("This item does not accept answers.")));
                    }
                    let text = match answer_text(&note, &picks, &words) {
                        Ok(text) => text,
                        Err(error) => return Ok(Err(error)),
                    };
                    let response = std::iter::once(text.as_str())
                        .filter(|text| !text.is_empty())
                        .chain(files.names().iter().map(String::as_str))
                        .collect::<Vec<_>>()
                        .join("\n");
                    if response.is_empty() {
                        return Ok(Err(wrong_action("This response needs text.")));
                    }
                    let response = Some(response.as_str());
                    if !note.state.waits() {
                        let repeated = note.state == SessionNoteState::Answered
                            && note.resolved_by == Some(SessionNoteResolver::User)
                            && note.response.as_deref() == response;
                        return Ok(if repeated {
                            Ok(NoteOutcome::Unchanged(note))
                        } else {
                            Err(already_resolved(&note))
                        });
                    }
                    if let Err(error) = files.keep_for(tx, &note.session_id, app) {
                        return Ok(Err(error));
                    }
                    store.resolve_session_note(
                        &id,
                        SessionNoteState::Answered,
                        response,
                        SessionNoteResolver::User,
                    )?;
                    store.enqueue_note_response(
                        &note.session_id,
                        &note.id,
                        response_message(&note, &text, files.paths()),
                    )?;
                    Ok(store
                        .changed_note(&id, app)?
                        .ok_or_else(note_not_found)
                        .map(NoteOutcome::Changed))
                };
                respond().map_err(stored).and_then(|outcome| outcome)
            })
            .await
            .map_err(stored)??;
        match outcome {
            NoteOutcome::Unchanged(note) => Ok(note),
            NoteOutcome::Changed(changed) => {
                let note = self.notes_changed(changed);
                self.sessions.reports_ready().await;
                Ok(note)
            }
        }
    }

    pub(crate) async fn dismiss_note(
        &self,
        app: AppId,
        id: String,
    ) -> Result<SessionNote, BackendError> {
        let outcome = self
            .sessions
            .store()
            .write(move |tx| {
                let store = AgentStore::new(tx);
                let Some(note) = store.session_note(&id, app)? else {
                    return Ok(Err(note_not_found()));
                };
                match note.state {
                    SessionNoteState::Dismissed => return Ok(Ok(NoteOutcome::Unchanged(note))),
                    state if state.waits() => {}
                    _ => return Ok(Err(already_resolved(&note))),
                }
                store.resolve_session_note(
                    &id,
                    SessionNoteState::Dismissed,
                    None,
                    SessionNoteResolver::User,
                )?;
                Ok(store
                    .changed_note(&id, app)?
                    .ok_or_else(note_not_found)
                    .map(NoteOutcome::Changed))
            })
            .await
            .map_err(stored)??;
        Ok(match outcome {
            NoteOutcome::Unchanged(note) => note,
            NoteOutcome::Changed(changed) => self.notes_changed(changed),
        })
    }

    pub(crate) async fn postpone_note(
        &self,
        app: AppId,
        id: String,
    ) -> Result<SessionNote, BackendError> {
        let outcome = self
            .sessions
            .store()
            .write(move |tx| {
                let mut store = AgentStore::new(tx);
                let Some(note) = store.session_note(&id, app)? else {
                    return Ok(Err(note_not_found()));
                };
                match note.state {
                    SessionNoteState::Postponed => return Ok(Ok(NoteOutcome::Unchanged(note))),
                    SessionNoteState::Open => {}
                    _ => return Ok(Err(already_resolved(&note))),
                }
                store.postpone_session_note(&id)?;
                store.enqueue_note_postponed(
                    &note.session_id,
                    &note.id,
                    postponed_message(&note),
                )?;
                Ok(store
                    .changed_note(&id, app)?
                    .ok_or_else(note_not_found)
                    .map(NoteOutcome::Changed))
            })
            .await
            .map_err(stored)??;
        match outcome {
            NoteOutcome::Unchanged(note) => Ok(note),
            NoteOutcome::Changed(changed) => {
                let note = self.notes_changed(changed);
                self.sessions.reports_ready().await;
                Ok(note)
            }
        }
    }

    fn notes_changed(&self, changed: ChangedNote) -> SessionNote {
        let ChangedNote { note, project_id } = changed;
        self.note_changes.publish(note.session_id.clone());
        self.sessions
            .list_row_changed(project_id, note.session_id.clone());
        note
    }
}

pub(crate) struct SessionNotesHandler {
    pub service: Arc<AgentService>,
}

impl TopicHandler for SessionNotesHandler {
    fn open<'a, 'b>(
        &'a self,
        ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> BoxFuture<'b, Result<(TopicItem, Box<dyn TopicStream>), BackendError>>
    where
        'a: 'b,
        Self: 'b,
    {
        Box::pin(async move {
            let params = topic_params::<SessionNotesChangedTopic>(params)?;
            let app = ctx.owner(params.app.as_ref())?;
            let changes = self.service.note_changes.subscribe();
            let view = self
                .service
                .session_notes_view(app, params.session_id.clone())
                .await?;
            let first = item(&view)?;
            let stream = SessionNotesStream {
                service: Arc::clone(&self.service),
                changes,
                app,
                session: params.session_id,
                sent: view.notes,
            };
            Ok((first, Box::new(stream) as Box<dyn TopicStream>))
        })
    }
}

struct SessionNotesStream {
    service: Arc<AgentService>,
    changes: Receiver<String>,
    app: AppId,
    session: String,
    sent: Vec<SessionNote>,
}

impl TopicStream for SessionNotesStream {
    fn next<'a, 'b>(&'a mut self) -> BoxFuture<'b, Option<TopicStep>>
    where
        'a: 'b,
        Self: 'b,
    {
        Box::pin(async move {
            loop {
                if !self.changed().await {
                    return None;
                }
                match self
                    .service
                    .session_notes_view(self.app, self.session.clone())
                    .await
                {
                    Ok(view) if view.notes != self.sent => {
                        self.sent = view.notes.clone();
                        return Some(match item(&view) {
                            Ok(item) => TopicStep::Event(item),
                            Err(_) => ended(EndReason::Failed),
                        });
                    }
                    Ok(_) => {}
                    Err(error) if error.code == ErrorCode::NotFound => {
                        return Some(ended(EndReason::NotFound));
                    }
                    Err(error) => {
                        tracing::warn!(
                            event = "agents.session_notes_failed",
                            subsystem = "agents",
                            outcome = "error",
                            session_id = self.session.as_str(),
                            "a session notes subscription failed: {error}"
                        );
                        return Some(ended(EndReason::Failed));
                    }
                }
            }
        })
    }
}

impl SessionNotesStream {
    async fn changed(&mut self) -> bool {
        loop {
            match self.changes.recv().await {
                Ok(session) if session != self.session => {}
                Ok(_) | Err(RecvError::Lagged(_)) => break,
                Err(RecvError::Closed) => return false,
            }
        }
        loop {
            match self.changes.try_recv() {
                Ok(_) | Err(TryRecvError::Lagged(_)) => {}
                Err(TryRecvError::Empty | TryRecvError::Closed) => return true,
            }
        }
    }
}

fn ended(reason: EndReason) -> TopicStep {
    TopicStep::End {
        reason,
        resume_cursor: None,
    }
}

fn item(view: &SessionNotesView) -> Result<TopicItem, BackendError> {
    let data = serde_json::to_value(view).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the session notes: {error}"),
        )
    })?;
    let mut digest = DefaultHasher::new();
    data.to_string().hash(&mut digest);
    Ok(TopicItem {
        data: data.into(),
        cursor: format!("{:016x}", digest.finish()),
    })
}
