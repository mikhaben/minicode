use super::*;
use minicode_connection::minicode_client::Step;

enum Outcome {
    Saved {
        note: Box<Note>,
        revision: u64,
        created: bool,
    },
    SaveFailed {
        id: String,
        error: String,
        created: bool,
    },
    Deleted(String),
    Retained {
        id: String,
        error: String,
    },
    Uncertain {
        id: String,
        error: String,
    },
}

impl Notes {
    pub(super) fn watch(&mut self, cx: &mut Context<Self>) {
        let subscribed = self
            .machine
            .subscribe::<NotesRevisionTopic>(NotesListParams::default(), cx);
        self._feed = Some(cx.spawn(async move |notes, cx| {
            let mut feed = match subscribed {
                Ok(feed) => feed,
                Err(error) => {
                    let _ = notes.update(cx, |notes, cx| {
                        notes.read_error = Some(error.to_string());
                        cx.notify();
                    });
                    return;
                }
            };
            let mut revision = None;
            while let Some(step) = feed.next().await {
                if notes
                    .update(cx, |notes, cx| {
                        match step {
                            Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                                if revision != Some(data.revision) {
                                    revision = Some(data.revision);
                                    notes.refresh(cx);
                                }
                            }
                            Err(error) => notes.read_error = Some(error.to_string()),
                            Ok(_) => {
                                notes.read_error =
                                    Some("Note updates ended. Retry to reconnect.".into())
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        self.read_generation += 1;
        let generation = self.read_generation;
        let request = self
            .machine
            .request::<NotesList>(NotesListParams::default(), cx);
        cx.spawn(async move |notes, cx| {
            let result = request.await;
            let _ = notes.update(cx, |notes, cx| {
                if notes.read_generation != generation {
                    return;
                }
                notes.loading = false;
                match result {
                    Ok(list) => {
                        notes.read_error = None;
                        notes.receive_list(list, cx);
                    }
                    Err(error) => notes.read_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn receive_list(&mut self, mut list: Vec<Note>, cx: &mut Context<Self>) {
        for draft in self.drafts.values_mut() {
            if let Some(saved) = list.iter_mut().find(|note| note.id == draft.note.id) {
                if draft.dirty || draft.deletion.is_some() {
                    *saved = draft.note.clone();
                } else {
                    draft.note = saved.clone();
                    draft.saved = saved.clone();
                }
            } else if draft.dirty || matches!(draft.deletion, Some(Deletion::Uncertain(_))) {
                list.push(draft.note.clone());
            }
        }
        list.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| minicode_app_client::rules::collation::locale_compare(&a.id, &b.id))
        });
        self.notes = list;
        if let Some(id) = self.pending_selection.take() {
            if self.notes.iter().any(|note| note.id == id) {
                self.reveal_note(id, cx);
                return;
            }
            self.read_error = Some("This note is no longer available on this machine".into());
        }
        let selected = self
            .selected
            .clone()
            .filter(|id| self.notes.iter().any(|note| &note.id == id));
        if selected.is_none() {
            self.selected = None;
            if let Some(note) = self.notes.first() {
                self.select(note.id.clone(), cx);
            }
        } else if self
            .current()
            .is_some_and(|draft| !draft.dirty && draft.deletion.is_none())
        {
            let note = self.current().expect("selected draft").note.clone();
            if self.title.read(cx).text() != note.title {
                self.title
                    .update(cx, |field, cx| field.set_text(note.title, cx));
            }
            if self.body.read(cx).text() != note.body {
                self.body
                    .update(cx, |field, cx| field.set_text(note.body, cx));
            }
            self.project.update(cx, |picker, cx| {
                picker.set_cwd(note.source_cwd.unwrap_or_else(|| "~".into()), None, cx)
            });
            self.highlight(cx);
        }
    }

    pub(super) fn pump(&mut self, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        let Some(operation) = self.queue.pop_front() else {
            self.refresh(cx);
            return;
        };
        self.working = true;
        self.read_generation += 1;
        let machine = self.machine.clone();
        match operation {
            Operation::Save { id, finalize } => {
                let Some(draft) = self.drafts.get(&id) else {
                    self.working = false;
                    self.pump(cx);
                    return;
                };
                let revision = draft.revision;
                let request = machine.request::<NotesUpsert>(
                    NotesUpsertParams {
                        note: draft.upsert(finalize),
                    },
                    cx,
                );
                cx.spawn(async move |notes, cx| {
                    let outcome = match request.await {
                        Ok(note) => Outcome::Saved {
                            note: Box::new(note),
                            revision,
                            created: false,
                        },
                        Err(error) => Outcome::SaveFailed {
                            id,
                            error: error.to_string(),
                            created: false,
                        },
                    };
                    let _ = notes.update(cx, |notes, cx| notes.complete(outcome, cx));
                })
                .detach();
            }
            Operation::Create(note) => {
                let id = note.id.clone();
                let request = machine.request::<NotesUpsert>(NotesUpsertParams { note }, cx);
                cx.spawn(async move |notes, cx| {
                    let outcome = match request.await {
                        Ok(note) => Outcome::Saved {
                            note: Box::new(note),
                            revision: 0,
                            created: true,
                        },
                        Err(error) => Outcome::SaveFailed {
                            id,
                            error: error.to_string(),
                            created: true,
                        },
                    };
                    let _ = notes.update(cx, |notes, cx| notes.complete(outcome, cx));
                })
                .detach();
            }
            Operation::Delete { id, check_only } => {
                let request = (!check_only)
                    .then(|| machine.request::<NotesDelete>(NoteIdParams { id: id.clone() }, cx));
                cx.spawn(async move |notes, cx| {
                    let failure = match request {
                        Some(request) => request.await.err().map(|error| error.to_string()),
                        None => Some("Deletion was not confirmed".into()),
                    };
                    let outcome = if let Some(error) = failure {
                        let check = notes.update(cx, |notes, cx| {
                            notes
                                .machine
                                .request::<NotesList>(NotesListParams::default(), cx)
                        });
                        match check {
                            Ok(check) => match check.await {
                                Ok(list) if list.iter().any(|note| note.id == id) => {
                                    Outcome::Retained { id, error }
                                }
                                Ok(_) => Outcome::Deleted(id),
                                Err(read) => Outcome::Uncertain {
                                    id,
                                    error: format!("{error}: {read}"),
                                },
                            },
                            Err(_) => return,
                        }
                    } else {
                        Outcome::Deleted(id)
                    };
                    let _ = notes.update(cx, |notes, cx| notes.complete(outcome, cx));
                })
                .detach();
            }
        }
    }

    fn complete(&mut self, outcome: Outcome, cx: &mut Context<Self>) {
        self.working = false;
        self.read_generation += 1;
        match outcome {
            Outcome::Saved {
                note,
                revision,
                created,
            } => {
                let id = note.id.clone();
                if created {
                    self.creating = false;
                    self.error = None;
                    self.notes.insert(0, *note);
                    self.select(id, cx);
                } else if let Some(draft) = self.drafts.get_mut(&id) {
                    draft.accept(*note, revision);
                    if let Some(row) = self.notes.iter_mut().find(|row| row.id == id) {
                        *row = draft.note.clone();
                    }
                    self.notes.sort_by(|a, b| {
                        b.updated_at.cmp(&a.updated_at).then_with(|| {
                            minicode_app_client::rules::collation::locale_compare(&a.id, &b.id)
                        })
                    });
                }
            }
            Outcome::SaveFailed { id, error, created } => {
                if created {
                    self.creating = false;
                    self.error = Some(error);
                } else if let Some(draft) = self.drafts.get_mut(&id) {
                    draft.error = Some(error);
                }
            }
            Outcome::Deleted(id) => {
                self.drafts.remove(&id);
                self.notes.retain(|note| note.id != id);
                if self.selected.as_ref() == Some(&id) {
                    self.selected = None;
                }
            }
            Outcome::Retained { id, error } => {
                self.error = Some(error);
                if let Some(draft) = self.drafts.get_mut(&id) {
                    draft.deletion = None;
                    if draft.dirty {
                        self.queue.push_back(Operation::Save { id, finalize: true });
                    }
                }
            }
            Outcome::Uncertain { id, error } => {
                if let Some(draft) = self.drafts.get_mut(&id) {
                    draft.deletion = Some(Deletion::Uncertain(error));
                }
            }
        }
        self.pump(cx);
        cx.notify();
    }
}
