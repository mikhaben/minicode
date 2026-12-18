use super::*;
use minicode_connection::minicode_protocol::sessions::{SessionsCreate, SessionsSelectWorktree};

fn frames(journey: &Journey, method: &str) -> Vec<Value> {
    super::super::journeys_deck::requests(&journey.flow.sent, method)
}

fn session_retry(cx: &mut TestAppContext, outcome: transport::Outcome, reconstruct: bool) {
    let uncertain = matches!(
        outcome,
        transport::Outcome::Disconnect
            | transport::Outcome::DisconnectAfterReceipt
            | transport::Outcome::Refuse { uncertain: true }
    );
    let mut journey = Journey::new(cx);
    let receipt = journey.flow.call::<SessionsCreate>(serde_json::from_value(serde_json::json!({
        "projectId":"project-atlas", "harness":"claude", "model":"claude:sonnet-5", "runtimeMode":"supervised"
    })).expect("create"));
    journey.flow.call::<SessionsSelectWorktree>(
        serde_json::from_value(serde_json::json!({
            "sessionId":receipt.session_id,"mode":"worktree","base":"main"
        }))
        .expect("pending workspace"),
    );
    journey.flow.until("new session listed", |workspace, _| {
        workspace
            .sessions
            .rows()
            .any(|row| row.id == receipt.session_id)
            .then_some(())
    });
    journey.flow.open(&receipt.session_id);
    journey
        .flow
        .until_action("new session can send", ComposerPrimaryAction::Send);
    journey
        .transport
        .next("sessions.selectWorktree", outcome, false);
    journey.composer().update(journey.flow.cx, |composer, cx| {
        composer.type_and_send("Use the prepared checkout", false, cx)
    });
    journey
        .flow
        .until("selection is refused or uncertain", |workspace, cx| {
            open_view(workspace).read(cx).error().map(str::to_owned)
        });
    journey
        .flow
        .until("link is ready for retry", |workspace, _| {
            workspace.link_open().then_some(())
        });
    if reconstruct {
        journey
            .flow
            .workspace
            .update_in(journey.flow.cx, |workspace, window, cx| {
                let tabs = workspace
                    .decks
                    .tabs()
                    .iter()
                    .filter(|tab| tab.content_id == receipt.session_id)
                    .map(|tab| tab.id.clone())
                    .collect();
                workspace.close_tabs(tabs, window, cx);
                workspace.drop_views(vec![receipt.session_id.clone()], cx);
            });
        journey.flow.open(&receipt.session_id);
    }
    journey
        .flow
        .until_action("refused text can be retried", ComposerPrimaryAction::Send);
    journey.composer().update(journey.flow.cx, |composer, cx| {
        composer.type_and_send("Use the prepared checkout", false, cx)
    });
    journey
        .flow
        .until_sent_as("sessions.send", "Use the prepared checkout");
    assert_eq!(
        frames(&journey, "worktrees.create").len(),
        1,
        "retry reuses the created worktree"
    );
    let selections: Vec<_> = frames(&journey, "sessions.selectWorktree")
        .into_iter()
        .filter(|frame| frame["params"]["worktreePath"].is_string())
        .collect();
    assert_eq!(selections.len(), 2);
    assert_eq!(selections[0]["params"], selections[1]["params"]);
    if uncertain {
        assert_eq!(selections[0]["commandId"], selections[1]["commandId"]);
    }
}

#[gpui::test]
fn a_session_reuses_its_prepared_first_send_worktree_after_selection_is_refused(
    cx: &mut TestAppContext,
) {
    session_retry(cx, transport::Outcome::Refuse { uncertain: false }, false);
}

#[gpui::test]
fn a_pending_first_send_is_not_a_retargetable_blank(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let receipt = journey.flow.call::<SessionsCreate>(serde_json::from_value(serde_json::json!({
        "projectId":"project-atlas", "harness":"claude", "model":"claude:sonnet-5", "runtimeMode":"supervised"
    })).expect("blank session"));
    journey.flow.open(&receipt.session_id);
    journey
        .flow
        .until_action("blank session loads", ComposerPrimaryAction::Send);
    journey.transport.next(
        "sessions.send",
        transport::Outcome::Refuse { uncertain: true },
        false,
    );
    journey.composer().update(journey.flow.cx, |composer, cx| {
        composer.type_and_send("The pending first turn stays here", false, cx)
    });
    let local = journey.flow.uncertain();
    let target = journey
        .flow
        .workspace
        .read_with(journey.flow.cx, |workspace, _| {
            workspace
                .sessions
                .projects()
                .iter()
                .find(|p| p.env.is_none() && unscoped(&p.id).1 != "project-atlas")
                .expect("another project")
                .cwd
                .clone()
        });
    journey
        .flow
        .workspace
        .update_in(journey.flow.cx, |workspace, window, cx| {
            workspace.select_project(&target, window, cx)
        });
    journey
        .flow
        .workspace
        .read_with(journey.flow.cx, |workspace, cx| {
            assert!(
                workspace.decks.session_tab(&receipt.session_id).is_some(),
                "an optimistic first user turn keeps its original conversation and retry target"
            );
            assert!(
                workspace
                    .views
                    .get(&receipt.session_id)
                    .expect("retained view")
                    .0
                    .read(cx)
                    .outgoing()
                    .iter()
                    .any(|outgoing| outgoing.local == local)
            );
        });
}

