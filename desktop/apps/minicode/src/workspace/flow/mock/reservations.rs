use super::*;
use crate::drafts::Draft;
use crate::new_session::{First, NewSession};
use crate::support::{MockServer, mock_fault::FaultControl};
use minicode_app_client::rules::worktree_reservations::REMOVING_MESSAGE;
use minicode_connection::minicode_protocol::sessions::{SessionCreateParams, SessionsCreate};
use minicode_connection::minicode_protocol::worktrees::{
    Worktree, WorktreeReservation, WorktreesCreate, WorktreesCreateParams,
};
use minicode_ui::field::Selection;

fn setup(
    cx: &mut TestAppContext,
) -> Option<(
    Flow<'_>,
    MockServer,
    tokio::runtime::Runtime,
    String,
    String,
    Worktree,
)> {
    let (mut flow, server, runtime) = super::journeys::demo_flow(cx, "demo")?;
    flow.open(super::journeys::SAVED);
    let (project, cwd) = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let host = live_value(workspace, cx).expect("open session");
        (host.project_id.clone(), host.session.cwd.clone())
    });
    let tree = flow
        .call::<WorktreesCreate>(WorktreesCreateParams {
            project_id: project.clone(),
            branch: "mc/composer-reservation".into(),
            base: Some("HEAD".into()),
            existing: None,
            cwd: None,
            app: None,
        })
        .worktree;
    Some((flow, server, runtime, project, cwd, tree))
}

fn reserve(flow: &mut Flow, env: Option<&str>, path: Option<&str>) {
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.apply_reservations(
            env.map(str::to_owned),
            path.map(|path| {
                vec![WorktreeReservation {
                    reservation_id: "composer-removal".into(),
                    path: path.into(),
                }]
            })
            .unwrap_or_default(),
            cx,
        )
    });
}

fn frames(flow: &Flow, method: &str) -> Vec<serde_json::Value> {
    super::journeys_deck::requests(&flow.sent, method)
}

#[gpui::test]
fn a_recovered_explicit_worktree_is_rechecked_after_the_send_task_is_scheduled(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, server, runtime, project, cwd, tree)) = setup(cx) else {
        return;
    };
    let control = FaultControl::open(runtime.handle(), &server);
    let id = control.call::<SessionsCreate>(serde_json::from_value(serde_json::json!({
        "projectId": project, "worktreeCwd": tree.path, "harness": "claude", "model": "claude:sonnet-5", "runtimeMode": "supervised"
    })).expect("session params")).session_id;
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.restore_refused_launch(
            crate::quick_composer::launch::RefusedLaunch {
                text: "/draft Retry this existing session".into(),
                files: Vec::new(),
                error: Some("Draft save failed".into()),
                project: crate::quick_composer::QuickProject {
                    env: None,
                    id: project,
                    cwd: cwd.clone(),
                    label: "Project".into(),
                    mark: crate::project_picker::plain_mark(&cwd),
                },
                workspace: crate::quick_composer::workspace::QuickWorkspace {
                    tree: Some(tree.clone()),
                    ..Default::default()
                },
                picks: vec![crate::new_session::Start {
                    choice: minicode_app_client::rules::new_chat::NewChatChoice {
                        harness: minicode_connection::minicode_protocol::HarnessId::new("claude"),
                        model: "claude:sonnet-5".into(),
                        model_settings: Default::default(),
                    },
                    access:
                        minicode_connection::minicode_protocol::sessions::RuntimeMode::Supervised,
                }],
                created: Some(crate::quick_composer::launch::CreatedDraft {
                    preparation: Default::default(),
                    session_id: id,
                }),
            },
            window,
            cx,
        )
    });
    let draft = flow.until("the recovered draft is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    let workspace = flow.workspace.downgrade();
    let held_path = tree.path;
    let scheduled = std::rc::Rc::new(std::cell::Cell::new(false));
    let check = std::rc::Rc::new(move |path: &str, cx: &mut gpui::App| {
        let result = workspace
            .update(cx, |workspace, cx| {
                if workspace.worktree_held(path, cx) {
                    Err(REMOVING_MESSAGE.to_owned())
                } else {
                    Ok(())
                }
            })
            .expect("workspace");
        if !scheduled.replace(true) {
            let workspace = workspace.clone();
            let path = held_path.clone();
            cx.defer(move |cx| {
                workspace
                    .update(cx, |workspace, cx| {
                        workspace.apply_reservations(
                            None,
                            vec![WorktreeReservation {
                                reservation_id: "after-precheck".into(),
                                path,
                            }],
                            cx,
                        )
                    })
                    .expect("workspace");
            });
        }
        result
    });
    draft.update(flow.cx, |draft, cx| {
        draft.check_worktrees_with(check, cx);
        draft.create(
            "Retry this existing session".into(),
            Vec::new(),
            First::Send,
            cx,
        );
    });
    let sent = flow.sent.clone();
    flow.until(
        "the deferred hold is checked or incorrectly bypassed",
        |_, cx| {
            (draft.read(cx).error().is_some()
                || !super::journeys_deck::requests(&sent, "sessions.send").is_empty())
            .then_some(())
        },
    );
    assert!(
        frames(&flow, "sessions.send").is_empty(),
        "the send task must check the explicit worktree, not just its project cwd"
    );
    assert_eq!(
        draft
            .read_with(flow.cx, |draft, _| draft.error().map(str::to_owned))
            .as_deref(),
        Some(REMOVING_MESSAGE)
    );
}

