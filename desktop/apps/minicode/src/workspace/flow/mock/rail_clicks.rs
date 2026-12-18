use minicode_app_client::rules::navigator::{NavigatorBucket, StatusBucket};
use minicode_ui::locator::Find;

use super::journeys::{click, demo_flow, press_found, restored, shown_ids};
use super::*;
use crate::workspace::narrow::NarrowMenu;

#[gpui::test]
fn clicking_show_projects_on_and_this_mac_lists_only_its_sessions(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let remote_prefix = format!("remote://{MOCK_REMOTE}/");
    flow.until("both machines' sessions are listed", |workspace, _| {
        shown_ids(workspace)
            .iter()
            .any(|id| unscoped(id).0.is_some())
            .then_some(())
    });
    let local = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.local_name());
    press_found(&mut flow, Find::Id("machine-scope".into()));
    click(&mut flow, "machine-scope-menu-item-2");
    flow.until(
        "the pick closes the menu and lists only this Mac's sessions",
        |workspace, cx| {
            let label = workspace.scope_trigger(cx)?.label.to_string();
            let ids = shown_ids(workspace);
            (label == local
                && workspace.menu.is_none()
                && !ids.is_empty()
                && ids.iter().all(|id| unscoped(id).0.is_none()))
            .then_some(())
        },
    );
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(
            workspace
                .sessions
                .rows()
                .any(|row| row.cwd.starts_with(&remote_prefix)),
            "the remote machine's sessions are still loaded, only hidden"
        );
    });
}

#[gpui::test]
fn clicking_filter_sessions_and_a_status_row_filters_the_list(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let (before, listed) = flow.workspace.read_with(flow.cx, |workspace, _| {
        (workspace.narrow.filters.clone(), shown_ids(workspace))
    });
    press_found(&mut flow, Find::Id("filter-sessions".into()));
    assert_eq!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.narrow.menu),
        Some(NarrowMenu::Filter),
        "the trigger opens the filter menu"
    );
    press_found(&mut flow, Find::Label("Needs approval".into()));
    flow.until(
        "the status row filters the list and keeps the menu open, as React does",
        |workspace, _| {
            let filters = &workspace.narrow.filters;
            (filters.status.needs_approval != before.status.needs_approval
                && workspace.narrow.menu == Some(NarrowMenu::Filter)
                && shown_ids(workspace) != listed)
                .then_some(())
        },
    );
}

#[gpui::test]
fn clicking_a_status_bucket_lists_only_its_sessions(cx: &mut TestAppContext) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let needs = flow.until("some session needs the owner", |workspace, _| {
        let count = workspace.counts.get(StatusBucket::Needs);
        (count > 0 && shown_ids(workspace).len() > count).then_some(count)
    });
    press_found(&mut flow, Find::Id("bucket-Needs you".into()));
    flow.until("the bucket lists only its sessions", |workspace, _| {
        (workspace.bucket == NavigatorBucket::Status(StatusBucket::Needs)
            && shown_ids(workspace).len() == needs)
            .then_some(())
    });
}

#[gpui::test]
fn bucket_clicks_reveal_sessions_from_inbox_collapsed_column_and_explorer(cx: &mut TestAppContext) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    for state in 0..3 {
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            workspace.layout.sessions_open = state != 1;
            workspace.show_sidebar(crate::rail::Sidebar::Explorer, window, cx);
        });
        if state == 0 {
            press_found(&mut flow, Find::Id("rail-inbox".into()));
            flow.until("Inbox opens", |workspace, _| workspace.inbox().map(|_| ()));
        }
        press_found(&mut flow, Find::Id("bucket-Needs you".into()));
        flow.workspace.read_with(flow.cx, |workspace, _| {
            assert!(workspace.deck_shown(), "bucket click leaves Inbox");
            assert!(
                workspace.layout.sessions_open,
                "bucket click opens the column"
            );
            assert_eq!(workspace.sidebar, crate::rail::Sidebar::Sessions);
        });
        minicode_launch::testing::render_frame(flow.cx);
        let selector = flow.workspace.read_with(flow.cx, |workspace, _| {
            crate::rail::selector(
                &workspace
                    .rail_items
                    .iter()
                    .find(|row| matches!(row.item, Item::Session(_)))
                    .expect("a session")
                    .key,
            )
        });
        assert!(
            flow.cx.debug_bounds(selector.leak()).is_some(),
            "a session card is drawn"
        );
    }
}

#[gpui::test]
fn clicking_settings_in_the_rail_opens_settings(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let data = tempfile::tempdir().expect("a settings root");
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(data.path(), cx));
    press_found(&mut flow, Find::Id("rail-settings".into()));
    flow.until("Settings opens", |workspace, _| {
        workspace.settings_view.as_ref().map(|_| ())
    });
}

#[gpui::test]
fn project_rows_show_uncommitted_counts_only_for_visible_rows(cx: &mut TestAppContext) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_session_sort(
            minicode_app_client::rules::navigator::SessionSort::Project,
            cx,
        )
    });
    let cwd = flow.workspace.read_with(flow.cx, |workspace, _| {
        super::journeys::project_of(workspace, super::journeys::SAVED).1
    });
    let expected = flow.call::<minicode_connection::minicode_protocol::git::GitDiffStatsMethod>(
        minicode_connection::minicode_protocol::git::GitCwdParams { cwd: cwd.clone() },
    );
    assert!(
        expected.additions > 0 || expected.deletions > 0,
        "the synthetic project has changes"
    );
    flow.until("the project row has its own counts", |workspace, cx| {
        (workspace.project_diff_counts(&cwd, cx) == Some((expected.additions, expected.deletions)))
            .then_some(())
    });
    minicode_launch::testing::render_frame(flow.cx);
    assert!(
        flow.cx
            .debug_bounds(format!("rail-project-stats-{cwd}").leak())
            .is_some(),
        "the changed project shows its counts"
    );
    flow.workspace.update(flow.cx, |workspace, cx| {
        let mut projects = workspace
            .sessions
            .projects()
            .iter()
            .filter(|project| project.env.is_none())
            .map(|project| crate::sessions::ProjectRef {
                id: project.id.clone(),
                cwd: project.cwd.clone(),
                listed: project.listed,
                look: project.look.clone(),
            })
            .collect::<Vec<_>>();
        projects.extend((0..40).map(|index| crate::sessions::ProjectRef {
            id: format!("overflow-{index}"),
            cwd: format!("/work/overflow-{index}"),
            listed: true,
            look: crate::sessions::ProjectLook::default(),
        }));
        workspace.sessions.set_projects(None, projects);
        cx.notify();
    });
    flow.cx.run_until_parked();
    minicode_launch::testing::render_frame(flow.cx);
    assert!(
        !flow
            .sent
            .frames
            .lock()
            .expect("requests")
            .iter()
            .any(|frame| frame.contains("\"method\":\"git.diffStats\"")
                && frame.contains("/work/overflow-39")),
        "an offscreen project is not read"
    );
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.create_project_group(Some(&cwd), gpui::point(gpui::px(0.), gpui::px(0.)), cx);
        let id = workspace.projects.groups.last().expect("group").id.clone();
        workspace.toggle_group_collapsed(&id, cx);
        workspace.projects_ui.menu = None;
    });
    flow.cx.run_until_parked();
    minicode_launch::testing::render_frame(flow.cx);
    flow.cx.run_until_parked();
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, cx| workspace
                .project_diff_counts(&cwd, cx))
            .is_none(),
        "a collapsed group's project releases its read"
    );
}
