#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, Task, TestAppContext, VisualTestContext};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::git::{GitBranchParams, GitCreateBranchMethod};
use minicode_connection::minicode_protocol::sessions::WorkspaceMode;
use minicode_connection::minicode_protocol::sessions::{ProjectsList, ProjectsListParams};
use minicode_connection::minicode_protocol::worktrees::{
    WorktreesCreate, WorktreesCreateParams, WorktreesProject, WorktreesProjectParams,
};
use minicode_native::machine::Machine;
use minicode_native::source_control::workspace_picker::{
    Surface, WorkspacePicker, WorkspacePickerEvent,
};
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
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
        .center();
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.run_until_parked();
}

fn until<T>(
    picker: &Entity<WorkspacePicker>,
    cx: &mut VisualTestContext,
    label: &str,
    mut probe: impl FnMut(&WorkspacePicker) -> Option<T>,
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

struct Mounted<'a> {
    picker: Entity<WorkspacePicker>,
    cx: &'a mut VisualTestContext,
    events: Rc<RefCell<Vec<WorkspacePickerEvent>>>,
    _keep: (
        support::MockServer,
        tokio::runtime::Runtime,
        gpui::Subscription,
    ),
}

fn mount(
    cx: &mut TestAppContext,
    prepare: impl FnOnce(&Machine, &str, &mut TestAppContext),
) -> Option<Mounted<'_>> {
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        cx.set_reduce_motion(true);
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
    prepare(&machine, &cwd, cx);
    let (picker, cx) = cx.add_window_view(|_, cx| {
        WorkspacePicker::new(machine, cwd.clone(), WorkspaceMode::Current, None, cx)
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    let subscription = cx.update(|_, cx| {
        cx.subscribe(&picker, move |_, event: &WorkspacePickerEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
    });
    until(&picker, cx, "the branches load", |picker| {
        picker.branches().map(|_| ())
    });
    Some(Mounted {
        picker,
        cx,
        events,
        _keep: (server, runtime, subscription),
    })
}

fn sixteen_more_branches(machine: &Machine, cwd: &str, cx: &mut TestAppContext) {
    for index in 0..16 {
        let created = cx.update(|cx| {
            machine.request::<GitCreateBranchMethod>(
                GitBranchParams {
                    cwd: cwd.to_owned(),
                    name: format!("mc/base-{index:02}"),
                },
                cx,
            )
        });
        wait(cx, "git.createBranch", created).expect("a fixture branch");
    }
}

#[gpui::test]
fn a_base_list_of_fifteen_branches_or_fewer_has_no_search_row(cx: &mut TestAppContext) {
    let Some(Mounted { cx, _keep, .. }) = mount(cx, |_, _, _| {}) else {
        return;
    };
    click(cx, "workspace-mode");
    click(cx, "workspace-New worktree");
    click(cx, "workspace-base");
    assert!(
        cx.debug_bounds("workspace-base-0").is_some(),
        "the base list is open"
    );
    assert!(
        cx.debug_bounds("picker-search").is_none(),
        "a short base list has no search row"
    );
}

#[gpui::test]
fn choosing_a_new_worktree_starts_it_from_the_current_branch_until_a_base_is_picked(
    cx: &mut TestAppContext,
) {
    let Some(Mounted {
        picker,
        cx,
        events,
        _keep,
    }) = mount(cx, sixteen_more_branches)
    else {
        return;
    };
    let current = picker
        .read_with(cx, |picker, _| {
            picker.branches().and_then(|b| b.current.clone())
        })
        .expect("the demo project has a current branch");
    click(cx, "workspace-mode");
    assert_eq!(
        picker.read_with(cx, |picker, _| picker.surface()),
        Some(Surface::Mode)
    );
    click(cx, "workspace-New worktree");
    assert_eq!(
        events
            .borrow()
            .iter()
            .find(|event| matches!(event, WorkspacePickerEvent::ModeChanged { .. })),
        Some(&WorkspacePickerEvent::ModeChanged {
            mode: WorkspaceMode::Worktree,
            base: Some(current.clone()),
        })
    );
    assert_eq!(picker.read_with(cx, |picker, _| picker.surface()), None);
    click(cx, "workspace-base");
    assert_eq!(
        picker.read_with(cx, |picker, _| picker.surface()),
        Some(Surface::Base)
    );
    assert!(
        cx.debug_bounds("picker-search").is_some(),
        "more than fifteen bases show the search row"
    );
    cx.simulate_input("zzz-no-such-branch");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("workspace-base-0").is_none(),
        "the search filters the list"
    );
    cx.simulate_keystrokes("escape");
    assert_eq!(picker.read_with(cx, |picker, _| picker.surface()), None);
    assert!(events.borrow().contains(&WorkspacePickerEvent::Closed));
    click(cx, "workspace-base");
    click(cx, "workspace-base-0");
    let picked = events.borrow().iter().find_map(|event| match event {
        WorkspacePickerEvent::BaseChanged(base) => Some(base.clone()),
        _ => None,
    });
    assert_eq!(
        picked.as_deref(),
        Some(picker.read_with(cx, |picker, _| picker.base()).as_str())
    );
}

#[gpui::test]
fn an_inline_menu_lists_existing_worktrees_and_picking_one_selects_it(cx: &mut TestAppContext) {
    let prepare = |machine: &Machine, cwd: &str, cx: &mut TestAppContext| {
        let project = cx.update(|cx| {
            machine.request::<WorktreesProject>(
                WorktreesProjectParams {
                    cwd: cwd.to_owned(),
                },
                cx,
            )
        });
        let project_id = wait(cx, "worktrees.project", project)
            .expect("project")
            .project_id;
        let created = cx.update(|cx| {
            machine.request::<WorktreesCreate>(
                WorktreesCreateParams {
                    project_id,
                    branch: "mc/existing".into(),
                    base: Some("HEAD".into()),
                    existing: Some(false),
                    cwd: Some(cwd.to_owned()),
                    app: None,
                },
                cx,
            )
        });
        wait(cx, "worktrees.create", created).expect("a worktree");
    };
    let Some(Mounted {
        picker,
        cx,
        events,
        _keep,
    }) = mount(cx, prepare)
    else {
        return;
    };
    let answers: Rc<RefCell<Vec<Result<(), String>>>> = Rc::new(RefCell::new(vec![
        Ok(()),
        Err("The session is busy".to_owned()),
    ]));
    let picked: Rc<RefCell<Vec<String>>> = Rc::default();
    let (queue, log) = (answers.clone(), picked.clone());
    picker.update_in(cx, |picker, window, cx| {
        picker.select_worktrees_with(Rc::new(move |tree, _| {
            log.borrow_mut()
                .push(tree.branch.clone().unwrap_or_default());
            let answer = queue.borrow_mut().pop().expect("an answer per pick");
            Task::ready(answer)
        }));
        picker.open_inline(Surface::Mode, window, cx);
    });
    assert!(
        cx.debug_bounds("workspace-mode").is_none(),
        "an inline picker draws no trigger"
    );
    click(cx, "workspace-existing");
    let started = Instant::now();
    while cx.debug_bounds("workspace-tree-0").is_none() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the worktrees did not load"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    click(cx, "workspace-tree-0");
    assert_eq!(
        picker
            .read_with(cx, |picker, _| picker.pick_error().map(str::to_owned))
            .as_deref(),
        Some("The session is busy"),
        "a refused pick keeps the submenu open with its error"
    );
    assert_eq!(
        picker.read_with(cx, |picker, _| picker.surface()),
        Some(Surface::Mode)
    );
    click(cx, "workspace-tree-0");
    assert_eq!(*picked.borrow(), ["mc/existing", "mc/existing"]);
    assert_eq!(
        picker.read_with(cx, |picker, _| picker.surface()),
        None,
        "an accepted pick closes"
    );
    assert!(events.borrow().contains(&WorkspacePickerEvent::Closed));
}
