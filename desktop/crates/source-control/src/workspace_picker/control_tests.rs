use super::*;
use gpui::{TestAppContext, size};
use minicode_app_core::testing::keyboard::tab_activate;
use minicode_app_core::testing::{MachineFixture as Fixture, until};

struct Host(Entity<WorkspacePicker>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_key_down(minicode_ui::focus::traverse)
            .child(self.0.clone())
    }
}

#[gpui::test]
fn workspace_choices_and_existing_rows_are_keyboard_reachable_and_refusal_keeps_the_choice_open(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let attempts = Rc::new(std::cell::RefCell::new(Vec::new()));
    let selected = attempts.clone();
    let picker = cx.new(|cx| {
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
    });
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        Host(picker.clone())
    });
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.simulate_a11y_activation();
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
