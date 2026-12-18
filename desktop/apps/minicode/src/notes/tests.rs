use super::*;
use gpui::TestAppContext;
use minicode_connection::machines::{MachineId, Machines};
use serde_json::json;

fn note(id: &str) -> Note {
    serde_json::from_value(
        json!({"id":id,"slug":"untitled","title":"Untitled","body":"","createdAt":1,"updatedAt":1}),
    )
    .expect("synthetic note")
}

fn open(cx: &mut TestAppContext) -> (Entity<Notes>, tokio::runtime::Runtime) {
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        minicode_ui::field::bind_keys(cx);
    });
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let notes = cx.new(|cx| {
        Notes::new(
            Machine {
                machines,
                id: MachineId::local(),
            },
            None,
            Vec::new(),
            cx,
        )
    });
    (notes, runtime)
}

#[gpui::test]
fn markdown_source_headings_include_tabs_and_bare_hashes_without_coloring_newlines(
    cx: &mut TestAppContext,
) {
    let (notes, _runtime) = open(cx);
    notes.update(cx, |notes, cx| {
        let mut saved = note("headings");
        saved.body = "#\n\t## Tab\n##".into();
        notes.notes = vec![saved];
        notes.select("headings".into(), cx);
        let ranges = notes
            .body
            .read(cx)
            .highlights()
            .iter()
            .map(|highlight| highlight.range.clone())
            .collect::<Vec<_>>();
        assert_eq!(ranges, [0..1, 2..9, 10..12]);
    });
}

#[test]
fn a_completed_save_cannot_erase_edits_typed_while_it_was_in_flight() {
    let mut draft = Draft::new(note("one"));
    draft.note.body = "latest unsaved".into();
    draft.revision = 2;
    draft.dirty = true;
    let mut saved = note("one");
    saved.body = "earlier save".into();
    saved.slug = "saved-title".into();
    draft.accept(saved, 1);
    assert_eq!(draft.note.body, "latest unsaved");
    assert_eq!(draft.note.slug, "saved-title");
    assert!(draft.dirty);
}

#[gpui::test]
fn delete_uncertainty_blocks_autosave_even_after_switching_notes(cx: &mut TestAppContext) {
    let (notes, _runtime) = open(cx);
    notes.update(cx, |notes, cx| {
        notes.notes = vec![note("one"), note("two")];
        notes.select("one".into(), cx);
        notes.drafts.get_mut("one").expect("draft").deletion =
            Some(Deletion::Uncertain("lost reply".into()));
        notes
            .body
            .update(cx, |body, cx| body.set_text("retained edit", cx));
        notes.edited(cx);
        notes.select("two".into(), cx);
        assert!(notes.queue.is_empty());
        assert_eq!(notes.drafts["one"].note.body, "retained edit");
        notes.select("one".into(), cx);
        assert_eq!(notes.body.read(cx).text(), "retained edit");
        assert!(matches!(
            notes.current().expect("draft").deletion,
            Some(Deletion::Uncertain(_))
        ));
    });
}

#[gpui::test]
fn agent_refresh_preserves_dirty_content_and_filtering_keeps_the_selected_editor(
    cx: &mut TestAppContext,
) {
    let (notes, _runtime) = open(cx);
    notes.update(cx, |notes, cx| {
        let mut saved = note("one");
        saved.title = "Auth".into();
        saved.source_cwd = Some("/projects/session-kit".into());
        notes.receive_list(vec![saved.clone()], cx);
        notes
            .body
            .update(cx, |body, cx| body.set_text("unsaved body", cx));
        notes.edited(cx);
        notes.receive_list(vec![saved.clone(), note("two")], cx);
        assert_eq!(notes.body.read(cx).text(), "unsaved body");
        assert!(state::matches(&saved, "session-kit"));
        notes
            .query
            .update(cx, |query, cx| query.set_text("no match", cx));
        assert!(
            notes
                .notes
                .iter()
                .all(|note| !state::matches(note, "no match"))
        );
        assert_eq!(notes.selected.as_deref(), Some("one"));
    });
}

#[test]
fn image_drop_replaces_a_utf16_selection_and_escapes_the_file_name() {
    let images = [NoteImage {
        name: "a[b].png".into(),
        reference: "blob:synthetic".into(),
    }];
    let (text, cursor) = images::insert_images("😀 old tail", 3..6, &images);
    assert_eq!(text, "😀 \n\n![a\\[b\\].png](blob:synthetic)\n\n tail");
    assert_eq!(
        cursor,
        "😀 \n\n![a\\[b\\].png](blob:synthetic)"
            .encode_utf16()
            .count()
    );
}