#[gpui::test]
fn a_reservation_after_create_was_sent_cannot_turn_its_accepted_first_message_into_a_refusal(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, server, runtime, project, cwd, tree)) = setup(cx) else {
        return;
    };
    let draft = draft(&mut flow, &project, &cwd, &tree.path);
    flow.until("the draft is ready", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.set_text("Accepted first message", cx)
    });
    let control = FaultControl::open(runtime.handle(), &server);
    control.send(serde_json::json!({"action":"hold", "method":"sessions.create"}));
    draft.update(flow.cx, |draft, cx| {
        draft.create("Accepted first message".into(), Vec::new(), First::Send, cx)
    });
    let sent = flow.sent.clone();
    flow.until("the admitted create is already sent", |_, _| {
        (!super::journeys_deck::requests(&sent, "sessions.create").is_empty()).then_some(())
    });
    reserve(&mut flow, None, Some(&tree.path));
    control.send(serde_json::json!({"action":"release", "method":"sessions.create"}));
    flow.until("the create is accepted or incorrectly refused", |_, cx| {
        (composer.read(cx).is_empty(cx) || draft.read(cx).error().is_some()).then_some(())
    });
    assert_eq!(
        draft.read_with(flow.cx, |draft, _| draft.error().map(str::to_owned)),
        None,
        "a successful create receipt must not invite another first message"
    );
    assert_eq!(frames(&flow, "sessions.create").len(), 1);
    assert!(frames(&flow, "sessions.send").is_empty());
}

#[gpui::test]
fn an_open_session_keeps_its_draft_when_a_new_worktree_reservation_refuses_send(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, server, runtime, project, _, tree)) = setup(cx) else {
        return;
    };
    let control = FaultControl::open(runtime.handle(), &server);
    let id = control.call::<SessionsCreate>(serde_json::from_value(serde_json::json!({
        "projectId": project, "worktreeCwd": tree.path, "harness": "claude", "model": "claude:sonnet-5", "runtimeMode": "supervised"
    })).expect("session params")).session_id;
    flow.until("the session is listed", |workspace, _| {
        workspace
            .sessions
            .rows()
            .any(|row| row.id == id)
            .then_some(())
    });
    flow.open(&id);
    let composer = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.set_text("Keep this held draft", cx)
    });
    flow.until_action(
        "the existing composer catalog is ready",
        ComposerPrimaryAction::Send,
    );
    reserve(&mut flow, None, Some(&tree.path));
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send("Keep this held draft", false, cx)
    });
    flow.cx.run_until_parked();
    assert!(frames(&flow, "sessions.send").is_empty());
    composer.read_with(flow.cx, |composer, cx| {
        assert_eq!(
            composer.draft(cx).expect("restored draft").text,
            "Keep this held draft"
        );
    });
    assert!(flow.view().read_with(flow.cx, |view, _| {
        view.error()
            .is_some_and(|error| error.ends_with(REMOVING_MESSAGE))
    }));
    assert!(
        flow.problems()
            .iter()
            .any(|error| error == REMOVING_MESSAGE)
    );
    reserve(&mut flow, None, None);
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send("Keep this held draft", false, cx)
    });
    flow.until_sent_as("sessions.send", "Keep this held draft");
    assert_eq!(frames(&flow, "sessions.send").len(), 1);
}

