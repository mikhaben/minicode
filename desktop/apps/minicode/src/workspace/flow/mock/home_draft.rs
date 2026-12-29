use minicode_connection::minicode_protocol::backend::{BackendDescribe, NoParams};
use minicode_connection::minicode_protocol::sessions::{ProjectsOpen, ProjectsOpenParams};
use serde_json::Value;

use super::journeys::{click, demo_flow, until_drawn};
use super::*;

#[gpui::test]
fn a_new_session_has_a_visible_title_tab_on_every_platform(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "empty") else {
        return;
    };
    let draft = flow.until("home draft loads", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.layout.rail_open = false;
        assert!(workspace.render_strip(cx).is_some());
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.set_text("An unsent draft", cx)
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(flow.cx.debug_bounds("projectless-picker").is_some());
    assert!(
        flow.cx.debug_bounds("title-tabs-tab-0").is_some(),
        "a blank draft has its own tab button"
    );
}

#[gpui::test]
fn a_projectless_blank_does_not_borrow_another_projects_nonblank_title_tab(
    cx: &mut TestAppContext,
) {
    use super::journeys::{SAVED, project_of, restored};
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let (id, cwd) = flow
        .workspace
        .read_with(flow.cx, |workspace, _| project_of(workspace, SAVED));
    let file = format!("{cwd}/src/main.ts");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open {
                path: file.clone(),
                pin: true,
            },
            window,
            cx,
        );
    });
    flow.until("the project file is open", |workspace, _| {
        (workspace.decks.active_file()?.path == file).then_some(())
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_draft(None, Some(&id), cwd, None, window, cx);
    });
    flow.workspace.update(flow.cx, |workspace, cx| {
        assert_eq!(
            workspace.strip_tabs().len(),
            3,
            "the conversation, file and new draft each keep their tab"
        );
        assert!(workspace.render_strip(cx).is_some());
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_draft(None, None, "~".into(), None, window, cx);
    });
    flow.workspace.update(flow.cx, |workspace, cx| {
        let tabs = workspace.strip_tabs();
        assert_eq!(
            tabs.len(),
            4,
            "the projectless draft opens its own tab beside every project's tabs"
        );
        assert_eq!(
            workspace.decks.active_id(),
            Some(tabs[3].id.as_str()),
            "the projectless draft is the active tab, not one borrowed from another project"
        );
        assert!(workspace.render_strip(cx).is_some());
    });
}

fn methods(flow: &Flow) -> Vec<Value> {
    flow.sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str::<Value>(frame).ok())
        .filter(|frame| frame["method"] == "projects.open" || frame["method"] == "sessions.create")
        .collect()
}

#[gpui::test]
fn the_projectless_title_bar_offers_recent_projects(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "empty") else {
        return;
    };
    flow.until("home draft", |workspace, cx| {
        workspace.new_session_draft()?.read(cx).start().map(|_| ())
    });
    flow.workspace.update_in(flow.cx, |workspace, _, cx| {
        workspace.layout.rail_open = false;
        workspace.set_projects(
            None,
            (0..7)
                .map(
                    |n| minicode_connection::minicode_protocol::sessions::HostProject {
                        id: format!("p{n}"),
                        cwd: format!("/work/p{n}"),
                        name: format!("p{n}"),
                        ..Default::default()
                    },
                )
                .collect(),
            cx,
        );
        cx.notify();
    });
    flow.cx.run_until_parked();
    assert!(
        flow.cx.debug_bounds("projectless-picker").is_some(),
        "No project remains actionable without the rail"
    );
    click(&mut flow, "projectless-picker");
    flow.cx.simulate_a11y_activation();
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    let tree = flow
        .cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("tree");
    let controls = tree.controls();
    assert!(
        controls
            .iter()
            .any(|control| control.name == "More projects")
    );
    assert!(
        controls
            .iter()
            .any(|control| control.name == "New terminal")
    );
    flow.cx.simulate_keystrokes("escape");
    flow.cx.run_until_parked();
    assert!(flow.cx.debug_bounds("projectless-picker").is_some());
}