#[gpui::test]
fn an_unchanged_revision_refresh_preserves_the_editors_caret(cx: &mut TestAppContext) {
    let (notes, _runtime) = open(cx);
    notes.update(cx, |notes, cx| {
        let mut saved = note("one");
        saved.body = "First line\nSecond line".into();
        notes.receive_list(vec![saved.clone()], cx);
        notes
            .body
            .update(cx, |body, cx| body.select_range(1..4, cx));
        notes.receive_list(vec![saved], cx);
        assert_eq!(notes.body.read(cx).selection().range, 1..4);
    });
}

#[test]
fn blank_titles_derive_from_markdown_without_reassigning_an_established_slug() {
    let mut note = note("one");
    note.title = " ".into();
    note.body = "# Project decision\n\nKeep it global.".into();
    assert_eq!(state::title(&note), "Project decision");
    note.title = "Project decision".into();
    assert_eq!(state::preview(&note), "Keep it global.");
}

#[test]
fn a_debounced_save_keeps_the_focused_blank_title_and_does_not_move_its_project() {
    let mut saved = note("one");
    saved.title = "Existing title".into();
    saved.source_cwd = Some("/synthetic/project".into());
    let mut draft = Draft::new(saved.clone());
    draft.title_focused = true;
    draft.note.title = " ".into();
    draft.note.body = "# A later heading".into();
    draft.revision = 1;
    draft.dirty = true;
    let write = draft.upsert(false);
    assert_eq!(write.title, "Existing title");
    assert_eq!(write.source_cwd, None);
    saved.body = draft.note.body.clone();
    draft.accept(saved, 1);
    assert_eq!(draft.note.title, " ");
    assert!(draft.dirty);
    draft.title_focused = false;
    assert_eq!(draft.upsert(true).title, "A later heading");
}

#[gpui::test]
fn delete_stays_after_an_already_queued_save_and_stops_later_saves(cx: &mut TestAppContext) {
    let (notes, _runtime) = open(cx);
    notes.update(cx, |notes, cx| {
        notes.notes = vec![note("one")];
        notes.select("one".into(), cx);
        notes.working = true;
        notes
            .body
            .update(cx, |body, cx| body.set_text("latest body", cx));
        notes.edited(cx);
        notes.flush(false, cx);
        notes.delete(false, cx);
        notes.flush(true, cx);
        assert_eq!(notes.queue.len(), 2);
        assert!(matches!(notes.queue[0], Operation::Save { .. }));
        assert!(matches!(
            notes.queue[1],
            Operation::Delete {
                check_only: false,
                ..
            }
        ));
    });
}

#[gpui::test]
fn adding_a_note_to_chat_keeps_its_body_out_of_the_typed_message(cx: &mut TestAppContext) {
    let (notes, _runtime) = open(cx);
    let machine = notes.read_with(cx, |notes, _| notes.machine.clone());
    let (composer, cx) =
        cx.add_window_view(|_, cx| crate::composer::Composer::new(None, false, machine, cx));
    let mut saved = note("one");
    saved.title = "Decisions".into();
    saved.body = "Keep this private note body out of the transcript".into();
    composer.update(cx, |composer, cx| composer.add_note(&saved, cx));
    let sent = std::rc::Rc::new(std::cell::RefCell::new(None));
    let output = sent.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(
            &composer,
            move |_, event: &crate::composer::ComposerEvent, _| {
                if let crate::composer::ComposerEvent::Send { text, .. } = event {
                    *output.borrow_mut() = Some(text.clone());
                }
            },
        )
    });
    composer.update(cx, |composer, cx| composer.type_and_send("", false, cx));
    assert_eq!(*sent.borrow(), Some(String::new()));
    cx.run_until_parked();
    composer.read_with(cx, |composer, cx| {
        let presentation = composer.note_presentation().expect("note presentation");
        assert_eq!(presentation.note_card.expect("card").body, saved.body);
        assert_eq!(
            composer
                .note_session_presentation()
                .expect("session title")
                .title
                .as_deref(),
            Some("Decisions")
        );
        assert!(!composer.is_empty(cx));
    });
    composer.update(cx, |composer, cx| composer.clear(cx));
    assert!(composer.read_with(cx, |composer, cx| composer.is_empty(cx)));
}

