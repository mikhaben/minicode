use super::journeys::{SAVED, demo_flow, project_of, restored};
use super::*;
use crate::palette::{PalettePicked, PaletteView, Picked};
use crate::rail::Sidebar;
use minicode_app_client::rules::workspace_tabs::same_project_path;

#[gpui::test]
fn new_session_from_an_empty_home_draft_keeps_a_home_draft_without_an_error(
    cx: &mut TestAppContext,
) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "empty").expect("isolated mock server");
    flow.until("home draft loads", |workspace, cx| {
        let draft = workspace.new_session_draft()?.read(cx);
        draft.start().map(|_| ())
    });
    flow.cx.update(|window, _| window.activate_window());
    let root = flow.data.path().to_owned();
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(&root, cx));
    minicode_launch::testing::render_frame(flow.cx);
    flow.cx.simulate_keystrokes("cmd-n");
    flow.cx.run_until_parked();
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
        assert_eq!(
            workspace
                .new_session_draft()
                .expect("home draft")
                .read(cx)
                .cwd(),
            "~"
        );
    });
}

#[gpui::test]
fn new_session_from_a_home_draft_uses_a_listed_project_when_one_exists(cx: &mut TestAppContext) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    restored(&mut flow);
    let project = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .projects()
            .first()
            .expect("listed project")
            .cwd
            .clone()
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        window.activate_window();
        workspace.open_home_draft(window, cx);
    });
    let root = flow.data.path().to_owned();
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(&root, cx));
    minicode_launch::testing::render_frame(flow.cx);
    flow.cx.simulate_keystrokes("cmd-n");
    flow.cx.run_until_parked();
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
        assert_eq!(
            workspace
                .new_session_draft()
                .expect("project draft")
                .read(cx)
                .cwd(),
            project
        );
    });
}

fn draft_on_another_project(flow: &mut Flow) -> String {
    restored(flow);
    let other = flow.workspace.read_with(flow.cx, |workspace, _| {
        let (_, saved_cwd) = project_of(workspace, SAVED);
        let projects = workspace.sessions.projects();
        let first = projects.first().map(|project| project.cwd.clone());
        projects
            .iter()
            .find(|project| {
                project.env.is_none()
                    && !same_project_path(&project.cwd, &saved_cwd)
                    && first.as_deref() != Some(project.cwd.as_str())
            })
            .map(|project| project.cwd.clone())
            .expect("the demo lists a third local project")
    });
    let target = other.clone();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(Some(target), window, cx)
    });
    flow.until("the draft opens on the other project", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        same_project_path(draft.read(cx).cwd(), &other).then_some(())
    });
    other
}

#[gpui::test]
fn a_new_chat_draft_roots_the_explorer_at_its_project(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let other = draft_on_another_project(&mut flow);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.show_sidebar(Sidebar::Explorer, window, cx)
    });
    let readme = format!("{other}/README.md");
    flow.until("the Explorer lists the draft project's files", |workspace, cx| {
        let tree = workspace.tree.as_ref()?.view.read(cx);
        tree.lines()
            .iter()
            .any(|line| matches!(line, minicode_files::tree::Line::Entry { entry, .. } if entry.path == readme))
            .then_some(())
    });
}

#[gpui::test]
fn a_file_picked_from_search_on_a_new_chat_draft_opens_in_its_project(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let other = draft_on_another_project(&mut flow);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_palette(crate::palette::Mode::Files, window, cx)
    });
    let palette = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .overlays
            .read(cx)
            .top()
            .and_then(|layer| layer.clone().downcast::<PaletteView>().ok())
            .expect("file search opens on the draft")
    });
    palette.update(flow.cx, |_, cx| {
        cx.emit(PalettePicked::Picked(Picked::File {
            path: "README.md".into(),
            line: None,
            column: None,
        }))
    });
    flow.until(
        "the picked file opens in the draft's project",
        |workspace, _| {
            let file = workspace.decks.active_file()?;
            same_project_path(&file.cwd, &other).then_some(())
        },
    );
}
