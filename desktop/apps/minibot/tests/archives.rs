use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use std::cell::RefCell;
use std::rc::Rc;

use minibot_native::settings::archives::{
    AfterRead, ArchiveDialog, ArchiveEvent, ArchiveGroup, ArchiveOp, ArchivedChat, Archives, OpKey,
    OpState,
};
use minicode_connection::machines::MachineId;
use minicode_theme::MiniMode;
use minicode_ui::a11y::{Control, Tree};

const NOW: i64 = 1_800_000_000_000;

fn chat(machine: &str, id: &str) -> ArchivedChat {
    ArchivedChat {
        machine: MachineId(machine.into()),
        project_id: "p".into(),
        session_id: id.into(),
        title: String::new(),
        fresh: true,
        updated_at: NOW,
    }
}

fn loaded(machine: &str, name: &str) -> ArchiveGroup {
    let mut group = ArchiveGroup::new(MachineId(machine.into()), name.into());
    group.expect(Vec::new());
    group
}

fn page(
    cx: &mut TestAppContext,
    groups: Vec<ArchiveGroup>,
    chats: Vec<ArchivedChat>,
) -> (Entity<Archives>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
    let (view, cx) = cx.add_window_view(move |_, _| {
        let mut archives = Archives::new(MachineId::local(), "This Mac".into(), Some(7));
        archives.groups = groups;
        archives.chats = chats;
        archives
    });
    cx.run_until_parked();
    (view, cx)
}

fn drawn(cx: &mut VisualTestContext, id: &'static str) -> bool {
    cx.debug_bounds(id).is_some()
}

#[gpui::test]
fn several_machines_each_get_their_own_group(cx: &mut TestAppContext) {
    let atlas = ArchiveGroup::new(MachineId("atlas".into()), "Atlas".into());
    let (_, cx) = page(
        cx,
        vec![loaded("local", "This Mac"), atlas],
        vec![chat("local", "a"), chat("local", "b")],
    );
    assert!(drawn(cx, "archives-local"));
    assert!(drawn(cx, "archives-atlas"));
    assert!(drawn(cx, "archives-loading"), "Atlas is still reading");
    assert!(drawn(cx, "restore-local-a") && drawn(cx, "restore-local-b"));
    assert!(drawn(cx, "delete-all-archived-local"));
    assert!(!drawn(cx, "delete-all-archived-atlas"));
}

#[gpui::test]
fn one_machine_with_nothing_archived_shows_the_empty_state_alone(cx: &mut TestAppContext) {
    let (_, cx) = page(cx, vec![loaded("local", "This Mac")], Vec::new());
    assert!(drawn(cx, "state-panel"));
    assert!(!drawn(cx, "archives-local"));
}

#[gpui::test]
fn one_machine_still_reading_shows_its_group_loading(cx: &mut TestAppContext) {
    let reading = ArchiveGroup::new(MachineId::local(), "This Mac".into());
    let (_, cx) = page(cx, vec![reading], Vec::new());
    assert!(drawn(cx, "archives-local"));
    assert!(drawn(cx, "archives-loading"));
    assert!(!drawn(cx, "state-panel"));
}

#[test]
fn a_machine_is_read_once_every_project_has_listed() {
    let mut group = ArchiveGroup::new(MachineId::local(), "This Mac".into());
    group.expect(vec!["p1".into(), "p2".into()]);
    assert!(!group.loaded);
    group.listed("p1");
    assert!(!group.loaded);
    group.listed("p2");
    assert!(group.loaded);
    group.restart();
    assert!(!group.loaded);
}

fn configured(
    cx: &mut TestAppContext,
    set: impl FnOnce(&mut Archives) + 'static,
) -> (
    Entity<Archives>,
    Rc<RefCell<Vec<ArchiveEvent>>>,
    &mut VisualTestContext,
) {
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    let (view, cx) = cx.add_window_view(move |_, cx| {
        cx.subscribe_self(move |_, event: &ArchiveEvent, _| seen.borrow_mut().push(event.clone()))
            .detach();
        let mut archives = Archives::new(MachineId::local(), "This Mac".into(), Some(7));
        archives.groups = vec![loaded("local", "This Mac")];
        set(&mut archives);
        archives
    });
    cx.run_until_parked();
    (view, events, cx)
}