#[gpui::test]
fn filtering_the_rendered_list_does_not_discard_the_open_editor(cx: &mut TestAppContext) {
    let (notes, _runtime) = open(cx);
    let machine = notes.read_with(cx, |notes, _| notes.machine.clone());
    let (notes, cx) = cx.add_window_view(|_, cx| Notes::new(machine, None, Vec::new(), cx));
    notes.update_in(cx, |notes, window, cx| {
        notes.receive_list(vec![note("one")], cx);
        window.focus(&notes.body.focus_handle(cx), cx);
    });
    cx.simulate_input("# A decision\n\nKeep my draft");
    notes.update_in(cx, |notes, window, cx| {
        window.focus(&notes.query.focus_handle(cx), cx)
    });
    cx.simulate_input("no match");
    cx.run_until_parked();
    assert!(cx.debug_bounds("notes-view").is_some());
    assert!(cx.debug_bounds("note-detail").is_some());
    notes.read_with(cx, |notes, cx| {
        assert_eq!(notes.body.read(cx).text(), "# A decision\n\nKeep my draft");
        assert_eq!(notes.selected.as_deref(), Some("one"));
    });
}

#[gpui::test]
fn visible_note_controls_select_edit_filter_create_add_and_delete(cx: &mut TestAppContext) {
    use crate::settings::flow_tests::{Fixture, until};
    use crate::settings::view::control_tests::click;
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let (notes, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Notes::new(fixture.machine.clone(), None, Vec::new(), cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1240.), gpui::px(860.)));
    cx.simulate_a11y_activation();
    until(cx, "notes loaded", |cx| {
        !notes.read(cx).loading && notes.read(cx).notes.len() >= 2
    });
    let titles = notes.read_with(cx, |notes, _| {
        notes
            .notes
            .iter()
            .map(|note| (note.id.clone(), note.title.clone()))
            .collect::<Vec<_>>()
    });
    for (id, title) in &titles {
        click(cx, title);
        notes.read_with(cx, |notes, _| assert_eq!(notes.selected.as_ref(), Some(id)));
    }
    click(cx, "Filter notes");
    cx.simulate_input("No matching saved note");
    assert!(notes.read_with(cx, |notes, cx| {
        notes
            .notes
            .iter()
            .all(|note| !state::matches(note, notes.query.read(cx).text()))
    }));
    cx.simulate_keystrokes("cmd-a backspace");
    click(cx, "New note");
    until(cx, "created note selected", |cx| {
        !notes.read(cx).creating && notes.read(cx).notes.len() == titles.len() + 1
    });
    let id = notes.read_with(cx, |notes, _| notes.selected.clone().expect("new note"));
    notes.update(cx, |notes, cx| {
        notes.set_context(
            None,
            vec![PickerProject {
                path: "/synthetic/audit".into(),
                label: "Audit project".into(),
                mark: crate::project_picker::plain_mark("/synthetic/audit"),
                listed: true,
            }],
            cx,
        )
    });
    click(cx, "Choose project for note");
    click(cx, "Audit project");
    assert_eq!(
        notes
            .read_with(cx, |notes, _| notes
                .current()
                .expect("draft")
                .note
                .source_cwd
                .clone())
            .as_deref(),
        Some("/synthetic/audit")
    );
    click(cx, "Note title");
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("Control audit note");
    click(cx, "Note body");
    cx.simulate_input("Keep the synthetic note body");
    notes.read_with(cx, |notes, cx| {
        assert_eq!(notes.title.read(cx).text(), "Control audit note");
        assert_eq!(notes.body.read(cx).text(), "Keep the synthetic note body");
    });
    let added = std::rc::Rc::new(std::cell::RefCell::new(None));
    let saved = added.clone();
    let _subscription = cx.update(|_, cx| {
        cx.subscribe(&notes, move |_, event: &Event, _| {
            if let Event::AddToChat(note) = event {
                *saved.borrow_mut() = Some(note.clone());
            }
        })
    });
    click(cx, "Add to chat");
    assert_eq!(
        added.borrow().as_ref().expect("Add to chat event").body,
        "Keep the synthetic note body"
    );
    click(cx, "Delete");
    until(cx, "deleted note removed", |cx| {
        !notes.read(cx).notes.iter().any(|note| note.id == id)
    });
    assert!(!fixture.calls("notes.delete").is_empty());
}

fn mounted(
    cx: &mut TestAppContext,
) -> (
    Entity<Notes>,
    &mut gpui::VisualTestContext,
    crate::settings::flow_tests::Fixture,
) {
    use crate::settings::flow_tests::{Fixture, until};
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let (notes, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Notes::new(fixture.machine.clone(), None, Vec::new(), cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1240.), gpui::px(860.)));
    cx.simulate_a11y_activation();
    until(cx, "notes loaded", |cx| {
        !notes.read(cx).loading && notes.read(cx).selected.is_some()
    });
    (notes, cx, fixture)
}