#[gpui::test]
fn a_session_replays_a_server_uncertain_selection_without_a_disconnect(cx: &mut TestAppContext) {
    session_retry(cx, transport::Outcome::Refuse { uncertain: true }, false);
}

#[gpui::test]
fn a_session_replays_its_uncertain_worktree_selection_without_creating_again(
    cx: &mut TestAppContext,
) {
    session_retry(cx, transport::Outcome::Disconnect, false);
}

#[gpui::test]
fn a_session_replays_a_lost_worktree_receipt_even_after_its_live_cwd_changes(
    cx: &mut TestAppContext,
) {
    session_retry(cx, transport::Outcome::DisconnectAfterReceipt, false);
}

#[gpui::test]
fn reconstructing_a_refused_composer_keeps_its_prepared_worktree_in_the_draft_snapshot(
    cx: &mut TestAppContext,
) {
    session_retry(cx, transport::Outcome::Refuse { uncertain: false }, true);
}

#[gpui::test]
fn reconstructing_an_uncertain_composer_keeps_the_original_worktree_selection_command(
    cx: &mut TestAppContext,
) {
    session_retry(cx, transport::Outcome::Disconnect, true);
}

fn quick_retry(cx: &mut TestAppContext, outcome: transport::Outcome) {
    let uncertain = matches!(
        outcome,
        transport::Outcome::Disconnect
            | transport::Outcome::DisconnectAfterReceipt
            | transport::Outcome::Refuse { uncertain: true }
    );
    let mut journey = Journey::new(cx);
    let quick = super::launches::open_quick(&mut journey);
    journey.transport.next(
        "sessions.draft",
        transport::Outcome::Refuse { uncertain: false },
        false,
    );
    quick.update(journey.flow.cx, |quick, cx| {
        quick.prompt().update(cx, |field, cx| {
            field.set_text("/draft Recover this Quick draft", cx)
        });
        quick.submit(false, cx);
    });
    let draft = journey
        .flow
        .until("Quick refusal opens its existing draft", |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            draft.read(cx).start().map(|_| draft.clone())
        });
    let composer = draft.read_with(journey.flow.cx, |draft, _| draft.composer().clone());
    composer.update(journey.flow.cx, |composer, cx| {
        composer.restore_new_worktree(cx)
    });
    journey.flow.until("the worktree base loads", |_, cx| {
        composer
            .read(cx)
            .draft_workspace(cx)
            .filter(|workspace| workspace.base.as_deref() == Some("main"))
    });
    journey
        .transport
        .next("sessions.selectWorktree", outcome, false);
    composer.update(journey.flow.cx, |composer, cx| {
        composer.type_and_send("Recover this Quick draft", false, cx)
    });
    journey
        .flow
        .until("the recovered send is refused", |_, cx| {
            draft
                .read(cx)
                .error()
                .filter(|error| !error.contains("Saving the draft failed"))
                .map(str::to_owned)
        });
    journey
        .flow
        .until("Quick retry reconnects", |workspace, _| {
            workspace.link_open().then_some(())
        });
    composer.update(journey.flow.cx, |composer, cx| {
        composer.type_and_send("Recover this Quick draft", false, cx)
    });
    journey
        .flow
        .until_sent_as("sessions.send", "Recover this Quick draft");
    assert_eq!(frames(&journey, "sessions.create").len(), 1);
    assert_eq!(
        frames(&journey, "worktrees.create").len(),
        1,
        "Quick recovery reuses the prepared tree"
    );
    let selections: Vec<_> = frames(&journey, "sessions.selectWorktree")
        .into_iter()
        .filter(|frame| frame["params"]["worktreePath"].is_string())
        .collect();
    assert_eq!(selections.len(), 2);
    assert_eq!(selections[0]["params"], selections[1]["params"]);
    if uncertain {
        assert_eq!(selections[0]["commandId"], selections[1]["commandId"]);
    }
}

#[gpui::test]
fn a_quick_recovery_reuses_its_prepared_worktree_after_selection_is_refused(
    cx: &mut TestAppContext,
) {
    quick_retry(cx, transport::Outcome::Refuse { uncertain: false });
}

#[gpui::test]
fn a_quick_recovery_replays_a_server_uncertain_selection_without_a_disconnect(
    cx: &mut TestAppContext,
) {
    quick_retry(cx, transport::Outcome::Refuse { uncertain: true });
}

#[gpui::test]
fn a_quick_recovery_reuses_its_prepared_worktree_after_selection_is_uncertain(
    cx: &mut TestAppContext,
) {
    quick_retry(cx, transport::Outcome::Disconnect);
}

