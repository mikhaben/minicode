use gpui::{App, Task};
use minicode_connection::link::{CommandError, LinkSubscription};
use minicode_connection::minicode_protocol::Topic;
pub use minicode_connection::minicode_protocol::session_notes::{
    SessionNote, SessionNoteKind as NoteKind, SessionNoteState as NoteState,
};
use minicode_connection::minicode_protocol::session_notes::{
    SessionNoteAction, SessionNoteIdParams, SessionNotesChangedTopic, SessionNotesDismiss,
    SessionNotesParams, SessionNotesRespond, SessionNotesRespondParams,
};

use minicode_ui::draft_files::DraftFile;

use super::{CallError, PinAction, PinCall, PinsLink};
use crate::composer_files::{remote_folder, send_files};
use crate::machine::Machine;

const RESOLVED: &str = "session_note_resolved";

pub(super) struct MachineLink(pub Machine);

fn call_error(error: CommandError) -> CallError {
    match error {
        CommandError::Server(error) if error.reason.as_deref() == Some(RESOLVED) => {
            CallError::Resolved
        }
        error => CallError::Failed(format!("Couldn’t send your response. {error}")),
    }
}

impl PinsLink for MachineLink {
    fn call(&self, call: PinCall, files: Vec<DraftFile>, cx: &App) -> Task<Result<(), CallError>> {
        let machine = self.0.clone();
        let (note_id, action, text, choices) = match call {
            PinCall::Respond {
                note_id,
                action,
                text,
                choices,
            } => (note_id, action, text, choices),
            PinCall::Dismiss { note_id } => {
                let sent = machine
                    .request::<SessionNotesDismiss>(SessionNoteIdParams { note_id, app: None }, cx);
                return cx.spawn(async move |_| sent.await.map(drop).map_err(call_error));
            }
        };
        cx.spawn(async move |cx| {
            if let Some(refusal) = remote_folder(&machine, &files) {
                return Err(CallError::Failed(refusal));
            }
            let files = send_files(machine.clone(), files, cx)
                .await
                .map_err(CallError::Failed)?;
            let params = SessionNotesRespondParams {
                note_id,
                action: match action {
                    PinAction::Answer => SessionNoteAction::Answer,
                    PinAction::Approve => SessionNoteAction::Approve,
                    PinAction::Change => SessionNoteAction::Change,
                },
                text,
                choices,
                files,
                app: None,
            };
            cx.update(|cx| machine.request::<SessionNotesRespond>(params, cx))
                .await
                .map(drop)
                .map_err(call_error)
        })
    }
}

pub(super) fn subscribe(
    machine: &Machine,
    session_id: String,
    cx: &App,
) -> Result<LinkSubscription<SessionNotesChangedTopic>, String> {
    machine
        .subscribe::<SessionNotesChangedTopic>(
            SessionNotesParams {
                session_id,
                app: None,
            },
            cx,
        )
        .map_err(|error| format!("{}: {error}", SessionNotesChangedTopic::NAME))
}

pub fn choices(note: &SessionNote) -> &[String] {
    note.choices.as_deref().unwrap_or_default()
}
