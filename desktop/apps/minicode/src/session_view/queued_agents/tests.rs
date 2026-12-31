use super::*;
use crate::settings::flow_tests::{Fixture, until};
use minicode_connection::minicode_protocol::sessions::SessionSync;
use std::sync::Arc;

struct PendingHost(Entity<SessionView>);
impl Render for PendingHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

#[gpui::test]
fn an_incoming_uncertain_message_draws_above_an_empty_composer_with_only_discard(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
    let view = cx.new(|cx| {
        SessionView::new(
            crate::drafts::DraftKey {
                environment_id: "local".into(),
                session_id: "session-rich".into(),
            },
            "session-rich".into(),
            input,
            fixture.machine.clone(),
            Rc::new(Clock::system()),
            cx,
        )
    });
    until(cx, "served conversation", |cx| {
        view.read(cx).live.value().is_some()
    });
    view.update(cx, |view, cx| {
        let mut host = view.live.value().expect("served session").clone();
        host.session.blocks.clear();
        host.session.queued_messages[0].agent_messages = vec![serde_json::from_value(serde_json::json!({
            "version": 1, "kind": "task", "from": "unknown-sender", "to": "session-rich", "body": "Review the waiting work"
        })).expect("incoming task")];
        host.session.uncertain_queue_ids = vec!["queued-demo".into()];
        view.step(Ok(Step::Snapshot { data: SessionSync::Snapshot { value: host, window: None }, cursor: "incoming-fixture".into() }), cx);
    });
    let (_, cx) = cx.add_window_view(|_, _| PendingHost(view));
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    let pending = cx
        .debug_bounds("pending-agent-messages")
        .expect("incoming message is drawn even without transcript blocks");
    let composer = cx.read(|cx| {
        minicode_ui::locator::find(
            minicode_ui::locator::located(cx),
            &minicode_ui::locator::Find::Label(crate::composer::PLACEHOLDER.trim_end().into()),
            None,
        )
        .expect("empty conversation composer")
        .bounds
    });
    assert!(pending.bottom() <= composer.top());
    cx.read(|cx| {
        for id in [
            "edit-backend-queued-demo",
            "steer-backend-queued-demo",
            "remove-backend-queued-demo",
            "resume-backend-queue",
        ] {
            assert!(
                minicode_ui::locator::find(
                    minicode_ui::locator::located(cx),
                    &minicode_ui::locator::Find::Id(id.into()),
                    None
                )
                .is_none(),
                "incoming uncertain messages cannot use {id}"
            );
        }
    });
    let discard = cx
        .debug_bounds("discard-pending-agent-queued-demo")
        .expect("explicit uncertain-agent discard");
    cx.simulate_click(discard.center(), gpui::Modifiers::none());
    until(cx, "incoming discard reaches the machine", |_| {
        !fixture.calls("sessions.queue.remove").is_empty()
    });
    assert_eq!(
        fixture.calls("sessions.queue.remove")[0]["params"]["queueId"],
        "queued-demo"
    );
    assert!(fixture.calls("sessions.queue.update").is_empty());
    assert!(fixture.calls("sessions.queue.steer").is_empty());
}

