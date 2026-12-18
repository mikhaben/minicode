use super::*;
use crate::inbox::control_tests::{mount_shell, tab_activate};
use crate::settings::flow_tests::until;
use gpui::TestAppContext;
use std::rc::Rc;

#[gpui::test]
fn the_removed_worktree_picker_exposes_rows_create_and_manage_to_the_keyboard(
    cx: &mut TestAppContext,
) {
    let (_inbox, cx, fixture) = mount_shell(cx);
    let events = Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let picker = cx.update(|_, cx| {
        cx.new(|cx| {
            let mut picker = WorktreePicker::new(
                fixture.machine.clone(),
                "/Users/demo/code/minicode".into(),
                "/synthetic/gone".into(),
                true,
                cx,
            );
            picker.offer_manage(true, cx);
            picker
        })
    });
    let _events = cx.update(|_, cx| {
        cx.subscribe(&picker, move |picker, event: &WorktreePickerEvent, cx| {
            output.borrow_mut().push(event.clone());
            if matches!(event, WorktreePickerEvent::Select(_)) {
                picker.update(cx, |picker, cx| picker.selection_finished(Ok(()), cx));
            }
        })
    });
    crate::workspace::linked_panels::tests::isolate_surface(
        fixture.workspace(),
        picker.clone().into(),
        cx,
    );
    tab_activate(cx, "Button", NO_BRANCH_LABEL, "enter");
    until(cx, "working copies loaded", |cx| {
        picker.read(cx).data.is_some()
    });
    let tree = picker.read_with(cx, |picker, _| {
        picker
            .data
            .as_ref()
            .expect("worktrees")
            .worktrees
            .iter()
            .find(|tree| !tree.missing && !tree.is_main)
            .expect("existing worktree")
            .clone()
    });
    tab_activate(cx, "Button", &tree_title(&tree), "space");
    assert!(events.borrow().contains(&WorktreePickerEvent::Select(tree)));
    assert!(!picker.read_with(cx, |picker, _| picker.open));
    tab_activate(cx, "Button", NO_BRANCH_LABEL, "space");
    tab_activate(cx, "Button", "Manage worktrees…", "enter");
    assert_eq!(events.borrow().last(), Some(&WorktreePickerEvent::Manage));
    tab_activate(cx, "Button", NO_BRANCH_LABEL, "enter");
    tab_activate(cx, "Button", "Create worktree…", "space");
    assert!(picker.read_with(cx, |picker, _| picker.create_dialog().is_some()));
    tab_activate(cx, "Button", "Cancel", "enter");
    assert!(picker.read_with(cx, |picker, _| picker.create_dialog().is_none()));
}

#[gpui::test]
fn rows_under_a_still_pointer_keep_the_keyboard_selection_when_the_list_shifts(
    cx: &mut TestAppContext,
) {
    let (_inbox, cx, fixture) = mount_shell(cx);
    let events = Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let picker = cx.update(|_, cx| {
        cx.new(|cx| {
            WorktreePicker::new(
                fixture.machine.clone(),
                "/Users/demo/code/minicode".into(),
                "/synthetic/gone".into(),
                true,
                cx,
            )
        })
    });
    let _events = cx.update(|_, cx| {
        cx.subscribe(&picker, move |_, event: &WorktreePickerEvent, _| {
            output.borrow_mut().push(event.clone());
        })
    });
    crate::workspace::linked_panels::tests::isolate_surface(
        fixture.workspace(),
        picker.clone().into(),
        cx,
    );
    tab_activate(cx, "Button", NO_BRANCH_LABEL, "enter");
    until(cx, "working copies loaded", |cx| {
        picker.read(cx).data.is_some()
    });
    minicode_launch::testing::render_frame(cx);
    let rows = picker.read_with(cx, |picker, cx| picker.rows(cx));
    assert!(rows.len() >= 2, "two working copies to move between");
    let active = |cx: &mut gpui::VisualTestContext| {
        picker.read_with(cx, |picker, cx| picker.active(&picker.rows(cx)))
    };
    let pointer = cx
        .debug_bounds("working-copy-1")
        .expect("second row")
        .center();
    cx.simulate_mouse_move(pointer, None, gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        active(cx),
        1,
        "a real pointer move selects the row under it"
    );
    picker.update(cx, |picker, cx| {
        picker.selection_finished(Err("synthetic refusal".into()), cx)
    });
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    let shifted = cx
        .debug_bounds("working-copy-1")
        .expect("second row")
        .center();
    assert_ne!(
        shifted, pointer,
        "the refusal grew the list and moved its rows"
    );
    assert_eq!(
        active(cx),
        1,
        "rows sliding under a still pointer do not change the selection"
    );
    cx.simulate_keystrokes("up");
    cx.run_until_parked();
    assert_eq!(active(cx), 0, "the keyboard moves the selection");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        events.borrow().last(),
        Some(&WorktreePickerEvent::Select(rows[0].clone())),
        "Enter acts on the keyboard selection"
    );
}
