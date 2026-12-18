use gpui::Modifiers;
use minicode_app_client::rules::inbox::item_key;
use minicode_app_client::rules::inbox_start::linked_work_item;
use minicode_app_client::rules::notification_prefs::{CHOOSE_DATE, MuteChange, UNTIL_RESUMED};
use minicode_app_client::rules::notification_projects::inbox_item_project;
use minicode_connection::minicode_protocol::inbox::InboxKind;
use minicode_ui::locator::{Find, find, located, start_locating};

use super::inbox_activity::{bumped, post_comment, snapshot_item};
use super::*;
use crate::notifications::prefs;
use crate::workspace::inbox_menu::{MARK_ALL_READ, MUTE_ALL, RESUME_MUTED};

fn start_with_prefs<'a>(
    cx: &'a mut TestAppContext,
    handle: tokio::runtime::Handle,
    source: Arc<dyn ConnectInfoSource>,
) -> Flow<'a> {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        start_locating(cx);
    });
    let (options, sent) = observed(crate::app::client_options());
    let data = tempfile::tempdir().expect("a temporary data root");
    let mut settings = DeviceSettings::load(data.path());
    settings
        .set(device::UNDO_SEND, "false")
        .expect("the flow sends without the undo window");
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let machines = cx.new(|_| Machines::new(handle, options));
        let machine = Machine::local(machines, source, cx);
        prefs::install(machine.clone(), cx);
        Workspace::new(Some(machine), settings, None, None, false, cx)
    });
    Flow {
        workspace,
        cx,
        sent,
        data,
    }
}

fn redraw(flow: &mut Flow) {
    flow.cx.update(|window, cx| {
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
    });
    flow.cx.run_until_parked();
}

fn click(flow: &mut Flow, label: &str) {
    redraw(flow);
    let bounds = flow.cx.read(|cx| {
        find(located(cx), &Find::Label(label.to_owned()), None)
            .unwrap_or_else(|| panic!("{label} on screen"))
            .bounds
    });
    flow.cx.simulate_click(bounds.center(), Modifiers::none());
    flow.cx.run_until_parked();
}

fn open_menu(flow: &mut Flow) {
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.open_inbox_menu(gpui::point(gpui::px(40.), gpui::px(80.)), cx)
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
}

