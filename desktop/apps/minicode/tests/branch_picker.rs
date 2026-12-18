#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, Task, TestAppContext, VisualTestContext};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::git::{GitBranchParams, GitCreateBranchMethod};
use minicode_connection::minicode_protocol::sessions::{ProjectsList, ProjectsListParams};
use minicode_native::machine::Machine;
use minicode_native::source_control::branch_picker::{BranchPicker, BranchPickerEvent};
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

fn current_branch(
    picker: &Entity<BranchPicker>,
    cx: &mut VisualTestContext,
    label: &str,
    want: impl Fn(&str) -> bool,
) -> String {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let current = picker.read_with(cx, |picker, _| {
            picker
                .branches()
                .and_then(|branches| branches.current.clone())
        });
        if let Some(current) = current.filter(|current| want(current)) {
            return current;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{label} did not happen"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn typing_a_new_name_creates_it_and_picking_a_row_checks_it_out(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        minicode_ui::field::bind_keys(cx);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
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
    let (picker, cx) = cx.add_window_view({
        let machine = machine.clone();
        let cwd = cwd.clone();
        move |_, cx| BranchPicker::new(machine, cwd, cx)
    });
    let changed = Rc::new(Cell::new(0));
    let counted = changed.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&picker, move |_, event: &BranchPickerEvent, _| {
            if *event == BranchPickerEvent::Changed {
                counted.set(counted.get() + 1);
            }
        })
    });
    current_branch(&picker, cx, "the branches load", |_| true);

    picker.update_in(cx, |picker, window, cx| picker.toggle(window, cx));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("picker-search").is_none(),
        "a list of fifteen branches or fewer has no search row"
    );
    let create = cx
        .debug_bounds("branch-picker-create")
        .expect("the New branch row");
    cx.simulate_click(create.center(), gpui::Modifiers::none());
    cx.simulate_input("mc/short");
    cx.simulate_keystrokes("enter");
    current_branch(&picker, cx, "the New branch row creates", |current| {
        current == "mc/short"
    });
    assert_eq!(changed.get(), 1);

    for index in 0..16 {
        let created = cx.update(|_, cx| {
            machine.request::<GitCreateBranchMethod>(
                GitBranchParams {
                    cwd: cwd.clone(),
                    name: format!("mc/long-{index:02}"),
                },
                cx,
            )
        });
        wait(cx, "git.createBranch", created).expect("a fixture branch");
    }
    picker.update(cx, |picker, cx| picker.reload(cx));
    let start = current_branch(&picker, cx, "the long list loads", |current| {
        current == "mc/long-15"
    });

    picker.update_in(cx, |picker, window, cx| picker.toggle(window, cx));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("picker-search").is_some(),
        "more than fifteen branches show the search row"
    );
    cx.simulate_input("mc/picked");
    cx.simulate_keystrokes("enter");
    current_branch(&picker, cx, "the typed branch is created", |current| {
        current == "mc/picked"
    });
    assert_eq!(changed.get(), 2);
    assert!(
        !picker.read_with(cx, |picker, _| picker.is_open()),
        "a finished switch closes the menu"
    );

    picker.update_in(cx, |picker, window, cx| picker.toggle(window, cx));
    cx.simulate_input(&start);
    cx.simulate_keystrokes("enter");
    current_branch(&picker, cx, "the picked row is checked out", |current| {
        current == start
    });
    assert_eq!(changed.get(), 3);
}