#[gpui::test]
fn enter_in_a_note_title_leaves_the_title_without_moving_typing_into_the_filter(
    cx: &mut TestAppContext,
) {
    use crate::settings::view::control_tests::click;
    let (notes, cx, _fixture) = mounted(cx);
    click(cx, "Note title");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("typed after Enter");
    notes.read_with(cx, |notes, cx| {
        assert_eq!(notes.query.read(cx).text(), "");
        assert!(!notes.title.read(cx).text().contains("typed after Enter"));
    });
    assert!(cx.update(|window, cx| { !notes.read(cx).title.focus_handle(cx).is_focused(window) }));
}

#[gpui::test]
fn dropped_note_images_return_focus_to_the_body(cx: &mut TestAppContext) {
    use crate::settings::flow_tests::until;
    let (notes, cx, fixture) = mounted(cx);
    let image = "/Users/demo/code/minicode/synthetic.png";
    fixture
        .faults()
        .call::<minicode_connection::minicode_protocol::workspace::FilesWriteText>(
            minicode_connection::minicode_protocol::workspace::WriteTextParams {
                path: image.into(),
                content: "synthetic image bytes".into(),
                expected: None,
            },
        );
    notes.update_in(cx, |notes, window, cx| {
        window.focus(&notes.query.focus_handle(cx), cx);
        notes.add_images(vec![image.into()], cx);
    });
    until(cx, "the image is inserted", |cx| !notes.read(cx).image_busy);
    assert!(!fixture.calls("notes.saveImage").is_empty());
    minicode_launch::testing::render_frame(cx);
    cx.run_until_parked();
    assert!(cx.update(|window, cx| { notes.read(cx).body.focus_handle(cx).is_focused(window) }));
    notes.read_with(cx, |notes, cx| {
        assert!(notes.body.read(cx).text().contains("synthetic"))
    });
}

#[gpui::test]
fn the_composer_note_card_names_its_slug_and_source_project_and_removes_by_name(
    cx: &mut TestAppContext,
) {
    use crate::settings::view::control_tests::click;
    let (notes, _runtime) = open(cx);
    let machine = notes.read_with(cx, |notes, _| notes.machine.clone());
    let (composer, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        crate::composer::Composer::new(None, false, machine, cx)
    });
    cx.simulate_a11y_activation();
    let mut saved = note("one");
    saved.title = "Decisions".into();
    saved.slug = "decisions".into();
    saved.source_cwd = Some("/Users/demo/code/minicode".into());
    composer.update(cx, |composer, cx| composer.add_note(&saved, cx));
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("composer-note-label").is_some());
    assert!(cx.debug_bounds("composer-note-project").is_some());
    click(cx, "Remove note Decisions");
    assert!(composer.read_with(cx, |composer, _| composer.note_presentation().is_none()));
}

#[gpui::test]
fn many_notes_are_short_rows_that_follow_the_filter(cx: &mut TestAppContext) {
    let (notes, _runtime) = open(cx);
    let machine = notes.read_with(cx, |notes, _| notes.machine.clone());
    let (notes, cx) = cx.add_window_view(|_, cx| Notes::new(machine, None, Vec::new(), cx));
    let many = (0..300)
        .map(|index| {
            let mut shown = note(&format!("n{index}"));
            shown.title = format!("Note {index}");
            shown.body = format!("A decision about part {index}.\n\nMore detail.");
            shown
        })
        .collect();
    notes.update(cx, |notes, cx| notes.receive_list(many, cx));
    cx.run_until_parked();
    let rows = notes.read_with(cx, |notes, _| notes.rows.state().item_count());
    assert_eq!(rows, 300);
    for item_ix in (0..rows).step_by(23) {
        notes.update(cx, |notes, _| {
            notes.rows.state().scroll_to(gpui::ListOffset {
                item_ix,
                offset_in_item: gpui::px(0.),
            })
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let tall = notes.read_with(cx, |notes, _| notes.rows.record_tall_rows());
        assert_eq!(tall, 0, "a note row from {item_ix} outgrew the list");
    }
    notes.update_in(cx, |notes, window, cx| {
        window.focus(&notes.query.focus_handle(cx), cx)
    });
    cx.simulate_input("Note 29");
    cx.run_until_parked();
    assert_eq!(
        notes.read_with(cx, |notes, _| notes.rows.state().item_count()),
        11,
        "Note 29 and Note 290 to 299 stay listed"
    );
}