#[gpui::test]
fn muting_all_projects_hides_the_rail_dot_until_resumed(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("stress");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start_with_prefs(cx, runtime.handle().clone(), source);
    flow.first_idle();
    let all = flow.until("unseen items and the rail's projects", |workspace, cx| {
        let (all, muted) = workspace.inbox_project_ids(cx);
        (workspace.inbox_unseen(cx) && !all.is_empty() && muted.is_empty()).then_some(all)
    });
    let (rail, scoped, unscoped) = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let state = workspace
            .inbox_state
            .as_ref()
            .expect("the Inbox state")
            .read(cx);
        let rail = workspace.inbox_projects();
        let without_paths: Vec<String> = state
            .snapshot()
            .items
            .iter()
            .filter(|entry| entry.item.project_path.is_empty())
            .map(|entry| item_key(&entry.item))
            .collect();
        let scoped: Vec<String> = state
            .unseen(&rail)
            .into_iter()
            .map(|entry| entry.key)
            .collect();
        let unscoped: Vec<String> = state
            .unseen(&[])
            .into_iter()
            .map(|entry| entry.key)
            .collect();
        assert!(unscoped.iter().all(|key| without_paths.contains(key)));
        (rail, scoped, unscoped)
    });
    assert!(!rail.is_empty());
    flow.until("the Inbox's projects are remembered", |workspace, cx| {
        let state = workspace.inbox_state.as_ref()?.read(cx);
        let store = prefs::of(cx)?;
        let catalog = store.read(cx).catalog();
        state
            .snapshot()
            .items
            .iter()
            .all(|entry| {
                let id = inbox_item_project(&entry.item).id;
                catalog.iter().any(|known| known.id == id)
            })
            .then_some(())
    });
    assert!(
        scoped.len() > unscoped.len(),
        "Mark all as read covers the rail's projects and items without one"
    );
    open_menu(&mut flow);
    assert!(flow.cx.debug_bounds("inbox-menu-projects").is_some());
    click(&mut flow, MUTE_ALL);
    click(&mut flow, UNTIL_RESUMED);
    flow.until("every rail project is muted", |workspace, cx| {
        let (_, muted) = workspace.inbox_project_ids(cx);
        (muted.len() == all.len()).then_some(())
    });
    assert!(
        !flow
            .workspace
            .read_with(flow.cx, |workspace, _| workspace.inbox_menu_open())
    );
    let rail_paths = rail.clone();
    let still_lit = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .inbox_state
            .as_ref()
            .expect("the Inbox state")
            .read(cx)
            .snapshot()
            .items
            .iter()
            .filter(|entry| entry.unseen)
            .any(|entry| {
                let project = inbox_item_project(&entry.item);
                !all.contains(&project.id)
                    && rail_paths.iter().all(|path| !project.paths.contains(path))
            })
    });
    assert_eq!(
        flow.workspace
            .read_with(flow.cx, |workspace, cx| workspace.inbox_unseen(cx)),
        still_lit,
        "only items outside the muted projects keep the dot"
    );
    flow.cx.run_until_parked();
    assert_eq!(
        flow.cx.debug_bounds("rail-inbox-dot").is_some(),
        still_lit,
        "the rail repaints when the mute lands"
    );
    open_menu(&mut flow);
    click(&mut flow, RESUME_MUTED);
    flow.until(
        "resume clears every mute and the dot returns",
        |workspace, cx| {
            let (_, muted) = workspace.inbox_project_ids(cx);
            (muted.is_empty() && workspace.inbox_unseen(cx) && !workspace.inbox_menu_open())
                .then_some(())
        },
    );
    open_menu(&mut flow);
    click(&mut flow, MUTE_ALL);
    click(&mut flow, CHOOSE_DATE);
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.inbox_mute_custom_open())
    );
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(flow.cx.debug_bounds("inbox-mute-custom").is_some());
    redraw(&mut flow);
    let menu_shown = flow
        .cx
        .read(|cx| find(located(cx), &Find::Label(MARK_ALL_READ.to_owned()), None).is_some());
    assert!(!menu_shown, "the date form takes the menu's place");
    click(&mut flow, "Cancel");
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| {
        !workspace.inbox_mute_custom_open() && workspace.inbox_menu_open()
    }));
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn a_muted_project_hides_its_linked_session_dot_but_keeps_the_update(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start_with_prefs(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    let item = snapshot_item(&mut flow, InboxKind::Issue);
    let linked = linked_work_item(&item).expect("a GitHub issue links");
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_linked_work_item(&session, Some(linked.clone()), cx)
    });
    post_comment(&mut flow, &item, "From a teammate");
    bumped(&mut flow, &item);
    flow.until("the linked session shows an update", {
        let session = session.clone();
        move |workspace, cx| workspace.linked_update_shown(&session, cx).then_some(())
    });
    let dot: &'static str = Box::leak(format!("linked-update-{session}").into_boxed_str());
    redraw(&mut flow);
    assert!(flow.cx.debug_bounds(dot).is_some());
    let project = inbox_item_project(&item).id;
    flow.cx.update(|_, cx| {
        let store = prefs::of(cx).expect("the notification preferences");
        store.update(cx, |store, cx| {
            store.mute(&[project], MuteChange::Forever, cx)
        });
    });
    let (shown, kept) = flow.workspace.read_with(flow.cx, |workspace, cx| {
        (
            workspace.linked_update_shown(&session, cx),
            workspace.linked_update(&session).is_some(),
        )
    });
    assert!(!shown, "a muted project's card shows no dot");
    assert!(kept, "the update itself stays for the notice");
    flow.cx.run_until_parked();
    assert!(
        flow.cx.debug_bounds(dot).is_none(),
        "a mute made elsewhere repaints the rail"
    );
}