#[gpui::test]
fn saving_an_explicit_worktree_draft_does_not_clear_its_working_copy(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime, project, cwd, tree)) = setup(cx) else {
        return;
    };
    let draft = draft(&mut flow, &project, &cwd, &tree.path);
    flow.until("the explicit draft is ready", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    draft.update(flow.cx, |draft, cx| {
        draft.create(
            "Saved in this worktree".into(),
            Vec::new(),
            First::Draft,
            cx,
        )
    });
    let sent = flow.sent.clone();
    flow.until("the explicit draft is saved", |_, _| {
        (!super::journeys_deck::requests(&sent, "sessions.draft").is_empty()).then_some(())
    });
    assert_eq!(
        frames(&flow, "sessions.create")[0]["params"]["worktreeCwd"],
        tree.path
    );
    assert!(
        frames(&flow, "sessions.selectWorktree").is_empty(),
        "saving a draft in an explicitly selected working copy must not reset it to Current checkout"
    );
}

#[gpui::test]
fn choosing_a_new_worktree_for_a_draft_replaces_its_old_explicit_working_copy(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime, project, cwd, tree)) = setup(cx) else {
        return;
    };
    let draft = draft(&mut flow, &project, &cwd, &tree.path);
    flow.until("the explicit draft is ready", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    draft
        .read_with(flow.cx, |draft, _| draft.composer().clone())
        .update(flow.cx, |composer, cx| composer.restore_new_worktree(cx));
    reserve(&mut flow, None, Some(&tree.path));
    let created_trees = frames(&flow, "worktrees.create").len();
    draft.update(flow.cx, |draft, cx| {
        draft.create(
            "Choose a different future worktree".into(),
            Vec::new(),
            First::Draft,
            cx,
        )
    });
    let sent = flow.sent.clone();
    flow.until(
        "the new-worktree draft is saved outside the old hold",
        |_, _| (!super::journeys_deck::requests(&sent, "sessions.draft").is_empty()).then_some(()),
    );
    assert!(frames(&flow, "sessions.create")[0]["params"]["worktreeCwd"].is_null());
    assert_eq!(frames(&flow, "worktrees.create").len(), created_trees);
    assert!(
        frames(&flow, "sessions.selectWorktree")
            .iter()
            .any(|frame| frame["params"]["mode"] == "worktree")
    );
}

fn draft(flow: &mut Flow, project: &str, cwd: &str, tree: &str) -> Entity<NewSession> {
    flow.workspace
        .update_in(flow.cx, |workspace, window, cx| {
            workspace.open_draft_in(
                None,
                Some(project),
                cwd.into(),
                Some(tree.into()),
                None,
                window,
                cx,
            )
        })
        .expect("unreserved draft")
}

#[gpui::test]
fn a_composer_rechecks_a_worktree_reservation_when_an_existing_choice_is_accepted(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime, _, _, tree)) = setup(cx) else {
        return;
    };
    let composer = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    reserve(&mut flow, None, Some(&tree.path));
    composer.update(flow.cx, |composer, cx| composer.select_worktree(&tree, cx));
    flow.cx.run_until_parked();
    assert!(frames(&flow, "sessions.selectWorktree").is_empty());
    assert_eq!(
        composer
            .read_with(flow.cx, |composer, _| composer
                .file_notice()
                .map(str::to_owned))
            .as_deref(),
        Some(REMOVING_MESSAGE)
    );
    reserve(&mut flow, None, None);
    reserve(&mut flow, Some("mock-remote"), Some(&tree.path));
    composer.update(flow.cx, |composer, cx| composer.select_worktree(&tree, cx));
    let sent = flow.sent.clone();
    flow.until("the released selection is sent", |_, _| {
        (!super::journeys_deck::requests(&sent, "sessions.selectWorktree").is_empty()).then_some(())
    });
}

#[gpui::test]
fn restoring_an_explicit_worktree_draft_cannot_enter_a_removal_reservation(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime, project, cwd, tree)) = setup(cx) else {
        return;
    };
    reserve(&mut flow, None, Some(&tree.path));
    let refused = flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_draft_in(
            None,
            Some(&project),
            cwd.clone(),
            Some(tree.path.clone()),
            None,
            window,
            cx,
        )
    });
    assert!(
        refused.is_none(),
        "restoring an explicit worktree cannot open its draft while removal holds it"
    );
    reserve(&mut flow, None, None);
    let draft = draft(&mut flow, &project, &cwd, &tree.path);
    reserve(&mut flow, None, Some(&tree.path));
    draft.update(flow.cx, |draft, cx| {
        draft.restore(
            Draft {
                text: "Restored into the held worktree".into(),
                selection: Selection::caret(0),
                files: Vec::new(),
                mcp_tags: Vec::new(),
                automations: Vec::new(),
                editing: false,
                folder_placed: false,
                workspace_preparation: Default::default(),
            },
            cx,
        )
    });
    assert_eq!(
        draft
            .read_with(flow.cx, |draft, _| draft.error().map(str::to_owned))
            .as_deref(),
        Some(REMOVING_MESSAGE)
    );
    assert!(frames(&flow, "sessions.create").is_empty());
}

