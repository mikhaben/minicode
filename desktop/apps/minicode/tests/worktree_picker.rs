#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, Task, TestAppContext, VisualTestContext};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::sessions::{ProjectsList, ProjectsListParams};
use minicode_native::machine::Machine;
use minicode_native::source_control::worktree_picker::{WorktreePicker, WorktreePickerEvent};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

fn wait<T: 'static>(cx: &mut TestAppContext, label: &str, task: Task<T>) -> T {
    let slot = Rc::new(RefCell::new(None));
    let filled = slot.clone();
    cx.foreground_executor()
        .spawn(async move { *filled.borrow_mut() = Some(task.await) })
        .detach();
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if let Some(value) = slot.borrow_mut().take() {
            return value;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{label} did not answer"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
        .center();
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.run_until_parked();
}

fn until<T>(
    picker: &Entity<WorktreePicker>,
    cx: &mut VisualTestContext,
    label: &str,
    mut probe: impl FnMut(&WorktreePicker) -> Option<T>,
) -> T {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if let Some(found) = picker.read_with(cx, |picker, _| probe(picker)) {
            return found;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{label} did not happen"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn a_worktree_created_from_the_picker_is_selected_and_the_branch_switcher_opens_in_place(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        minicode_ui::field::bind_keys(cx);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
    let faults = support::mock_fault::FaultControl::open(runtime.handle(), &server);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let machine = cx.update(|cx| {
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), support::options()));
        Machine::local(machines, source, cx)
    });
    let projects =
        cx.update(|cx| machine.request::<ProjectsList>(ProjectsListParams { app: None }, cx));
    let cwd = wait(cx, "projects.list", projects).expect("projects")[0]
        .cwd
        .clone();
    let (picker, cx) = cx
        .add_window_view(|_, cx| WorktreePicker::new(machine, cwd.clone(), cwd.clone(), false, cx));
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&picker, move |_, event: &WorktreePickerEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
    });
    until(&picker, cx, "the working copies load", |picker| {
        picker.data().map(|_| ())
    });

    picker.update_in(cx, |picker, window, cx| picker.toggle(window, cx));
    assert!(picker.read_with(cx, |picker, _| picker.is_open()));
    click(cx, "working-copy-create");
    let dialog = picker
        .read_with(cx, |picker, _| picker.create_dialog())
        .expect("Create worktree… opens the dialog");
    faults.send(serde_json::json!({ "action": "hold", "method": "worktrees.list" }));
    dialog.update(cx, |dialog, cx| {
        dialog.set_name("mc/picker-created", cx);
        dialog.confirm(cx);
    });
    let selected = until(&picker, cx, "the created worktree is selected", |_| {
        events.borrow().iter().find_map(|event| match event {
            WorktreePickerEvent::Select(tree) => Some(tree.clone()),
            _ => None,
        })
    });
    assert_eq!(selected.branch.as_deref(), Some("mc/picker-created"));
    assert!(!selected.is_main);
    picker.update(cx, |picker, cx| picker.selection_finished(Ok(()), cx));
    picker.read_with(cx, |picker, _| {
        assert!(picker.create_dialog().is_none());
        assert!(!picker.is_open());
        assert!(
            picker.data().is_some_and(|data| {
                !data.worktrees.iter().any(|tree| tree.path == selected.path)
            })
        );
    });

    picker.update_in(cx, |picker, window, cx| picker.toggle(window, cx));
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    faults.send(serde_json::json!({ "action": "release", "method": "worktrees.list" }));
    until(&picker, cx, "the created worktree is listed", |picker| {
        picker
            .data()
            .filter(|data| data.worktrees.iter().any(|tree| tree.path == selected.path))
            .map(|_| ())
    });
    click(cx, "working-copy-branch");
    let branches = picker
        .read_with(cx, |picker, _| picker.branch_picker())
        .expect("the branch switcher replaces the trigger");
    assert!(branches.read_with(cx, |branches, _| branches.is_open()));
    cx.simulate_keystrokes("escape");
    until(&picker, cx, "the trigger comes back", |picker| {
        picker.branch_picker().is_none().then_some(())
    });
}