#[gpui::test]
fn an_incoming_task_and_a_childs_steered_outcome_wait_as_dashed_bubbles(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
    let view = cx.new(|cx| {
        SessionView::new(
            crate::drafts::DraftKey {
                environment_id: "local".into(),
                session_id: "session-rich".into(),
            },
            "session-rich".into(),
            input,
            fixture.machine.clone(),
            Rc::new(Clock::system()),
            cx,
        )
    });
    until(cx, "served conversation", |cx| {
        view.read(cx).live.value().is_some()
    });
    view.update(cx, |view, cx| {
        let mut host = view.live.value().expect("served session").clone();
        host.session.blocks.clear();
        host.session.busy = true;
        let mut steer = host.session.queued_messages[0].clone();
        steer.id = "queued-steer".into();
        steer.follow_up = Some(minicode_connection::minicode_protocol::settings::FollowUpBehavior::Steer);
        steer.agent_messages = vec![serde_json::from_value(serde_json::json!({
            "version": 1, "kind": "outcome", "status": "settled", "from": "child-1",
            "to": "session-rich", "body": "Finished the review"
        })).expect("a report")];
        host.session.queued_messages[0].agent_messages = vec![serde_json::from_value(serde_json::json!({
            "version": 1, "kind": "task", "from": "unknown-sender", "to": "session-rich", "body": "Review the waiting work"
        })).expect("incoming task")];
        host.session.queued_messages.push(steer);
        view.step(Ok(Step::Snapshot { data: SessionSync::Snapshot { value: host, window: None }, cursor: "incoming-fixture".into() }), cx);
        view.transcript.set_child_agents(vec![crate::transcript::ChildAgent {
            row: minicode_app_client::rules::agent_tree::AgentTreeRow {
                id: "child-1".into(),
                title: "Reviewer".into(),
                created_at: 0,
                parent_session_id: Some("session-rich".into()),
                mascot: None,
                cwd: "/tmp".into(),
                project_id: None,
                harness: None,
                fields: Default::default(),
            },
        }]);
    });
    let (_, cx) = cx.add_window_view(|_, _| PendingHost(view.clone()));
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("bubble-pending-envelope-queued-steer-0-pending")
            .is_some(),
        "a steered report waits in the feed until the parent reads it"
    );
    let task = cx
        .debug_bounds("pending-agent-messages")
        .expect("the incoming task is drawn");
    let ghost = cx
        .debug_bounds("bubble-pending-envelope-queued-demo-0-pending")
        .expect("an incoming task uses the sent-user ghost outline");
    assert!(task.contains(&ghost.center()));

    let discard = "discard-pending-agent-asks";
    for (paused, uncertain) in [(false, false), (true, false), (true, true)] {
        view.update(cx, |view, cx| {
            view.stage_agent_delivery(
                |host| {
                    host.session.busy = false;
                    host.session.queue_status = paused.then_some(QueueStatus::Paused);
                    host.session.queued_messages = vec![
                        serde_json::from_value(serde_json::json!({
                            "id": "asks", "text": "raw", "agentMessages": [{
                                "version": 1, "kind": "attention", "from": "child-1",
                                "to": "session-rich", "deliveryId": "asks", "body": "Which gate?"
                            }]
                        }))
                        .expect("a child's request"),
                    ];
                    host.session.uncertain_queue_ids =
                        uncertain.then(|| "asks".to_owned()).into_iter().collect();
                },
                cx,
            );
        });
        minicode_launch::testing::render_frame(cx);
        assert_eq!(cx.debug_bounds(discard).is_some(), uncertain);
        assert_eq!(
            cx.debug_bounds("discard-paused-agents").is_some(),
            paused && !uncertain,
            "a request its row already shows is drawn here only while it holds the queue"
        );
    }
}