#[gpui::test]
fn a_draft_rechecks_its_explicit_worktree_after_async_setup_before_saving_or_sending(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime, project, cwd, tree)) = setup(cx) else {
        return;
    };
    let draft = draft(&mut flow, &project, &cwd, &tree.path);
    flow.until("the draft defaults load", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    for first in [First::Draft, First::Send] {
        reserve(&mut flow, None, None);
        draft.update(flow.cx, |draft, cx| {
            draft.create("Do not create in a removal".into(), Vec::new(), first, cx)
        });
        reserve(&mut flow, None, Some(&tree.path));
        flow.until("the late reservation is refused", |_, cx| {
            draft
                .read(cx)
                .error()
                .filter(|error| *error == REMOVING_MESSAGE)
                .map(|_| ())
        });
        assert!(frames(&flow, "sessions.create").is_empty());
        assert!(frames(&flow, "sessions.draft").is_empty());
        assert!(frames(&flow, "sessions.send").is_empty());
    }
}

#[gpui::test]
fn an_unopened_session_is_checked_when_its_live_working_cwd_arrives(cx: &mut TestAppContext) {
    let Some((mut flow, server, runtime, project, cwd, tree)) = setup(cx) else {
        return;
    };
    let control = FaultControl::open(runtime.handle(), &server);
    let params: SessionCreateParams = serde_json::from_value(serde_json::json!({
        "projectId": project, "worktreeCwd": tree.path, "harness": "claude", "model": "claude:sonnet-5", "runtimeMode": "supervised"
    })).expect("session params");
    let id = control.call::<SessionsCreate>(params).session_id;
    flow.until("the unopened session is listed", |workspace, _| {
        workspace
            .sessions
            .rows()
            .any(|row| row.id == id)
            .then_some(())
    });
    reserve(&mut flow, None, Some(&tree.path));
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let mut row = workspace
            .sessions
            .rows()
            .find(|row| row.id == id)
            .expect("listed session")
            .clone();
        row.cwd = cwd;
        workspace
            .sessions
            .apply_event(
                &project,
                minicode_connection::minicode_protocol::sessions::SessionsListEvent::Upsert {
                    session: Box::new(row.clone()),
                },
            )
            .expect("project-cwd summary");
        workspace.open(&row, window, cx);
    });
    flow.until(
        "the live snapshot is admitted or refused",
        |workspace, cx| {
            let closed = !workspace
                .decks
                .tabs()
                .iter()
                .any(|tab| tab.content_id == id);
            let loaded = workspace
                .views
                .get(&id)
                .is_some_and(|(view, _)| view.read(cx).live().value().is_some());
            (closed || loaded).then_some(())
        },
    );
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, _| !workspace
            .decks
            .tabs()
            .iter()
            .any(|tab| tab.content_id == id)),
        "a live cwd inside a reserved worktree cannot admit the unopened session"
    );
}

#[gpui::test]
fn reopening_a_retained_session_checks_its_known_working_cwd_without_losing_its_draft(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, server, runtime, project, _, tree)) = setup(cx) else {
        return;
    };
    let control = FaultControl::open(runtime.handle(), &server);
    let params: SessionCreateParams = serde_json::from_value(serde_json::json!({
        "projectId": project, "worktreeCwd": tree.path, "harness": "claude", "model": "claude:sonnet-5", "runtimeMode": "supervised"
    })).expect("session params");
    let id = control.call::<SessionsCreate>(params).session_id;
    flow.until("the retained session is listed", |workspace, _| {
        workspace
            .sessions
            .rows()
            .any(|row| row.id == id)
            .then_some(())
    });
    flow.open(&id);
    let composer = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.set_text("Keep this draft", cx)
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.close_session_tabs(&id, window, cx)
    });
    reserve(&mut flow, None, Some(&tree.path));
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let row = workspace
            .sessions
            .rows()
            .find(|row| row.id == id)
            .expect("listed session")
            .clone();
        workspace.open(&row, window, cx);
    });
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| {
        !workspace
            .decks
            .tabs()
            .iter()
            .any(|tab| tab.content_id == id)
    }));
    assert_eq!(
        composer.read_with(flow.cx, |composer, cx| composer
            .draft(cx)
            .expect("kept draft")
            .text),
        "Keep this draft"
    );
}
