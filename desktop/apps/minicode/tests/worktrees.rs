#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use minicode_app_core::background::{self, Background};
use minicode_app_core::testing::keyboard;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, Task, TestAppContext, VisualTestContext};
use minicode_app_client::rules::workspace_tabs::{FilePaneTab, new_file_tab, new_terminal_file};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::sessions::{
    ProjectsList, ProjectsListParams, SessionDeleteParams, SessionsCreate, SessionsDelete,
};
use minicode_connection::minicode_protocol::worktrees::{WorktreesCreate, WorktreesCreateParams};
use minicode_native::machine::Machine;
use minicode_native::project_picker::worktree_picker;
use minicode_native::workspace::decks::new_id;
use minicode_native::workspace::preflight;
use minicode_source_control::worktrees::WorktreesPage;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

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

fn until<V: 'static, T>(
    view: &Entity<V>,
    cx: &mut VisualTestContext,
    label: &str,
    mut probe: impl FnMut(&V) -> Option<T>,
) -> T {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if let Some(found) = view.read_with(cx, |view, _| probe(view)) {
            return found;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{label} did not happen"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn settled(
    page: &Entity<WorktreesPage>,
    cx: &mut VisualTestContext,
    label: &str,
) -> (String, String) {
    let background = cx.update(|_, cx| Background::shared(cx));
    let (id, title, problem) = until(&background, cx, label, |background| {
        background
            .shown()
            .find(|(_, work)| !work.running())
            .map(|(id, work)| {
                (
                    id,
                    work.title.to_string(),
                    work.problem.clone().unwrap_or_default().to_string(),
                )
            })
    });
    cx.update(|_, cx| background::dismiss(id, cx));
    page.update(cx, |_, cx| cx.notify());
    (title, problem)
}

fn listed(page: &WorktreesPage, path: &str) -> Option<bool> {
    page.data()
        .map(|data| data.worktrees.iter().any(|tree| tree.path == path))
}

#[gpui::test]
fn the_delete_dialog_names_each_tab_inside_and_deletes_once_they_close(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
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
    let tabs = cx.new(|_| WindowTabs(Vec::new()));
    let weak = tabs.downgrade();
    cx.update(|cx| {
        preflight::add_window(
            move |cx| weak.upgrade().map(|tabs| tabs.read(cx).0.clone()),
            cx,
        )
    });

    let projects =
        cx.update(|cx| machine.request::<ProjectsList>(ProjectsListParams { app: None }, cx));
    let project = wait(cx, "projects.list", projects).expect("projects")[0].clone();
    let create = cx.update(|cx| {
        machine.request::<WorktreesCreate>(
            WorktreesCreateParams {
                project_id: project.id.clone(),
                branch: "mc/native-delete".into(),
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
    let inside = format!("{root}/src/main.ts");
    tabs.update(cx, |tabs, _| {
        tabs.0 = vec![new_file_tab(new_id(), &inside, &root, false, None, None)]
    });

    let cwd = project.cwd.clone();
    let (page, cx) =
        cx.add_window_view(|_, cx| WorktreesPage::new(machine, cwd, true, worktree_picker, cx));
    until(&page, cx, "the worktree is listed", |page| {
        listed(page, &root).filter(|&listed| listed)
    });
    let refused = |cx: &mut VisualTestContext| {
        page.update(cx, |page, cx| {
            page.start_delete(&root, cx);
            page.confirm_delete(cx);
            assert!(page.deleting().is_none(), "the window closes at once");
        });
        let problem = settled(&page, cx, "the removal is refused");
        page.read_with(cx, |page, _| assert_eq!(listed(page, &root), Some(true)));
        problem
    };
    assert_eq!(
        refused(cx),
        (
            "Couldn’t delete mc/native-delete".to_owned(),
            format!("editor: {inside}\neditor: {root}")
        )
    );

    let shell = format!("{root}/src");
    tabs.update(cx, |tabs, _| {
        tabs.0 = vec![new_terminal_file(new_id(), &shell, None, None)]
    });
    assert_eq!(refused(cx).1, format!("terminal: {shell}"));

    tabs.update(cx, |tabs, _| tabs.0.clear());
    page.update(cx, |page, cx| {
        page.start_delete(&root, cx);
        page.confirm_delete(cx);
    });
    until(&page, cx, "the worktree leaves the list", |page| {
        (listed(page, &root) == Some(false)).then_some(())
    });
}

#[gpui::test]
fn deleting_the_selected_worktree_with_its_sessions_deletes_them_and_returns_to_the_main_checkout(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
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
    cx.update(|cx| preflight::add_window(|_| Some(Vec::new()), cx));
    let projects =
        cx.update(|cx| machine.request::<ProjectsList>(ProjectsListParams { app: None }, cx));
    let project = wait(cx, "projects.list", projects).expect("projects")[0].clone();
    let create = cx.update(|cx| {
        machine.request::<WorktreesCreate>(
            WorktreesCreateParams {
                project_id: project.id.clone(),
                branch: "mc/native-sessions".into(),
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
    let params = serde_json::from_value(serde_json::json!({
        "projectId": project.id, "harness": "claude", "model": "claude:sonnet-5",
        "runtimeMode": "full-access", "worktreeCwd": root,
    }))
    .expect("a create in the worktree");
    let created = cx.update(|cx| machine.request::<SessionsCreate>(params, cx));
    let session = wait(cx, "sessions.create", created)
        .expect("a session")
        .session_id;

    let (page, cx) = cx.add_window_view(|_, cx| {
        WorktreesPage::new(machine.clone(), root.clone(), true, worktree_picker, cx)
    });
    until(&page, cx, "the worktree lists its session", |page| {
        page.data()?
            .worktrees
            .iter()
            .any(|tree| tree.path == root && tree.session_ids.contains(&session))
            .then_some(())
    });
    page.update(cx, |page, cx| {
        page.start_delete(&root, cx);
        page.set_delete_sessions(true, cx);
        page.confirm_delete(cx);
    });
    until(
        &page,
        cx,
        "the worktree and its sessions are deleted",
        |page| {
            (page.deleting().is_none()
                && page.project() == project.cwd
                && listed(page, &root) == Some(false))
            .then_some(())
        },
    );
    let again = cx.update(|_, cx| {
        machine.request::<SessionsDelete>(
            SessionDeleteParams {
                project_id: project.id.clone(),
                session_id: session.clone(),
                app: None,
            },
            cx,
        )
    });
    assert!(
        wait(cx, "the second sessions.delete", again).is_err(),
        "the session was deleted before the worktree"
    );
}

#[gpui::test]
fn the_create_dialog_makes_a_worktree_from_the_typed_branch(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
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
    let project = wait(cx, "projects.list", projects).expect("projects")[0].clone();
    let cwd = project.cwd.clone();
    let (page, cx) =
        cx.add_window_view(|_, cx| WorktreesPage::new(machine, cwd, true, worktree_picker, cx));
    until(&page, cx, "the list loads", |page| page.data().map(|_| ()));
    page.update_in(cx, |page, window, cx| page.start_create(window, cx));
    let dialog = page
        .read_with(cx, |page, _| page.create_dialog())
        .expect("the create dialog opens");
    dialog.update(cx, |dialog, cx| {
        dialog.set_name("mc/native-created", cx);
        dialog.confirm(cx);
    });
    let branch = until(&page, cx, "the new worktree is listed", |page| {
        page.create_dialog()
            .is_none()
            .then(|| page.data())
            .flatten()?
            .worktrees
            .iter()
            .find_map(|tree| {
                tree.branch
                    .clone()
                    .filter(|branch| branch == "mc/native-created")
            })
    });
    assert_eq!(branch, "mc/native-created");
}

#[gpui::test]
fn opened_without_a_project_it_picks_the_first_listed_one_and_loads_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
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
    let listed = wait(cx, "projects.list", projects).expect("projects");
    let (page, cx) = cx.add_window_view(|_, cx| {
        WorktreesPage::new(machine, String::new(), true, worktree_picker, cx)
    });
    until(&page, cx, "the first project's worktrees load", |page| {
        page.data().map(|_| ())
    });
    page.read_with(cx, |page, _| assert_eq!(page.project(), listed[0].cwd));

    let other = listed
        .iter()
        .find(|project| project.cwd != listed[0].cwd)
        .map(|project| project.cwd.clone());
    if let Some(other) = other {
        page.update(cx, |page, cx| page.select_project(other.clone(), cx));
        page.read_with(cx, |page, _| {
            assert!(page.data().is_none(), "the old project's list is dropped")
        });
        until(&page, cx, "the picked project answers", |page| {
            (page.data().is_some() || page.load_error().is_some()).then_some(())
        });
        page.read_with(cx, |page, _| assert_eq!(page.project(), other));
    }
}

#[gpui::test]
fn the_page_its_rows_and_both_dialogs_work_from_the_keyboard(cx: &mut TestAppContext) {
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
    cx.update(|cx| preflight::answer_for_every_window(&machine, cx));
    let tabs = cx.new(|_| WindowTabs(Vec::new()));
    let weak = tabs.downgrade();
    cx.update(|cx| {
        preflight::add_window(
            move |cx| weak.upgrade().map(|tabs| tabs.read(cx).0.clone()),
            cx,
        )
    });
    let projects =
        cx.update(|cx| machine.request::<ProjectsList>(ProjectsListParams { app: None }, cx));
    let cwd = wait(cx, "projects.list", projects).expect("projects")[0]
        .cwd
        .clone();
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        WorktreesPage::new(machine, cwd, true, worktree_picker, cx)
    });
    cx.simulate_a11y_activation();
    until(&page, cx, "the list loads", |page| page.data().map(|_| ()));

    keyboard::press(cx, "Button", "Refresh worktrees");
    until(&page, cx, "the refresh answers", |page| {
        page.data().map(|_| ())
    });
    keyboard::press(cx, "Button", "Create worktree");
    assert!(page.read_with(cx, |page, _| page.create_dialog().is_some()));
    keyboard::press(cx, "Button", "Cancel");
    assert!(page.read_with(cx, |page, _| page.create_dialog().is_none()));
    keyboard::press(cx, "Button", "Create worktree");
    cx.simulate_input("mc/native-keys");
    keyboard::press(cx, "Button", "Create worktree");
    let root = until(&page, cx, "the typed worktree is listed", |page| {
        page.create_dialog()
            .is_none()
            .then(|| page.data())
            .flatten()?
            .worktrees
            .iter()
            .find(|tree| tree.branch.as_deref() == Some("mc/native-keys"))
            .map(|tree| tree.path.clone())
    });

    keyboard::tab_to(cx, "Button", "Reveal mc/native-keys");
    keyboard::press(cx, "Button", "Delete mc/native-keys");
    assert!(page.read_with(cx, |page, _| page.deleting().is_some()));
    keyboard::press(cx, "Button", "Cancel");
    assert!(page.read_with(cx, |page, _| page.deleting().is_none()));
    keyboard::press(cx, "Button", "Delete mc/native-keys");
    keyboard::press(cx, "Button", "Delete worktree");
    until(&page, cx, "the worktree leaves the list", |page| {
        (page.deleting().is_none() && listed(page, &root) == Some(false)).then_some(())
    });
}
