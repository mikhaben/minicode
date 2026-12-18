use super::*;
use crate::inbox::control_tests::{mount_shell, tab_activate};
use crate::settings::flow_tests::until;
use gpui::TestAppContext;

#[gpui::test]
fn workspace_choices_and_existing_rows_are_keyboard_reachable_and_refusal_keeps_the_choice_open(
    cx: &mut TestAppContext,
) {
    let (_inbox, cx, fixture) = mount_shell(cx);
    let attempts = Rc::new(std::cell::RefCell::new(Vec::new()));
    let selected = attempts.clone();
    let picker = cx.update(|_, cx| {
        cx.new(|cx| {
            let mut picker = WorkspacePicker::new(
                fixture.machine.clone(),
                "/Users/demo/code/minicode".into(),
                WorkspaceMode::Current,
                None,
                cx,
            );
            picker.offer_settings();
            picker.select_worktrees_with(Rc::new(move |tree, _| {
                let mut selected = selected.borrow_mut();
                selected.push(tree.path);
                Task::ready(if selected.len() == 1 {
                    Err("synthetic selection refusal".into())
                } else {
                    Ok(())
                })
            }));
            picker
        })
    });
    crate::workspace::linked_panels::tests::isolate_surface(
        fixture.workspace(),
        picker.clone().into(),
        cx,
    );
    until(cx, "workspace branch loaded", |cx| picker.read(cx).settled);
    tab_activate(cx, "Button", "Workspace Current checkout", "enter");
    tab_activate(cx, "Button", "New worktree", "space");
    assert_eq!(
        picker.read_with(cx, |picker, _| picker.mode),
        WorkspaceMode::Worktree
    );
    tab_activate(cx, "Button", "From main", "enter");
    tab_activate(cx, "ListBoxOption", "main", "space");
    assert!(picker.read_with(cx, |picker, _| picker.open.is_none()));
    tab_activate(cx, "Button", "Workspace New worktree", "space");
    tab_activate(cx, "Button", "Existing worktree…", "enter");
    until(cx, "existing worktrees loaded", |cx| {
        picker.read(cx).worktrees.is_some()
    });
    let tree = picker.read_with(cx, |picker, _| {
        existing_worktrees(
            picker
                .worktrees
                .as_ref()
                .expect("answer")
                .as_ref()
                .expect("worktrees"),
        )[0]
        .clone()
    });
    let label = worktree_name(&tree);
    tab_activate(cx, "MenuItem", &label, "space");
    assert_eq!(
        picker.read_with(cx, |picker, _| picker.pick_error.clone()),
        Some("synthetic selection refusal".into())
    );
    assert!(picker.read_with(cx, |picker, _| picker.worktree_menu));
    tab_activate(cx, "MenuItem", &label, "enter");
    assert!(picker.read_with(cx, |picker, _| picker.open.is_none()));
    assert_eq!(*attempts.borrow(), [tree.path.clone(), tree.path]);
}
