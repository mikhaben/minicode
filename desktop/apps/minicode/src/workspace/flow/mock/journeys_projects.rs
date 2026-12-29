use gpui::Modifiers;
use minicode_connection::minicode_protocol::sessions::RuntimeMode;
use minicode_connection::minicode_protocol::sessions::{SessionCancelParams, SessionsCancel};

use minicode_connection::minicode_protocol::automations::{RemindersSet, RemindersSetParams};

use super::journeys::{
    SAVED, demo_flow, fresh_conversation, project_of, restored, shown_ids, until_drawn,
};
use super::*;
use crate::composer::ComposerEvent;
use crate::project_picker::ProjectPickerEvent;
use crate::workspace::project_rail::RailProject;

fn busy_paths(workspace: &Workspace, cx: &App) -> Vec<String> {
    let model = workspace.rail_model(cx);
    let all: Vec<&RailProject> = model
        .pinned
        .iter()
        .chain(model.groups.iter().flat_map(|group| &group.projects))
        .chain(model.projects.iter())
        .collect();
    all.into_iter()
        .filter(|project| project.busy)
        .map(|project| project.path.clone())
        .collect()
}

fn cancel(flow: &mut Flow, session_id: &str, run_id: Option<&str>) {
    flow.call::<SessionsCancel>(SessionCancelParams {
        session_id: session_id.into(),
        run_id: run_id.map(Into::into),
        agents: None,
        app: None,
    });
}

#[gpui::test]
fn opening_several_folders_keeps_each_draft_and_returns_to_the_one_already_open(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let paths = vec!["/work/one".to_owned(), "/work/two".to_owned()];
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.add_projects(paths.clone(), None, window, cx)
    });
    flow.until("both folders are registered", |workspace, _| {
        paths
            .iter()
            .all(|path| workspace.sessions.projects().iter().any(|p| &p.cwd == path))
            .then_some(())
    });
    flow.cx.run_until_parked();
    let drafts = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .decks
            .tabs()
            .iter()
            .filter_map(|tab| {
                let (draft, _) = workspace.new_sessions.get(&tab.content_id)?;
                Some((tab.id.clone(), draft.read(cx).cwd().to_owned()))
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(
        drafts
            .iter()
            .map(|(_, cwd)| cwd.clone())
            .collect::<Vec<_>>(),
        paths
    );
    let first = drafts[0].0.clone();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.select_project("/work/one", window, cx)
    });
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .decks
            .active_id()
            .map(str::to_owned)),
        Some(first)
    );
    assert!(
        !flow
            .sent
            .frames
            .lock()
            .expect("frames")
            .iter()
            .any(|frame| frame.contains("\"method\":\"sessions.create\""))
    );
}

#[gpui::test]
fn opening_folders_carries_the_original_drafts_access_choice_to_every_folder(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.new_session_draft().cloned().expect("draft")
    });
    flow.until("defaults settle", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    let (composer, start) = draft.read_with(flow.cx, |draft, _| {
        (
            draft.composer().clone(),
            draft.start().expect("start").clone(),
        )
    });
    composer.update(flow.cx, |_, cx| {
        cx.emit(ComposerEvent::DraftStart(
            start.choice,
            RuntimeMode::FullAccess,
        ))
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.add_projects(
            vec!["/work/one".into(), "/work/two".into()],
            None,
            window,
            cx,
        )
    });
    flow.until("both drafts load", |workspace, cx| {
        let drafts = workspace
            .new_sessions
            .values()
            .map(|(draft, _)| draft.read(cx))
            .filter(|draft| draft.cwd().starts_with("/work/"))
            .collect::<Vec<_>>();
        (drafts.len() == 2 && drafts.iter().all(|draft| draft.start().is_some())).then_some(())
    });
    let access = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .new_sessions
            .values()
            .map(|(draft, _)| draft.read(cx))
            .filter(|draft| draft.cwd().starts_with("/work/"))
            .map(|draft| draft.start().expect("start").access)
            .collect::<Vec<_>>()
    });
    assert_eq!(access, [RuntimeMode::FullAccess, RuntimeMode::FullAccess]);
}

#[gpui::test]
fn starts_a_new_session_in_the_visible_file_tabs_project_not_the_first_loaded_sessions_project(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let (other_id, other_cwd) = flow
        .workspace
        .read_with(flow.cx, |workspace, _| project_of(workspace, "session-4"));
    let (_, saved_cwd) = flow
        .workspace
        .read_with(flow.cx, |workspace, _| project_of(workspace, SAVED));
    assert_ne!(other_cwd, saved_cwd);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.select_card("session-4", Modifiers::none(), window, cx)
    });
    flow.until("session-4 opens", |workspace, cx| {
        (workspace.open.as_ref()?.read(cx).key().session_id == "session-4").then_some(())
    });
    let file = format!("{other_cwd}/src/main.ts");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open {
                path: file.clone(),
                pin: false,
            },
            window,
            cx,
        )
    });
    flow.until("the file is the visible tab", |workspace, _| {
        (workspace.decks.active_file()?.path == file).then_some(())
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.invoke(
            &crate::shortcuts::Invoke {
                command: "App: New Session".into(),
            },
            window,
            cx,
        )
    });
    let draft = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.new_session_draft().cloned().expect("a draft")
    });
    flow.until("the new-chat defaults load", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |_, cx| {
        cx.emit(ComposerEvent::Send {
            text: "Start here".into(),
            opposite: false,
            attachments: Vec::new(),
        })
    });
    flow.until_sent_with(
        "\"method\":\"sessions.create\"",
        &[&format!("\"projectId\":\"{other_id}\"")],
    );
}