#[gpui::test]
fn the_home_draft_opens_the_home_project_at_send_then_creates_its_session_there(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "empty") else {
        return;
    };
    let draft = flow.until("nothing restored opens the home draft", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        (draft.read(cx).cwd() == "~" && draft.read(cx).start().is_some()).then(|| draft.clone())
    });
    assert!(
        methods(&flow).is_empty(),
        "the draft opens no project before its first send"
    );
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send("Start at home", false, cx)
    });
    flow.until_sent_as("sessions.create", "Start at home");
    let home = flow.call::<BackendDescribe>(NoParams::default()).home_dir;
    let project = flow.call::<ProjectsOpen>(ProjectsOpenParams {
        cwd: home.clone(),
        app: None,
    });
    let sent = methods(&flow);
    let order: Vec<&str> = sent
        .iter()
        .take(2)
        .map(|frame| frame["method"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(order, ["projects.open", "sessions.create"]);
    assert_eq!(sent[0]["params"]["cwd"], home.as_str());
    assert_eq!(sent[1]["params"]["projectId"], project.id.as_str());
    let created = flow.until("the new session is listed", |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| unscoped(&row.project_id).1 == project.id)
            .map(|row| row.id.clone())
    });
    flow.until("the draft's tab shows the new session", |workspace, _| {
        (workspace.decks.active_session() == Some(created.as_str())).then_some(())
    });
}

#[gpui::test]
fn the_home_drafts_overview_adds_an_objective_that_its_first_send_creates_with(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "empty") else {
        return;
    };
    let draft = flow.until("nothing restored opens the home draft", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    click(&mut flow, "overview-toggle");
    until_drawn(&mut flow, "overview-section-objectives");
    for section in ["agents", "artifacts", "changes"] {
        let tab: &'static str = format!("overview-tab-{section}").leak();
        assert!(
            flow.cx.debug_bounds(tab).is_none(),
            "a chat not created yet has no {section}"
        );
    }
    click(&mut flow, "overview-new-objective");
    until_drawn(&mut flow, "objective-editor-modal");
    let field = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .overview
            .read(cx)
            .editor_field(cx)
            .expect("the editor's field")
    });
    field.update(flow.cx, |field, cx| {
        field.set_text("Ship the home draft", cx)
    });
    flow.cx.run_until_parked();
    flow.cx.simulate_keystrokes("cmd-enter");
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    flow.until("the draft holds the objective", |_, cx| {
        (composer.read(cx).new_chat_objectives() == Some(vec!["Ship the home draft".to_owned()]))
            .then_some(())
    });
    until_drawn(&mut flow, "overview-objective-0");
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send("Start at home", false, cx)
    });
    flow.until_sent_as("sessions.create", "Start at home");
    let created = methods(&flow)
        .into_iter()
        .find(|frame| frame["method"] == "sessions.create")
        .expect("the create");
    assert_eq!(
        created["params"]["objectives"],
        serde_json::json!(["Ship the home draft"])
    );
}

fn focused_name(flow: &mut Flow) -> Option<String> {
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    flow.cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the reader tree")
        .focused()
        .map(|control| control.name)
}

#[gpui::test]
fn the_home_drafts_back_is_a_tab_stop_that_does_nothing_as_reacts_aria_disabled_back(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "empty") else {
        return;
    };
    let draft = flow.until("nothing restored opens the home draft", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    assert!(
        !flow
            .workspace
            .read_with(flow.cx, |workspace, _| workspace.can_rail_back()),
        "nothing to go back to"
    );
    flow.cx.simulate_a11y_activation();
    let mut reached = None;
    for _ in 0..60 {
        let name = focused_name(&mut flow);
        if name.as_deref().is_some_and(|name| name.starts_with("Back")) {
            reached = name;
            break;
        }
        flow.cx.update(|window, cx| window.focus_next(cx));
    }
    let back = reached.expect("Tab reaches Back, as it reaches React's aria-disabled button");
    flow.cx.simulate_keystrokes("enter");
    flow.cx.simulate_keystrokes("space");
    assert_eq!(focused_name(&mut flow), Some(back), "Back keeps focus");
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert_eq!(
            workspace.new_session_draft().map(|shown| shown.entity_id()),
            Some(draft.entity_id()),
            "activating Back leaves the home draft open"
        );
        assert!(!workspace.can_rail_back());
    });
}