#[gpui::test]
fn a_passive_finding_reconciles_queue_and_transcript_by_delivery_id(cx: &mut gpui::TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
    let view = cx.new(|cx| {
        SessionView::new(
            crate::drafts::DraftKey {
                environment_id: "local".into(),
                session_id: "session-rich".into(),
            },
            "session-rich".into(),
            input,
            fixture.machine.clone(),
            Rc::new(Clock::system()),
            cx,
        )
    });
    until(cx, "served conversation", |cx| {
        view.read(cx).live.value().is_some()
    });
    let finding: AgentMessage = serde_json::from_value(serde_json::json!({
        "version": 1, "kind": "notice", "coordination": "finding", "deliveryId": "finding", "policy": "passive",
        "from": "worker", "to": "session-rich", "body": "Found the missing retry."
    })).expect("passive finding");
    let question: AgentMessage = serde_json::from_value(serde_json::json!({
        "version": 1, "kind": "notice", "coordination": "question", "deliveryId": "question",
        "from": "tester", "to": "session-rich", "body": "Which target should I use?"
    }))
    .expect("pending question");
    view.update(cx, |view, cx| {
        view.set_senders(
            HashMap::from([(
                "worker".into(),
                crate::transcript::AgentSender {
                    title: "Test worker".into(),
                    harness: "claude".parse().expect("a harness"),
                    row_id: "worker".into(),
                    running: false,
                },
            )]),
            cx,
        );
        view.stage_agent_delivery(
            |host| {
                host.session.blocks.clear();
                host.session.queued_messages.clear();
                host.session.busy = false;
                host.session.queue_status = Some(QueueStatus::Paused);
                host.session.pending_agent_messages = vec![finding.clone(), question];
            },
            cx,
        );
    });
    let (_, cx) = cx.add_window_view(|_, _| PendingHost(view.clone()));
    minicode_launch::testing::render_frame(cx);
    let ghost = "bubble-agent-message:finding-pending";
    assert!(cx.debug_bounds(ghost).is_some());
    assert!(
        cx.debug_bounds("bubble-agent-message:question-pending")
            .is_some()
    );
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let has_status = |cx: &mut gpui::VisualTestContext, name: &str| {
        cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("reader tree")
            .controls()
            .iter()
            .any(|c| c.role == "Status" && c.name == name)
    };
    assert!(has_status(cx, "Passive \u{b7} next turn"));
    assert!(has_status(cx, "Paused"));
    assert!(!has_status(cx, "Queued for next turn"));
    assert!(cx.debug_bounds("discard-pending-agent-finding").is_none());
    assert!(cx.debug_bounds("resume-backend-queue").is_none());

    view.update_in(cx, |view, _, cx| {
        view.stage_agent_delivery(|host| host.session.queue_status = None, cx);
    });
    minicode_launch::testing::render_frame(cx);
    assert!(has_status(cx, "Passive \u{b7} next turn"));
    assert!(has_status(cx, "Queued for next turn"));

    view.update_in(cx, |view, _, cx| {
        view.stage_agent_delivery(
            |host| {
                host.session.queue_status = Some(QueueStatus::Paused);
            },
            cx,
        )
    });
    minicode_launch::testing::render_frame(cx);

    view.update_in(cx, |view, _, cx| {
        view.stage_agent_delivery(
            |host| {
                host.session.parent_session_id = Some("parent".into());
                host.session.queued_messages.push(serde_json::from_value(serde_json::json!({
            "id": "real-queue", "text": "raw harness envelope", "agentMessages": [finding]
        })).expect("a queued finding"));
                host.session.uncertain_queue_ids = vec!["real-queue".into()];
            },
            cx,
        )
    });
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds(ghost).is_some());
    let uncertain_tree = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("reader tree");
    assert_eq!(
        uncertain_tree
            .controls()
            .iter()
            .filter(|c| c.role == "Status" && c.name == "Delivery uncertain")
            .count(),
        1
    );
    assert!(
        cx.debug_bounds("discard-pending-agent-real-queue")
            .is_some()
    );
    assert!(
        cx.debug_bounds("bubble-agent-message:question-pending")
            .is_some()
    );

    view.update_in(cx, |view, _, cx| {
        view.stage_agent_delivery(
            |host| {
                host.session.blocks = vec![
                    Arc::new(Block::User(UserBlock {
                        id: "uncertain-steer".into(),
                        text: "an earlier raw envelope".into(),
                        dispatched_at: Some(50),
                        agent_messages: vec![finding.clone()],
                        ..UserBlock::default()
                    })),
                    Arc::new(Block::User(UserBlock {
                        id: "accepted-steer".into(),
                        text: "raw harness envelope".into(),
                        accepted_at: Some(100),
                        agent_messages: vec![finding.clone(), finding],
                        ..UserBlock::default()
                    })),
                ];
            },
            cx,
        )
    });
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds(ghost).is_none());
    assert!(
        cx.debug_bounds("agent-message:finding-pending-status")
            .is_none()
    );
    assert!(
        cx.debug_bounds("discard-pending-agent-real-queue")
            .is_none()
    );
    assert!(cx.debug_bounds("bubble-agent-message:finding").is_some());
    assert!(
        cx.debug_bounds("bubble-agent-message:question-pending")
            .is_some()
    );
    let sender = cx
        .debug_bounds("agent-message:finding-sender")
        .expect("accepted sender");
    let body = cx
        .debug_bounds("bubble-agent-message:finding")
        .expect("accepted finding");
    assert_eq!(sender.left(), body.left());
    assert!(sender.bottom() <= body.top());
    cx.update(|window, cx| {
        let frame = minicode_ui::locator::fresh_frame(window, cx);
        assert!(
            minicode_ui::locator::find(
                &frame,
                &minicode_ui::locator::Find::Id("agent-message:finding-sender".into()),
                None,
            )
            .is_some()
        );
    });
}