#[gpui::test]
fn moves_the_draft_that_asked_into_a_folder_another_tab_holds_even_after_focus_moved(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let (_, saved_cwd) = flow
        .workspace
        .read_with(flow.cx, |workspace, _| project_of(workspace, SAVED));
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let (draft, shell) = flow.workspace.read_with(flow.cx, |workspace, _| {
        (
            workspace.new_session_draft().cloned().expect("a draft"),
            workspace
                .decks
                .active_session()
                .expect("the draft's tab")
                .to_owned(),
        )
    });
    let other = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .projects()
            .iter()
            .find(|project| project.env.is_none() && project.cwd != saved_cwd)
            .map(|project| project.cwd.clone())
            .expect("another local project")
    });
    let picker = draft.read_with(flow.cx, |draft, _| draft.picker().clone());
    picker.update(flow.cx, |_, cx| {
        cx.emit(ProjectPickerEvent::Selected(other.clone()))
    });
    flow.until("the draft moved to the other project", |_, cx| {
        (draft.read(cx).cwd() == other).then_some(())
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.set_text("Keep this draft", cx)
    });
    picker.update(flow.cx, |_, cx| cx.emit(ProjectPickerEvent::OpenProject));
    flow.cx.run_until_parked();
    assert!(flow.cx.did_prompt_for_paths(), "the folder dialog opens");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_id(SAVED, window, cx)
    });
    flow.until("the saved conversation shows", |workspace, cx| {
        (workspace.open.as_ref()?.read(cx).key().session_id == SAVED
            && workspace.new_session_draft().is_none())
        .then_some(())
    });
    let tabs = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.decks.tabs().len());
    let sent_before = flow.sent.frames.lock().expect("sent frames").len();
    let chosen = saved_cwd.clone();
    flow.cx
        .simulate_path_prompt_response(move |_| Some(vec![std::path::PathBuf::from(chosen)]));
    flow.until_sent_with(
        "\"method\":\"projects.add\"",
        &[&format!("\"cwd\":\"{saved_cwd}\"")],
    );
    assert!(
        flow.sent.frames.lock().expect("sent frames").len() > sent_before,
        "the add is a new request"
    );
    flow.until(
        "the draft that asked takes the folder and is shown",
        |workspace, cx| {
            (workspace.decks.active_session() == Some(shell.as_str())
                && workspace
                    .new_session_draft()
                    .is_some_and(|shown| shown == &draft)
                && draft.read(cx).cwd() == saved_cwd)
                .then_some(())
        },
    );
    assert_eq!(
        composer.read_with(flow.cx, |composer, cx| composer
            .draft(cx)
            .map(|draft| draft.text)),
        Some("Keep this draft".to_owned())
    );
    assert_eq!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.decks.tabs().len()),
        tabs,
        "the folder pick opens no tab of its own"
    );
}

#[gpui::test]
fn agents_marks_an_unselected_projects_working_children_without_opening_their_transcripts(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    flow.first_idle();
    cancel(&mut flow, "agent-wake", None);
    restored(&mut flow);
    let (atlas, saved) = flow.workspace.read_with(flow.cx, |workspace, _| {
        (
            project_of(workspace, "agent-parent").1,
            project_of(workspace, SAVED).1,
        )
    });
    flow.until(
        "atlas is working and the saved project is not",
        |workspace, cx| {
            let busy = busy_paths(workspace, cx);
            (busy.contains(&atlas) && !busy.contains(&saved)).then_some(())
        },
    );
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .views
            .keys()
            .all(|id| !id.starts_with("agent-"))),
        "no agent transcript was opened"
    );
    cancel(
        &mut flow,
        "agent-test-writer",
        Some("run-agent-test-writer"),
    );
    flow.until("atlas is no longer working", |workspace, cx| {
        (!busy_paths(workspace, cx).contains(&atlas)).then_some(())
    });
}

#[gpui::test]
fn agents_marks_an_unselected_project_left_with_only_background_commands_as_working(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    flow.first_idle();
    cancel(
        &mut flow,
        "agent-test-writer",
        Some("run-agent-test-writer"),
    );
    restored(&mut flow);
    let atlas = flow.workspace.read_with(flow.cx, |workspace, _| {
        project_of(workspace, "agent-parent").1
    });
    flow.until(
        "atlas is working on its background commands",
        |workspace, cx| busy_paths(workspace, cx).contains(&atlas).then_some(()),
    );
}

#[gpui::test]
fn dismisses_a_due_reminder_on_a_conversation_started_here_when_it_continues(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let created = fresh_conversation(&mut flow, "First turn here");
    flow.stop();
    flow.until("the created row lists", |workspace, _| {
        shown_ids(workspace).contains(&created).then_some(())
    });
    let due = crate::notice::cards::now() + 2_000;
    flow.call::<RemindersSet>(RemindersSetParams {
        session_id: unscoped(&created).1,
        due_at: due,
        app: None,
    });
    until_drawn(&mut flow, "due-reminder-list");
    flow.send("Follow-up here");
    flow.until_sent_with(
        "\"method\":\"reminders.clear\"",
        &[
            &format!("\"sessionId\":\"{}\"", unscoped(&created).1),
            &format!("\"expectedDueAt\":{due}"),
        ],
    );
}