#[gpui::test]
fn a_quick_recovery_replays_a_lost_worktree_selection_receipt(cx: &mut TestAppContext) {
    quick_retry(cx, transport::Outcome::DisconnectAfterReceipt);
}

#[gpui::test]
fn an_uncertain_post_create_quick_draft_replays_the_original_command_once(cx: &mut TestAppContext) {
    uncertain_draft(cx, true, false);
}

#[gpui::test]
fn an_uncertain_post_create_new_chat_draft_replays_the_original_command_once(
    cx: &mut TestAppContext,
) {
    uncertain_draft(cx, false, false);
}

#[gpui::test]
fn editing_a_new_chat_draft_after_uncertainty_keeps_the_new_text_after_replay(
    cx: &mut TestAppContext,
) {
    uncertain_draft(cx, false, true);
}

#[gpui::test]
fn editing_a_recovered_quick_draft_after_uncertainty_keeps_the_new_text_after_replay(
    cx: &mut TestAppContext,
) {
    uncertain_draft(cx, true, true);
}

fn uncertain_draft(cx: &mut TestAppContext, quick: bool, edited: bool) {
    let mut journey = Journey::new(cx);
    journey.transport.next(
        "sessions.draft",
        transport::Outcome::DisconnectAfterReceipt,
        false,
    );
    if quick {
        let quick = super::launches::open_quick(&mut journey);
        quick.update(journey.flow.cx, |quick, cx| {
            quick.prompt().update(cx, |field, cx| {
                field.set_text("/draft Save exactly one draft", cx)
            });
            quick.submit(false, cx);
        });
    } else {
        journey
            .flow
            .workspace
            .update_in(journey.flow.cx, |workspace, window, cx| {
                workspace.new_session(None, window, cx)
            });
        let composer = journey.flow.until("new chat loads", |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            draft
                .read(cx)
                .start()
                .map(|_| draft.read(cx).composer().clone())
        });
        composer.update(journey.flow.cx, |composer, cx| {
            composer.type_and_send("/draft Save exactly one draft", false, cx)
        });
    }
    let draft = journey.flow.until(
        "uncertain Draft retains its created session",
        |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            draft.read(cx).error()?;
            draft.read(cx).start().map(|_| draft.clone())
        },
    );
    journey
        .flow
        .until("Draft replay reconnects", |workspace, _| {
            workspace.link_open().then_some(())
        });
    let original = draft.read_with(journey.flow.cx, |draft, _| draft.cwd().to_owned());
    draft.update(journey.flow.cx, |draft, cx| {
        draft.retarget("another-project".into(), "/work/another".into(), cx)
    });
    assert_eq!(
        draft.read_with(journey.flow.cx, |draft, _| draft.cwd().to_owned()),
        original,
        "a pending Draft must resolve before its retained command can be retargeted"
    );
    let composer = draft.read_with(journey.flow.cx, |draft, _| draft.composer().clone());
    if edited {
        composer.update(journey.flow.cx, |composer, cx| {
            composer.restore_new_worktree(cx)
        });
        journey.flow.until("edited Draft workspace loads", |_, cx| {
            composer
                .read(cx)
                .draft_workspace(cx)
                .filter(|workspace| workspace.base.as_deref() == Some("main"))
        });
    }
    composer.update(journey.flow.cx, |composer, cx| {
        composer.type_and_send(
            if edited {
                "/draft Save the edited draft"
            } else {
                "/draft Save exactly one draft"
            },
            false,
            cx,
        )
    });
    journey
        .flow
        .until("the replay opens the saved session", |workspace, _| {
            workspace.new_session_draft().is_none().then_some(())
        });
    assert_eq!(frames(&journey, "sessions.create").len(), 1);
    let saves = frames(&journey, "sessions.draft");
    assert_eq!(saves.len(), 2);
    assert_eq!(
        saves[0]["commandId"], saves[1]["commandId"],
        "uncertainty retries the original command, not a second draft"
    );
    if edited {
        journey.flow.until(
            "the newer editor text survives the earlier Draft replay",
            |workspace, cx| {
                let view = open_view(workspace).read(cx);
                (view.composer().read(cx).draft(cx)?.text == "/draft Save the edited draft")
                    .then_some(())
            },
        );
        let selected = frames(&journey, "sessions.selectWorktree");
        assert_eq!(
            selected.last().expect("edited metadata")["params"]["mode"],
            "worktree"
        );
        assert!(
            frames(&journey, "worktrees.create").is_empty(),
            "editing Draft metadata never creates a checkout"
        );
        return;
    }
    journey.flow.until("exactly one saved Draft is visible", |workspace, cx| {
        let session = live_value(workspace, cx)?;
        (session.session.blocks.iter().filter(|block| matches!(block.as_ref(), Block::User(user) if user.draft && user.text == "Save exactly one draft")).count() == 1).then_some(())
    });
}
