use super::*;
use minicode_connection::minicode_protocol::context::NotesList;
use minicode_connection::minicode_protocol::inbox::InboxKind;

#[gpui::test]
fn the_notes_menu_action_respects_notes_being_disabled(cx: &mut TestAppContext) {
    let (fixture, _view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let tab = workspace.read_with(cx, |workspace, _| {
        workspace.decks.active_id().map(str::to_owned)
    });
    cx.update(|window, cx| {
        let mut local = cx
            .global::<crate::settings::remaining::local::Local>()
            .clone();
        local.notes = false;
        cx.set_global(local);
        cx.bind_keys([gpui::KeyBinding::new(
            "alt-n",
            crate::shortcuts::Invoke {
                command: crate::app_menu::NOTES.into(),
            },
            Some("Minicode"),
        )]);
        let focus = workspace.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("alt-n");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("alt-n").expect("key"),
    });
    workspace.read_with(cx, |workspace, _| {
        assert!(
            !workspace.notes.open,
            "disabled Notes cannot open through the app menu's action"
        );
        assert_eq!(workspace.decks.active_id(), tab.as_deref());
    });
    cx.update(|window, cx| {
        let mut local = cx
            .global::<crate::settings::remaining::local::Local>()
            .clone();
        local.notes = true;
        cx.set_global(local);
        let focus = workspace.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("alt-n");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("alt-n").expect("key"),
    });
    assert!(
        workspace.read_with(cx, |workspace, _| workspace.notes.open),
        "the same action opens enabled Notes"
    );
}

#[gpui::test]
fn inbox_send_to_agent_starts_its_own_chat_instead_of_reopening_an_unrelated_draft(
    cx: &mut TestAppContext,
) {
    let (inbox, cx, fixture) = crate::inbox::workspace_tests::mount_shell(cx);
    let workspace = fixture.workspace().clone();
    let item = inbox.read_with(cx, |inbox, cx| {
        inbox
            .visible(cx)
            .into_iter()
            .find(|item| item.kind == InboxKind::Issue)
            .expect("issue")
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.new_session(Some(item.project_path.clone()), window, cx);
    });
    let original = workspace.read_with(cx, |workspace, _| {
        workspace
            .new_session_draft()
            .expect("original draft")
            .clone()
    });
    let composer = original.read_with(cx, |draft, _| draft.composer().clone());
    composer.update(cx, |composer, cx| {
        composer.set_text("Do not reuse this other task", cx)
    });
    workspace.update_in(cx, |workspace, window, cx| workspace.open_inbox(window, cx));
    let inbox = workspace.read_with(cx, |workspace, _| {
        workspace.inbox().expect("reopened Inbox").clone()
    });
    until(cx, "Inbox loads", |cx| !inbox.read(cx).loading());
    inbox.update(cx, |inbox, cx| inbox.select(&item, cx));
    let creates = fixture.calls("sessions.create").len();
    click(cx, "Send to agent");
    workspace.read_with(cx, |workspace, cx| {
        assert!(workspace.inbox().is_none(), "leave Inbox for the new chat");
        let draft = workspace.new_session_draft().expect("contextual new chat");
        assert_ne!(
            draft, &original,
            "the Inbox action must not reopen another unsent task"
        );
        let draft = draft.read(cx);
        assert_eq!(draft.cwd(), item.project_path);
        let composer = draft.composer().read(cx);
        assert!(
            composer.draft(cx).is_none(),
            "the contextual chat starts with an empty input"
        );
        assert_eq!(
            composer
                .session_presentation()
                .expect("presentation")
                .linked_work_item,
            minicode_app_client::rules::inbox_start::linked_work_item(&item)
        );
        assert!(
            composer
                .inbox_draft()
                .is_some_and(|draft| draft.card.is_some())
        );
    });
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer
            .draft(cx)
            .expect("original input")
            .text),
        "Do not reuse this other task"
    );
    assert_eq!(
        fixture.calls("sessions.create").len(),
        creates,
        "a context card does not launch the agent"
    );
}

#[gpui::test]
fn notes_add_to_chat_starts_its_own_chat_instead_of_reusing_an_unrelated_draft(
    cx: &mut TestAppContext,
) {
    let (fixture, view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let note = fixture
        .faults()
        .call::<NotesList>(Default::default())
        .into_iter()
        .find(|note| !note.body.trim().is_empty())
        .expect("saved note");
    let cwd = note.source_cwd.clone().unwrap_or_else(|| {
        view.read_with(cx, |view, _| {
            view.live().value().expect("session").session.cwd.clone()
        })
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.new_session(Some(cwd.clone()), window, cx)
    });
    let original = workspace.read_with(cx, |workspace, _| {
        workspace
            .new_session_draft()
            .expect("original draft")
            .clone()
    });
    let composer = original.read_with(cx, |draft, _| draft.composer().clone());
    composer.update(cx, |composer, cx| {
        composer.set_text("Another task in progress", cx)
    });
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    workspace.update_in(cx, |workspace, window, cx| workspace.open_notes(window, cx));
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        minicode_launch::testing::render_frame(cx);
        if cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window).is_some_and(|tree| {
                tree.controls()
                    .iter()
                    .any(|control| control.name == note.title)
            })
        }) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the saved note is drawn"
        );
        cx.executor().advance_clock(Duration::from_millis(10));
        std::thread::yield_now();
    }
    click(cx, &note.title);
    let creates = fixture.calls("sessions.create").len();
    click(cx, "Add to chat");
    workspace.read_with(cx, |workspace, cx| {
        assert!(!workspace.notes.open);
        let draft = workspace.new_session_draft().expect("note chat");
        assert_ne!(
            draft, &original,
            "the note starts a fresh chat, not another task's composer"
        );
        let draft = draft.read(cx);
        assert_eq!(draft.cwd(), cwd);
        let composer = draft.composer().read(cx);
        assert!(composer.draft(cx).is_none());
        assert_eq!(
            composer
                .note_presentation()
                .and_then(|presentation| presentation.note_card)
                .expect("attached note")
                .id,
            note.id
        );
    });
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer
            .draft(cx)
            .expect("original input")
            .text),
        "Another task in progress"
    );
    assert_eq!(fixture.calls("sessions.create").len(), creates);
}
