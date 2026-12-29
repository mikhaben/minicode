use super::*;
use gpui::{TestAppContext, size};
use minicode_app_core::testing::keyboard::tab_activate;
use minicode_app_core::testing::{MachineFixture as Fixture, until};
use std::rc::Rc;

struct Host(Entity<WorktreePicker>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_key_down(minicode_ui::focus::traverse)
            .child(self.0.clone())
    }
}

#[gpui::test]
fn the_removed_worktree_picker_exposes_rows_create_and_manage_to_the_keyboard(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let events = Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let picker = cx.new(|cx| {
        let mut picker = WorktreePicker::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            "/synthetic/gone".into(),
            true,
            cx,
        );
        picker.offer_manage(true, cx);
        picker
    });
    let _events = cx.update(|cx| {
        cx.subscribe(&picker, move |picker, event: &WorktreePickerEvent, cx| {
            output.borrow_mut().push(event.clone());
            if matches!(event, WorktreePickerEvent::Select(_)) {
                picker.update(cx, |picker, cx| picker.selection_finished(Ok(()), cx));
            }
        })
    });
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        Host(picker.clone())
    });
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.simulate_a11y_activation();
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
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let events = Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let picker = cx.new(|cx| {
        WorktreePicker::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            "/synthetic/gone".into(),
            true,
            cx,
        )
    });
    let _events = cx.update(|cx| {
        cx.subscribe(&picker, move |_, event: &WorktreePickerEvent, _| {
            output.borrow_mut().push(event.clone());
        })
    });
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        Host(picker.clone())
    });
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.simulate_a11y_activation();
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