#[gpui::test]
fn an_uncertain_restore_offers_retry_with_its_command(cx: &mut TestAppContext) {
    let (_, events, cx) = configured(cx, |archives| {
        archives.chats = vec![chat("local", "a"), chat("local", "b")];
        archives.operations.insert(
            OpKey::of(&chat("local", "a"), ArchiveOp::Restore),
            OpState::Uncertain("cmd-1".into()),
        );
        archives.operations.insert(
            OpKey::of(&chat("local", "gone"), ArchiveOp::Delete),
            OpState::Uncertain("cmd-2".into()),
        );
        archives.operations.insert(
            OpKey::of(&chat("local", "b"), ArchiveOp::Delete),
            OpState::Pending,
        );
    });
    assert!(!drawn(cx, "retry-delete-b"), "a pending delete only waits");
    assert!(
        drawn(cx, "retry-delete-gone"),
        "an outcome stays after its row has left"
    );
    let retry = cx.debug_bounds("retry-restore-a").expect("Retry action");
    cx.simulate_click(retry.center(), Modifiers::none());
    let events = events.borrow();
    assert!(
        matches!(events.as_slice(), [ArchiveEvent::Retry { key, command_id }]
            if key.session_id == "a" && key.op == ArchiveOp::Restore && command_id == "cmd-1"),
        "{events:?}"
    );
}

#[gpui::test]
fn archive_after_offers_choices_only_when_read_and_online(cx: &mut TestAppContext) {
    let (archives, _, cx) = configured(cx, |archives| {
        archives.after.read = AfterRead::Ready;
        archives.after.online = true;
    });
    assert!(drawn(cx, "archive-after-choice"));
    assert!(!drawn(cx, "archive-after-note"));
    cx.update(|_, cx| {
        archives.update(cx, |archives, cx| {
            archives.after.online = false;
            cx.notify();
        })
    });
    cx.run_until_parked();
    assert!(!drawn(cx, "archive-after-choice"));
    assert!(drawn(cx, "archive-after-value"));
    assert_eq!(
        cx.update(|_, cx| archives.read(cx).after_note()),
        Some("This Mac is offline".into())
    );
}

#[gpui::test]
fn archive_after_read_failure_offers_retry_and_a_failed_save_says_so(cx: &mut TestAppContext) {
    let (archives, events, cx) = configured(cx, |archives| {
        archives.after.read = AfterRead::Failed("settings: refused".into());
        archives.after.online = true;
        archives.after.save_error = Some("busy".into());
    });
    assert!(
        !drawn(cx, "archive-after-value"),
        "nothing to show until read"
    );
    assert!(drawn(cx, "archive-after-error"));
    assert_eq!(
        cx.update(|_, cx| archives.read(cx).after_note()),
        Some("settings: refused".into())
    );
    let retry = cx.debug_bounds("archive-after-retry").expect("Retry");
    cx.simulate_click(retry.center(), Modifiers::none());
    assert!(matches!(
        events.borrow().as_slice(),
        [ArchiveEvent::RetryAfter]
    ));
}

