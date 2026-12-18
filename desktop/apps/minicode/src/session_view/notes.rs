use super::*;

impl SessionView {
    pub(super) fn follow_notes(
        session_id: String,
        machine: &Machine,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let subscribed = machine.subscribe::<NotesRevisionTopic>(
            NotesListParams {
                source_session_id: Some(session_id),
                project_id: None,
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            let mut subscription = match subscribed {
                Ok(subscription) => subscription,
                Err(error) => {
                    let _ = view.update(cx, |view, cx| {
                        view.problem(format!("{}: {error}", NotesRevisionTopic::NAME), cx)
                    });
                    return;
                }
            };
            while let Some(step) = subscription.next().await {
                let kept = view.update(cx, |view, cx| match step {
                    Ok(Step::Snapshot { .. } | Step::Event { .. }) => {
                        view.refresh_notes(cx);
                        true
                    }
                    Ok(_) => false,
                    Err(error) => {
                        view.problem(format!("{}: {error}", NotesRevisionTopic::NAME), cx);
                        false
                    }
                });
                if !matches!(kept, Ok(true)) {
                    return;
                }
            }
        })
    }

    fn refresh_notes(&mut self, cx: &mut Context<Self>) {
        let listed = self.machine.request::<NotesList>(
            NotesListParams {
                source_session_id: Some(self.key.session_id.clone()),
                project_id: None,
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            let answer = listed.await;
            let _ = view.update(cx, |view, cx| match answer {
                Ok(notes) => {
                    view.transcript.set_notes(note_source_map(&notes));
                    cx.notify();
                }
                Err(error) => view.problem(format!("{}: {error}", NotesList::NAME), cx),
            });
        })
        .detach();
    }

    pub(super) fn toggle_note(&mut self, block_id: &str, text: &str, cx: &mut Context<Self>) {
        if self.transcript.note_pending(block_id) {
            return;
        }
        let Some(host) = self.live.value() else {
            return;
        };
        let block_id = block_id.to_owned();
        self.transcript.set_note_pending(&block_id, true);
        cx.notify();
        if let Some(note_id) = self.transcript.note_of(&block_id) {
            let removed = self.machine.request::<NotesDelete>(
                NoteIdParams {
                    id: note_id.to_owned(),
                },
                cx,
            );
            cx.spawn(async move |view, cx| {
                let answer = removed.await;
                let _ = view.update(cx, |view, cx| {
                    view.transcript.set_note_pending(&block_id, false);
                    match answer {
                        Ok(_) => view.transcript.set_note(&block_id, None),
                        Err(error) => view.problem(format!("Could not remove note. {error}"), cx),
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let session = &host.session;
        let titled = session_display_title(&session.title, &session.harness);
        let title = if titled == NEW_SESSION_TITLE {
            note_title(text)
        } else {
            titled.to_owned()
        };
        let saved = self.machine.request::<NotesUpsert>(
            NotesUpsertParams {
                note: NoteUpsert {
                    id: Uuid::new_v4().to_string(),
                    title,
                    body: text.to_owned(),
                    source_session_id: Some(session.id.clone()),
                    source_block_id: Some(block_id.clone()),
                    source_cwd: Some(session.cwd.clone()),
                    scope: Some(NoteScope::Project {
                        project_id: host.project_id.clone(),
                    }),
                    finalize_slug: false,
                },
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            let answer = saved.await;
            let _ = view.update(cx, |view, cx| {
                view.transcript.set_note_pending(&block_id, false);
                match answer {
                    Ok(note) => {
                        view.transcript.set_note(&block_id, Some(note.id));
                        crate::notifications::host::play_ui_sound(
                            minicode_notifications::sounds::Sound::Scan,
                            cx,
                        );
                    }
                    Err(CommandError::Server(error))
                        if error.reason.as_deref() == Some(NOTE_SOURCE_TAKEN) =>
                    {
                        view.refresh_notes(cx)
                    }
                    Err(error) => view.problem(format!("Could not save note. {error}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
