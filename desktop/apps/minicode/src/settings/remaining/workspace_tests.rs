use super::*;
use crate::settings::remaining::local::Local;
use gpui::{AppContext, TestAppContext};

#[gpui::test]
fn working_tree_diff_uses_the_saved_view_without_changing_session_review_tabs(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated preferences");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        Workspace::new(
            None,
            crate::device::DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    for (style, unified) in [("unified", true), ("editor", false)] {
        cx.update(|_, cx| {
            let mut prefs = cx.global::<Local>().clone();
            prefs.diff_viewer = style.into();
            cx.set_global(prefs);
        });
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.changes_event(
                &minicode_source_control::changes::ChangesEvent::OpenFile {
                    path: format!("/synthetic/{style}.rs"),
                    side: minicode_app_client::rules::git_rules::working_tree::DiffSide::Unstaged,
                    pin: true,
                },
                window,
                cx,
            );
            let tab = workspace
                .decks
                .active_file()
                .expect("working-tree review tab");
            assert_eq!(tab.changes, unified);
            assert!(tab.review);
            assert!(tab.session_changes.is_none());
        });
    }
}

#[gpui::test]
fn archiving_a_project_removes_its_rail_listing_and_restore_brings_it_back(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated preferences");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let workspace = cx.new(|cx| {
        Workspace::new(
            None,
            crate::device::DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    for archived in [true, false] {
        let project=serde_json::from_value(serde_json::json!({"id":"synthetic-project","cwd":"/synthetic/project","name":"Project","archived":archived})).expect("synthetic project");
        workspace.update(cx, |workspace, cx| {
            workspace.set_projects(None, vec![project], cx);
            let project = workspace
                .sessions
                .projects()
                .iter()
                .find(|project| project.id == "synthetic-project")
                .expect("tracked project");
            assert_eq!(project.listed, !archived);
        });
    }
}