#[test]
fn archive_after_notes_follow_reacts_order() {
    let mut archives = Archives::new(MachineId::local(), "This Mac".into(), Some(7));
    assert_eq!(
        archives.after_note().as_deref(),
        Some("This Mac is offline")
    );
    archives.after.online = true;
    assert_eq!(archives.after_note().as_deref(), Some("Loading…"));
    archives.after.read = AfterRead::Ready;
    assert_eq!(archives.after_note(), None);
    archives.after.saving = Some(Some(30));
    assert_eq!(archives.after_note().as_deref(), Some("Saving…"));
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn deleted(events: &Rc<RefCell<Vec<ArchiveEvent>>>) -> Vec<Vec<String>> {
    events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            ArchiveEvent::Delete(chats) => {
                Some(chats.iter().map(|chat| chat.session_id.clone()).collect())
            }
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn delete_all_archived_asks_first_and_cancel_keeps_every_chat(cx: &mut TestAppContext) {
    let (archives, events, cx) = configured(cx, |archives| {
        archives.chats = vec![chat("local", "a"), chat("local", "b")];
    });
    click(cx, "delete-all-archived-local");
    assert!(
        drawn(cx, "delete-archives-dialog"),
        "the confirmation opens"
    );
    assert!(matches!(
        cx.update(|_, cx| archives.read(cx).dialog.clone()),
        Some(ArchiveDialog::DeleteAll(chats)) if chats.len() == 2
    ));
    assert!(
        deleted(&events).is_empty(),
        "nothing is deleted before confirm"
    );
    click(cx, "cancel-delete-archives");
    assert!(!drawn(cx, "delete-archives-dialog"));
    assert!(deleted(&events).is_empty(), "Cancel deletes nothing");
    assert!(drawn(cx, "restore-local-a") && drawn(cx, "restore-local-b"));
}

#[gpui::test]
fn confirming_delete_all_sends_the_delete_for_every_archived_chat(cx: &mut TestAppContext) {
    let (archives, events, cx) = configured(cx, |archives| {
        archives.chats = vec![chat("local", "a"), chat("local", "b"), chat("local", "c")];
    });
    click(cx, "delete-all-archived-local");
    click(cx, "confirm-delete-archives");
    assert_eq!(deleted(&events), vec![vec!["a", "b", "c"]]);
    assert!(cx.update(|_, cx| archives.read(cx).dialog.is_none()));
}

#[gpui::test]
fn delete_all_archived_draws_the_planned_title_and_buttons(cx: &mut TestAppContext) {
    let (_, _, cx) = configured(cx, |archives| {
        archives.chats = vec![chat("local", "a"), chat("local", "b")];
    });
    cx.simulate_a11y_activation();
    let controls = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            window.refresh();
            window.simulate_next_frame(cx);
        });
        cx.update(|window, _| Tree::read(window).expect("a11y tree").controls())
    };
    let page = controls(cx);
    assert!(
        page.contains(&Control::new("Button", "Delete all archived")),
        "{page:?}"
    );
    click(cx, "delete-all-archived-local");
    let open = controls(cx);
    assert!(
        open.contains(&Control::new("Dialog", "Delete all archived chats?")),
        "{open:?}"
    );
    assert!(
        open.contains(&Control::new("Button", "Delete all")),
        "{open:?}"
    );
}

#[gpui::test]
fn deleting_one_archived_chat_asks_and_confirm_sends_only_it(cx: &mut TestAppContext) {
    let (_, events, cx) = configured(cx, |archives| {
        archives.chats = vec![chat("local", "a"), chat("local", "b")];
    });
    click(cx, "delete-local-a");
    assert!(drawn(cx, "delete-archives-dialog"));
    assert!(deleted(&events).is_empty());
    click(cx, "confirm-delete-archives");
    assert_eq!(deleted(&events), vec![vec!["a"]]);
}

#[gpui::test]
fn the_archive_after_choice_opens_its_options_and_saves_a_pick(cx: &mut TestAppContext) {
    let (archives, events, cx) = configured(cx, |archives| {
        archives.after.read = AfterRead::Ready;
        archives.after.online = true;
    });
    click(cx, "archive-after-choice");
    assert!(drawn(cx, "archive-after-dialog"));
    assert!(drawn(cx, "archive-after-None") && drawn(cx, "archive-after-Some(1)"));
    click(cx, "archive-after-Some(30)");
    assert!(matches!(
        events.borrow().as_slice(),
        [ArchiveEvent::After { days: Some(30), .. }]
    ));
    assert!(cx.update(|_, cx| archives.read(cx).dialog.is_none()));
}
