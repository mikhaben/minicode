#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, Task, TestAppContext};
use minicode_app_client::rules::workspace_tabs::{FilePaneTab, new_file_tab, new_terminal_file};
use minicode_connection::link::{CommandError, ConnectInfo};
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::sessions::{ProjectsList, ProjectsListParams};
use minicode_connection::minicode_protocol::worktrees::{
    RemovalReason, WorktreeRemoval, WorktreesCreate, WorktreesCreateParams, WorktreesRemove,
    WorktreesRemoveParams,
};
use minicode_native::machine::Machine;
use minicode_native::workspace::decks::new_id;
use minicode_native::workspace::preflight;

struct WindowTabs(Vec<FilePaneTab>);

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

fn window(cx: &mut TestAppContext) -> Entity<WindowTabs> {
    let tabs = cx.new(|_| WindowTabs(Vec::new()));
    let weak = tabs.downgrade();
    cx.update(|cx| {
        preflight::add_window(
            move |cx| weak.upgrade().map(|tabs| tabs.read(cx).0.clone()),
            cx,
        )
    });
    tabs
}

fn show(tabs: &Entity<WindowTabs>, files: Vec<FilePaneTab>, cx: &mut TestAppContext) {
    tabs.update(cx, |tabs, _| tabs.0 = files);
}

fn file(path: &str, cwd: &str) -> FilePaneTab {
    new_file_tab(new_id(), path, cwd, false, None, None)
}

#[gpui::test]
fn a_daemon_removal_hears_every_window_tab_inside_the_worktree(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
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
    cx.update(|cx| preflight::answer_for_every_window(&machine, cx));
    let focused = window(cx);
    let second = window(cx);

    let projects =
        cx.update(|cx| machine.request::<ProjectsList>(ProjectsListParams { app: None }, cx));
    let project = wait(cx, "projects.list", projects).expect("projects")[0].clone();
    let create = cx.update(|cx| {
        machine.request::<WorktreesCreate>(
            WorktreesCreateParams {
                project_id: project.id.clone(),
                branch: "mc/native-preflight".into(),
                base: Some("HEAD".into()),
                existing: None,
                cwd: None,
                app: None,
            },
            cx,
        )
    });
    let root = wait(cx, "worktrees.create", create)
        .expect("a worktree")
        .worktree
        .path;
    let remove = |cx: &mut TestAppContext| -> Result<WorktreeRemoval, CommandError> {
        let task = cx.update(|cx| {
            machine.request::<WorktreesRemove>(
                WorktreesRemoveParams {
                    project_id: project.id.clone(),
                    path: root.clone(),
                    force: Some(false),
                    keep_sessions: Some(false),
                    app: None,
                },
                cx,
            )
        });
        wait(cx, "worktrees.remove", task)
    };
    let refused = |cx: &mut TestAppContext| {
        let removal = remove(cx).expect("the removal answers");
        assert!(!removal.removed, "{removal:?}");
        assert_eq!(removal.reason, Some(RemovalReason::OpenEditors));
        removal.detail.unwrap_or_default()
    };
    let inside = format!("{root}/src/a.ts");

    show(&focused, vec![file(&inside, &root)], cx);
    assert_eq!(
        refused(cx),
        format!("editor: {inside}\neditor: {root}"),
        "a clean file tab inside the worktree blocks"
    );

    show(
        &focused,
        vec![file(&inside, &root), file(&inside, &root)],
        cx,
    );
    assert_eq!(
        refused(cx),
        format!("editor: {inside}\neditor: {root}"),
        "two tabs on one file give one blocker"
    );

    let shell = format!("{root}/src");
    show(
        &focused,
        vec![new_terminal_file(new_id(), &shell, None, None)],
        cx,
    );
    assert_eq!(
        refused(cx),
        format!("terminal: {shell}"),
        "a terminal whose cwd is inside blocks as a terminal"
    );

    show(&focused, Vec::new(), cx);
    show(&second, vec![file(&inside, &root)], cx);
    assert_eq!(
        refused(cx),
        format!("editor: {inside}\neditor: {root}"),
        "tabs in a second window count"
    );

    show(&second, vec![file("/elsewhere/b.ts", "/elsewhere")], cx);
    let removal = remove(cx).expect("the removal answers");
    assert!(
        removal.removed,
        "an unrelated path gives no blockers: {removal:?}"
    );
    drop(server);
}