#[gpui::test]
fn live_and_after_status_lines_stay_below_pending_and_steered_incoming_agent_messages(
    cx: &mut gpui::TestAppContext,
) {
    use crate::transcript::{AFTER_LINE, HeadAgent, LIVE_LINE};
    use minicode_connection::minicode_protocol::sessions::{LatestTurn, SessionStatus, TurnState};
    use minicode_ui::OrbState;

    let fixture = Fixture::new(cx);
    let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
    let view = cx.new(|cx| {
        SessionView::new(
            crate::drafts::DraftKey {
                environment_id: "local".into(),
                session_id: "session-rich".into(),
            },
            "session-rich".into(),
            input,
            fixture.machine.clone(),
            Rc::new(Clock::system()),
            cx,
        )
    });
    until(cx, "served conversation", |cx| {
        view.read(cx).live.value().is_some()
    });
    let finding: AgentMessage = serde_json::from_value(serde_json::json!({
        "version": 1,
        "kind": "notice",
        "coordination": "finding",
        "deliveryId": "bench-finding",
        "from": "bench-worker",
        "to": "session-rich",
        "body": "spark-dec9-repair status: gateway path restored 07:56Z."
    }))
    .expect("worker finding");
    let running_prompt = Arc::new(Block::User(UserBlock {
        id: "u1".into(),
        text: "Correction review complete.".into(),
        started_at: Some(1_000),
        accepted_at: Some(1_000),
        turn: Some(LatestTurn {
            run_id: "run-1".into(),
            state: TurnState::Running,
            dispatched_at: Some(1_000),
            accepted_at: Some(1_000),
            ..LatestTurn::default()
        }),
        ..UserBlock::default()
    }));
    let running_tool: Arc<Block> = Arc::new(
        serde_json::from_value(serde_json::json!({
            "role": "tool",
            "id": "tool-1",
            "title": "Bash",
            "kind": "execute",
            "status": "running",
            "preview": { "kind": "shell", "command": "pnpm test" }
        }))
        .expect("running tool block"),
    );

    let set_running_worker = |view: &mut SessionView| {
        view.transcript.set_head_agents(vec![HeadAgent {
            target: Some(crate::transcript::AgentTarget::Session(
                "bench-worker".into(),
            )),
            name: "Spark concurrency benchmarks".into(),
            state: OrbState::Working,
            question: false,
            reason: None,
            failed_at: None,
            failed_by: None,
        }]);
    };

    view.update(cx, |view, cx| {
        view.set_senders(
            HashMap::from([(
                "bench-worker".into(),
                crate::transcript::AgentSender {
                    title: "Spark concurrency benchmarks".into(),
                    harness: "codex".parse().expect("a harness"),
                    row_id: "bench-worker".into(),
                    running: true,
                },
            )]),
            cx,
        );
        view.stage_agent_delivery(
            |host| {
                host.status = SessionStatus::Running;
                host.run_id = Some("run-1".into());
                host.session.busy = true;
                host.session.background_agents = 1;
                host.session.queued_messages.clear();
                host.session.blocks = vec![running_prompt.clone(), running_tool.clone()];
                host.session.pending_agent_messages = vec![finding.clone()];
            },
            cx,
        );
        set_running_worker(view);
    });
    let (_, cx) = cx.add_window_view(|_, _| PendingHost(view.clone()));
    minicode_launch::testing::render_frame(cx);

    let ghost_selector = "bubble-agent-message:bench-finding-pending";
    let pending_ghost = cx
        .debug_bounds(ghost_selector)
        .expect("queued/pending ghost agent bubble");
    let live_line = cx.debug_bounds(LIVE_LINE).expect("running status line");
    assert!(
        pending_ghost.bottom() <= live_line.top(),
        "pending ghost bubble {pending_ghost:?} should draw above live status line {live_line:?}"
    );

    view.update_in(cx, |view, _, cx| {
        view.stage_agent_delivery(
            |host| {
                host.session.blocks = vec![
                    running_prompt.clone(),
                    running_tool.clone(),
                    Arc::new(Block::User(UserBlock {
                        id: "steer-1".into(),
                        text: "raw harness envelope".into(),
                        dispatched_at: Some(1_100),
                        accepted_at: None,
                        agent_messages: vec![finding.clone()],
                        ..UserBlock::default()
                    })),
                ];
            },
            cx,
        );
    });
    minicode_launch::testing::render_frame(cx);
    let steered_ghost = cx
        .debug_bounds(ghost_selector)
        .expect("unacknowledged steered ghost agent bubble");
    let live_line = cx
        .debug_bounds(LIVE_LINE)
        .expect("running status line after unacknowledged steer");
    assert!(
        steered_ghost.bottom() <= live_line.top(),
        "steered ghost bubble {steered_ghost:?} should draw above live status line {live_line:?}"
    );

    view.update_in(cx, |view, _, cx| {
        view.stage_agent_delivery(
            |host| {
                host.session.blocks = vec![
                    running_prompt.clone(),
                    running_tool.clone(),
                    Arc::new(Block::User(UserBlock {
                        id: "steer-1".into(),
                        text: "raw harness envelope".into(),
                        dispatched_at: Some(1_100),
                        accepted_at: Some(1_150),
                        agent_messages: vec![finding.clone()],
                        ..UserBlock::default()
                    })),
                ];
            },
            cx,
        );
    });
    minicode_launch::testing::render_frame(cx);
    let accepted_bubble = cx
        .debug_bounds("bubble-agent-message:bench-finding")
        .expect("acknowledged steered agent bubble");
    let live_line = cx
        .debug_bounds(LIVE_LINE)
        .expect("running status line after acknowledged steer");
    assert!(
        accepted_bubble.bottom() <= live_line.top(),
        "acknowledged steer bubble {accepted_bubble:?} should draw above live status line {live_line:?}"
    );

    view.update_in(cx, |view, _, cx| {
        view.stage_agent_delivery(
            |host| {
                host.status = SessionStatus::Idle;
                host.run_id = None;
                host.session.busy = false;
                host.session.background_agents = 1;
                host.session.blocks = vec![
                    Arc::new(Block::User(UserBlock {
                        id: "u1".into(),
                        text: "Correction review complete.".into(),
                        started_at: Some(1_000),
                        accepted_at: Some(1_000),
                        duration_ms: Some(900),
                        turn: Some(LatestTurn {
                            run_id: "run-1".into(),
                            state: TurnState::Settled,
                            dispatched_at: Some(1_000),
                            accepted_at: Some(1_000),
                            ended_at: Some(1_900),
                            ..LatestTurn::default()
                        }),
                        ..UserBlock::default()
                    })),
                    Arc::new(
                        serde_json::from_value(serde_json::json!({
                            "role": "assistant",
                            "id": "a1",
                            "text": "Waiting on benchmarks."
                        }))
                        .expect("assistant reply"),
                    ),
                ];
                host.session.pending_agent_messages = vec![finding.clone()];
            },
            cx,
        );
        set_running_worker(view);
    });
    minicode_launch::testing::render_frame(cx);
    let passive_ghost = cx
        .debug_bounds(ghost_selector)
        .expect("passive ghost bubble while child works");
    let after_line = cx
        .debug_bounds(AFTER_LINE)
        .expect("working subagent status line after settled turn");
    assert!(
        passive_ghost.bottom() <= after_line.top(),
        "passive ghost bubble {passive_ghost:?} should draw above working-subagent after line {after_line:?}"
    );
}
