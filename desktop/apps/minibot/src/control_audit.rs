use super::*;
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};

fn app(cx: &mut VisualTestContext) -> Entity<MiniApp> {
    cx.update(|window, _| window.root::<MiniApp>())
        .flatten()
        .expect("MiniApp")
}

fn frame(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    frame(cx);
    let bounds = cx
        .debug_bounds(Box::leak(selector.to_owned().into_boxed_str()))
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    frame(cx);
}

#[gpui::test]
fn control_audit_rail_triggers_open_search_machine_choice_side_chat_and_settings(
    cx: &mut TestAppContext,
) {
    let (cx, _kept) =
        crate::accessibility::staged_window("minibot-home", cx).expect("synthetic home");
    let app = app(cx);
    click(cx, "rail-machine");
    assert!(app.read_with(cx, |app, cx| app.picker.read(cx).is_open()));
    click(cx, "machine-picker-cancel");
    assert!(!app.read_with(cx, |app, cx| app.picker.read(cx).is_open()));
    click(cx, "rail-search");
    assert!(app.read_with(cx, |app, cx| app.search.read(cx).is_open()));
    click(cx, "search-close");
    assert!(!app.read_with(cx, |app, cx| app.search.read(cx).is_open()));
    click(cx, "rail-new-chat");
    assert!(app.read_with(cx, |app, cx| app.new_chat.read(cx).is_open()));
    click(cx, "new-side-chat-close");
    assert!(!app.read_with(cx, |app, cx| app.new_chat.read(cx).is_open()));
    click(cx, "rail-settings");
    assert!(app.read_with(cx, |app, cx| app.settings.read(cx).is_open()));
    click(cx, "settings-close");
    assert!(!app.read_with(cx, |app, cx| app.settings.read(cx).is_open()));
}

#[gpui::test]
fn control_audit_each_visible_rail_chat_and_its_tabs_select_and_close_the_right_conversation(
    cx: &mut TestAppContext,
) {
    let (cx, _kept) =
        crate::accessibility::staged_window("minibot-home", cx).expect("synthetic home");
    let app = app(cx);
    let ids: Vec<String> = app.read_with(cx, |app, cx| {
        let home = app.live.read(cx).home_id();
        app.side_data
            .read(cx)
            .side_chats(home)
            .iter()
            .map(|row| row.id.clone())
            .collect()
    });
    assert!(!ids.is_empty());
    for (index, id) in ids.iter().enumerate() {
        app.update(cx, |app, cx| {
            app.rail_scroll.scroll_to_item(5 + index);
            cx.notify();
        });
        click(cx, &format!("rail-chat-{id}"));
        assert_eq!(
            app.read_with(cx, |app, _| app.sides.active().cloned()),
            Some(SideView::Session(id.clone()))
        );
        click(cx, "tab-mini");
        assert!(app.read_with(cx, |app, _| app.sides.active().is_none()));
        click(cx, &format!("tab-session:{id}"));
        assert_eq!(
            app.read_with(cx, |app, _| app.sides.active().cloned()),
            Some(SideView::Session(id.clone()))
        );
        click(cx, &format!("tab-session:{id}-close"));
        assert!(!app.read_with(cx, |app, _| app.sides.is_open()));
    }
}

#[gpui::test]
fn control_audit_each_preview_expand_and_its_tab_close_returns_to_the_feed(
    cx: &mut TestAppContext,
) {
    let (cx, _kept) =
        crate::accessibility::staged_window("minibot-empty", cx).expect("synthetic empty home");
    let app = app(cx);
    for kind in crate::cards::CARD_KINDS {
        click(cx, &format!("card-open-{}", kind.id()));
        assert_eq!(
            app.read_with(cx, |app, _| app.sides.active().cloned()),
            Some(SideView::Card(kind))
        );
        click(cx, "tab-mini");
        assert!(app.read_with(cx, |app, _| app.sides.active().is_none()));
        click(cx, &format!("tab-card:{}", kind.id()));
        assert_eq!(
            app.read_with(cx, |app, _| app.sides.active().cloned()),
            Some(SideView::Card(kind))
        );
        click(cx, "card-col-close");
        assert!(!app.read_with(cx, |app, _| app.sides.is_open()));
        click(cx, &format!("card-open-{}", kind.id()));
        click(cx, &format!("tab-card:{}-close", kind.id()));
        assert!(!app.read_with(cx, |app, _| app.sides.is_open()));
    }
}

#[gpui::test]
fn control_audit_subagent_header_each_list_row_earlier_and_close_work(cx: &mut TestAppContext) {
    let (cx, _kept) = crate::accessibility::staged_window("minibot-subagents-panel", cx)
        .expect("synthetic sub-agents");
    let app = app(cx);
    let panel = app.read_with(cx, |app, cx| {
        app.subagents.read(cx).panel(cx).expect("panel")
    });
    let ids: Vec<_> = minibot_native::subagents::listed_rows(&panel)
        .iter()
        .map(|row| row.id.clone())
        .collect();
    assert_eq!(ids.len(), 7, "all seven React list rows are covered");
    for id in ids {
        click(cx, &format!("subagent-{id}"));
        assert!(
            cx.debug_bounds("subagents-back").is_some(),
            "{id} opens its detail"
        );
        click(cx, "subagents-back");
        assert!(cx.debug_bounds("subagents-earlier").is_some());
    }
    let earlier = panel.earlier.first().expect("earlier rows").id.clone();
    assert!(
        cx.debug_bounds(Box::leak(format!("subagent-{earlier}").into_boxed_str()))
            .is_none()
    );
    click(cx, "subagents-earlier");
    assert!(
        cx.debug_bounds(Box::leak(format!("subagent-{earlier}").into_boxed_str()))
            .is_some()
    );
    click(cx, "subagents-close");
    assert!(!app.read_with(cx, |app, cx| app.subagents.read(cx).is_open()));
    click(cx, "subagents-button");
    assert!(app.read_with(cx, |app, cx| app.subagents.read(cx).is_open()));
    click(cx, "subagents-button");
    assert!(!app.read_with(cx, |app, cx| app.subagents.read(cx).is_open()));
    let turns: Vec<_> = app.read_with(cx, |app, cx| {
        app.conversation
            .read(cx)
            .turns()
            .iter()
            .filter_map(|turn| {
                if let minicode_app_client::rules::session_turns::Turn::Agent(agent) = turn {
                    Some(agent.id.clone())
                } else {
                    None
                }
            })
            .collect()
    });
    let pill = turns
        .iter()
        .map(|turn| format!("subagent-pill-{turn}"))
        .find(|id| {
            cx.debug_bounds(Box::leak(id.clone().into_boxed_str()))
                .is_some()
        })
        .expect("the visible turn sub-agent pill");
    click(cx, &pill);
    assert!(app.read_with(cx, |app, cx| app.subagents.read(cx).is_open()));
}

#[gpui::test]
fn control_audit_the_side_header_archive_button_opens_and_cancels_its_confirmation(
    cx: &mut TestAppContext,
) {
    let (cx, _kept) = crate::accessibility::staged_window("minibot-open-child", cx)
        .expect("synthetic child conversation");
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Archive conversation");
    assert!(cx.debug_bounds("archive-dialog").is_some());
    crate::dialog_audit::assert_dialog_buttons(cx, "archive");
    click(cx, "archive-cancel");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    frame(cx);
    assert!(cx.debug_bounds("archive-dialog").is_none());
}

#[gpui::test]
fn control_audit_a_childs_background_stop_asks_before_stopping_everything(cx: &mut TestAppContext) {
    let (cx, _kept) = crate::accessibility::staged_window("minibot-agent-status-background", cx)
        .expect("background child");
    click(cx, "subagents-button");
    click(cx, "subagent-agent:status-child");
    super::journey_app::wait_until(cx, "child background Stop appears", |cx| {
        cx.debug_bounds("subagent-stop").is_some()
    });
    click(cx, "subagent-stop");
    assert!(
        cx.debug_bounds("stop-all").is_some(),
        "Stop asks for confirmation, even though the child is idle"
    );
    click(cx, "cancel-stop");
    assert!(
        cx.debug_bounds("stop-all").is_none(),
        "Cancel leaves background work running"
    );
}

#[gpui::test]
fn control_audit_folded_side_chats_show_their_title_and_status_and_reopen(cx: &mut TestAppContext) {
    let (cx, _kept) = crate::accessibility::staged_window("minibot-home", cx).expect("home");
    let app = app(cx);
    app.update(cx, |app, cx| {
        let mut prefs = app.preferences.clone();
        prefs.side_chats = minibot_native::settings::appearance::SideChats::Columns;
        app.set_preferences(prefs, cx);
    });
    let ids = app.read_with(cx, |app, cx| {
        app.side_data
            .read(cx)
            .side_chats(app.live.read(cx).home_id())
            .iter()
            .take(3)
            .map(|row| row.id.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(ids.len(), 3);
    for id in &ids {
        super::drafts_journey::open(&app, id, cx);
    }
    frame(cx);
    let key = format!("session:{}", ids[0]);
    assert!(
        cx.debug_bounds(format!("{key}-strip-title").leak())
            .is_some(),
        "a visible title accompanies the face"
    );
    assert!(
        cx.debug_bounds(format!("{key}-strip-status").leak())
            .is_some(),
        "the live status is visible"
    );
    click(cx, &format!("{key}-strip"));
    assert!(app.read_with(cx, |app, _| {
        app.sides
            .expanded()
            .iter()
            .any(|view| matches!(view, SideView::Session(id) if id == &ids[0]))
    }));
}

#[gpui::test]
fn control_audit_earlier_sub_agents_answer_the_keyboard(cx: &mut TestAppContext) {
    let (cx, _kept) = crate::accessibility::staged_window("minibot-subagents-panel", cx)
        .expect("synthetic sub-agents");
    let app = app(cx);
    let panel = app.read_with(cx, |app, cx| {
        app.subagents.read(cx).panel(cx).expect("panel")
    });
    let earlier = panel.earlier.first().expect("earlier rows").id.clone();
    let row: &'static str = Box::leak(format!("subagent-{earlier}").into_boxed_str());
    frame(cx);
    assert!(cx.debug_bounds(row).is_none());
    crate::conversation::tests::keyboard::press_by_keyboard(
        cx,
        &format!("Earlier {}", panel.earlier.len()),
    );
    frame(cx);
    assert!(cx.debug_bounds(row).is_some(), "Enter opened Earlier");
}

#[gpui::test]
fn control_audit_jump_to_latest_answers_the_keyboard(cx: &mut TestAppContext) {
    let (cx, _kept) = crate::accessibility::staged_window("minibot-long-reply", cx)
        .expect("synthetic long reply");
    frame(cx);
    assert!(cx.debug_bounds("jump-to-end").is_some());
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Jump to latest");
    frame(cx);
    assert!(
        cx.debug_bounds("jump-to-end").is_none(),
        "Enter jumped to the end"
    );
}

#[gpui::test]
fn control_audit_the_composers_uncertain_model_change_retries_from_the_keyboard(
    cx: &mut TestAppContext,
) {
    let (cx, (server, _data)) =
        crate::accessibility::staged_window("minibot-home", cx).expect("synthetic home");
    let app = app(cx);
    let live = app.read_with(cx, |app, _| app.live.clone());
    let agent = cx.update(|_, cx| crate::session_agent::SessionAgent::shared(&live, cx));
    let runtime = minicode_connection::runtime().expect("runtime");
    let control = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    control.send(serde_json::json!({"action":"hold", "method":"sessions.configure"}));
    agent.update(cx, |agent, cx| {
        let home = live.read(cx).home.as_ref().expect("home");
        let mut model_settings = home.session.model_settings.clone();
        model_settings.insert("thinking".into(), "high".into());
        agent.configure(
            minicode_minibot_logic::rules::agent_options::HomeAgent {
                harness: home.session.harness,
                model: home.session.model.clone(),
                model_settings,
            },
            cx,
        );
    });
    frame(cx);
    control.drop_link();
    super::journey_app::wait_until(cx, "the model change becomes uncertain", |cx| {
        agent.read_with(cx, |agent, _| agent.uncertain.is_some())
    });
    let command_id = agent.read_with(cx, |agent, _| {
        agent.uncertain.clone().expect("uncertain command")
    });
    agent.update(cx, |agent, cx| agent.retry(cx));
    agent.read_with(cx, |agent, _| {
        assert_eq!(
            agent.uncertain.as_deref(),
            Some(command_id.as_str()),
            "an offline Retry preserves the receipt"
        )
    });
    control.send(serde_json::json!({"action":"release", "method":"sessions.configure"}));
    control.release_link();
    super::journey_app::wait_until(cx, "the machine reconnects", |cx| {
        live.read_with(cx, |live, _| {
            matches!(live.status, crate::live::Status::Open { .. })
        })
    });
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Retry");
    super::journey_app::wait_until(cx, "Retry confirms the model change", |cx| {
        agent.read_with(cx, |agent, _| !agent.busy)
    });
    agent.read_with(cx, |agent, _| {
        assert!(agent.uncertain.is_none());
        assert!(agent.error.is_none(), "{:?}", agent.error);
    });
}

#[gpui::test]
fn control_audit_usage_limit_dismiss_answers_the_keyboard(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("data root");
    let (app, cx) = super::rail_host::tests::wide(cx, root.path());
    let live = app.read_with(cx, |app, _| app.live.clone());
    live.update(cx, |live, cx| {
        live.status = crate::live::Status::Open { generation: 1, environment: "synthetic".into() };
        live.home = Some(crate::conversation::tests::notes::limited_session(i64::MAX / 2));
        live.profile = Some(serde_json::from_value(serde_json::json!({"name":"Mini","shape":"round","color":"green","tone":"brief","onboarded":true,"updatedAt":1,"home":{"sessionId":"home-1","projectId":"p1","cwd":"/synthetic"}})).expect("profile"));
        cx.notify();
    });
    frame(cx);
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Dismiss");
    assert!(live.read_with(cx, |live, _| {
        live.requests.contains_key(crate::live::USAGE_LIMIT)
    }));
}

#[gpui::test]
fn control_audit_unconfirmed_open_and_retry_answer_the_keyboard(cx: &mut TestAppContext) {
    use crate::live::{Outcome, RequestMethod, RequestOutcome, Sending};
    let (cx, _kept) = crate::accessibility::staged_window("minibot-home", cx).expect("home");
    let app = app(cx);
    let id = super::drafts_journey::first_side_chat(&app, cx);
    super::drafts_journey::open(&app, &id, cx);
    let live = app.read_with(cx, |app, _| app.live.clone());
    live.update(cx, |live, cx| {
        live.sending = Some(Sending {
            send_id: "synthetic-send".into(),
            text: "keep this".into(),
            outcome: Outcome::Uncertain {
                command_id: "synthetic-command".into(),
                method: minicode_app_client::rules::follow_up::FollowUpMethod::Send,
            },
        });
        cx.notify();
    });
    frame(cx);
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Open draft to confirm");
    assert!(app.read_with(cx, |app, _| app.sides.active().is_none()));
    live.update(cx, |live, cx| {
        live.sending = None;
        live.requests.insert(
            crate::live::ARCHIVE.into(),
            RequestOutcome::Uncertain {
                command_id: "synthetic-retry".into(),
                method: RequestMethod::Archive,
            },
        );
        cx.notify();
    });
    frame(cx);
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Retry action");
    assert!(!live.read_with(cx, |live, _| matches!(
        live.requests.get(crate::live::ARCHIVE),
        Some(RequestOutcome::Uncertain { .. })
    )));
}

#[gpui::test]
fn control_audit_a_side_stop_keeps_the_active_snapshot_that_precedes_its_session(
    cx: &mut TestAppContext,
) {
    let (cx, (server, _data)) =
        crate::accessibility::staged_window("minibot-home", cx).expect("home");
    let runtime = minicode_connection::runtime().expect("runtime");
    let control = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    control.send(serde_json::json!({"action":"hold","topic":"agents.active"}));
    control.send(serde_json::json!({
        "action":"hold", "topic":"session", "match":{"sessionId":"agent-token-fixer"}
    }));
    let app = app(cx);
    let (live, stops) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.open_session("agent-token-fixer".into(), window, cx);
            let chat = &app.chats["agent-token-fixer"];
            (chat.live.clone(), chat.stops.clone().expect("child Stop"))
        })
    });
    stops.update(cx, |stops, _| {
        stops.active(Vec::new());
        stops.agents(Vec::new());
        stops.projects(Vec::new());
    });
    live.update(cx, |live, cx| {
        live.home = Some(
            serde_json::from_value(serde_json::json!({
                "projectId":"synthetic", "app":"minibot", "revision":1,
                "createdAt":0, "updatedAt":0, "status":"idle",
                "session": {
                    "id":"agent-token-fixer", "title":"Child", "cwd":"/synthetic",
                    "harness":"claude", "model":"claude:opus", "modelSettings":{},
                    "runtimeMode":"supervised", "blocks":[], "parentSessionId":"home",
                    "backgroundTasks":["pnpm dev"]
                }
            }))
            .expect("synthetic child"),
        );
        cx.notify();
    });
    cx.run_until_parked();
    stops.read_with(cx, |stops, _| {
        assert!(stops.waiting(), "the idle child has background work");
        assert!(
            !stops.blocked(),
            "the initial Open notification must retain the active snapshot"
        );
    });
    stops.update(cx, |stops, _| {
        stops.machine(false);
        assert!(
            stops.blocked(),
            "disconnect invalidates the active snapshot"
        );
        stops.machine(true);
        assert!(stops.blocked(), "reconnecting still needs a fresh snapshot");
        stops.active(Vec::new());
        assert!(!stops.blocked(), "a fresh snapshot restores Stop");
    });
}

#[gpui::test]
fn control_audit_a_side_headers_stop_answers_the_keyboard(cx: &mut TestAppContext) {
    use futures::StreamExt;

    let (cx, _kept) = crate::accessibility::staged_window("minibot-open-child", cx).expect("child");
    let app = app(cx);
    let stops = app.read_with(cx, |app, _| {
        app.chats["agent-token-fixer"]
            .stops
            .clone()
            .expect("child Stop")
    });
    let mut changed = cx.notifications(&stops);
    cx.foreground_executor().clone().block_test(async {
        while !stops.read_with(cx, |stops, _| stops.waiting() && !stops.blocked()) {
            changed
                .next()
                .await
                .expect("the child Stop remains mounted");
        }
    });
    frame(cx);
    let focus = app.read_with(cx, |app, _| app.chats["agent-token-fixer"].focus.clone());
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&focus, cx);
    });
    crate::conversation::tests::keyboard::press_selector_by_keyboard(
        cx,
        "session:agent-token-fixer-stop",
    );
    assert!(
        cx.debug_bounds("stop-all").is_some(),
        "background work asks before stopping the child"
    );
}

#[gpui::test]
fn control_audit_a_side_chat_starts_and_confirms_a_lost_answer_from_the_keyboard(
    cx: &mut TestAppContext,
) {
    let (cx, (server, _data)) =
        crate::accessibility::staged_window("minibot-home", cx).expect("home");
    let app = app(cx);
    let (dialog, live) = app.read_with(cx, |app, _| (app.new_chat.clone(), app.live.clone()));
    let runtime = minicode_connection::runtime().expect("runtime");
    let control = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    control.send(serde_json::json!({"action":"hold","method":"sessions.create"}));
    click(cx, "rail-new-chat");
    dialog.update(cx, |dialog, cx| {
        dialog.set_text("A keyboard side chat".into(), cx)
    });
    frame(cx);
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Start side chat");
    frame(cx);
    control.drop_link();
    super::journey_app::wait_until(cx, "uncertain start", |cx| {
        cx.debug_bounds("new-side-chat-retry").is_some()
    });
    control.send(serde_json::json!({"action":"release","method":"sessions.create"}));
    control.release_link();
    super::journey_app::wait_until(cx, "reconnected", |cx| {
        live.read_with(cx, |live, _| {
            matches!(live.status, crate::live::Status::Open { .. })
        })
    });
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Retry");
    super::journey_app::wait_until(cx, "created side chat", |cx| {
        !dialog.read_with(cx, |dialog, _| dialog.is_open())
    });
    assert!(app.read_with(cx, |app, _| app.sides.active().is_some()));
}

#[gpui::test]
fn control_audit_native_question_options_continue_and_skip_answer_the_keyboard(
    cx: &mut TestAppContext,
) {
    let (cx, _kept) = crate::accessibility::staged_window("minibot-subagents-many-panel", cx)
        .expect("native question");
    let app = app(cx);
    let (live, panel) = app.read_with(cx, |app, _| (app.live.clone(), app.subagents.clone()));
    let (key, agent_id) = live.update(cx, |live, cx| {
        let home = live.home.as_mut().expect("home");
        let agent = home
            .session
            .native_agents
            .iter_mut()
            .find(|agent| {
                agent
                    .interactions
                    .iter()
                    .any(|request| !request.questions.is_empty())
            })
            .expect("question agent");
        let request = agent
            .interactions
            .iter_mut()
            .find(|request| !request.questions.is_empty())
            .expect("question");
        request.questions[0].multi_select = true;
        let mut next = request.questions[0].clone();
        next.id = "next".into();
        next.prompt = "Another check?".into();
        request.questions.push(next);
        let key = format!("native:{}:{}", agent.id, request.request_id.0);
        cx.notify();
        (key, agent.id.clone())
    });
    frame(cx);
    let id = panel.read_with(cx, |panel, cx| {
        panel
            .panel(cx)
            .expect("panel")
            .builtin
            .into_iter()
            .find(|row| row.title.contains("game-tools"))
            .expect("question row")
            .id
    });
    click(cx, &format!("subagent-{id}"));
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Count both");
    assert_eq!(
        panel.read_with(cx, |panel, _| panel
            .question_state(&key)
            .expect("answers")
            .answers["q"]
            .clone()),
        ["o1"]
    );
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Continue");
    assert_eq!(
        panel.read_with(cx, |panel, _| panel
            .question_state(&key)
            .expect("page")
            .step),
        1
    );
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Skip");
    super::journey_app::wait_until(cx, "question answered", |cx| {
        live.read_with(cx, |live, _| {
            live.home
                .as_ref()
                .expect("home")
                .session
                .native_agents
                .iter()
                .filter(|agent| agent.id == agent_id)
                .all(|agent| agent.interactions.is_empty())
        })
    });
}

#[gpui::test]
fn control_audit_native_stop_and_its_uncertain_retry_answer_the_keyboard(cx: &mut TestAppContext) {
    let (cx, (server, _data)) =
        crate::accessibility::staged_window("minibot-subagents-panel", cx).expect("subagents");
    let app = app(cx);
    let (panel, live) = app.read_with(cx, |app, _| (app.subagents.clone(), app.live.clone()));
    let id = panel.read_with(cx, |panel, cx| {
        panel
            .panel(cx)
            .expect("panel")
            .builtin
            .into_iter()
            .find(|row| row.title.contains("upstream"))
            .expect("working helper")
            .id
    });
    click(cx, &format!("subagent-{id}"));
    let runtime = minicode_connection::runtime().expect("runtime");
    let control = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    control.send(serde_json::json!({"action":"hold","method":"sessions.nativeAgents.stop"}));
    crate::conversation::tests::keyboard::press_selector_by_keyboard(cx, "subagent-stop");
    frame(cx);
    control.drop_link();
    super::journey_app::wait_until(cx, "uncertain native Stop", |cx| {
        cx.debug_bounds("subagent-stop-retry").is_some()
    });
    control.send(serde_json::json!({"action":"release","method":"sessions.nativeAgents.stop"}));
    control.release_link();
    super::journey_app::wait_until(cx, "reconnected", |cx| {
        live.read_with(cx, |live, _| {
            matches!(live.status, crate::live::Status::Open { .. })
        })
    });
    crate::conversation::tests::keyboard::press_by_keyboard(cx, "Retry action");
    super::journey_app::wait_until(cx, "helper stopped", |cx| {
        cx.debug_bounds("subagent-stop").is_none()
            && cx.debug_bounds("subagent-stop-retry").is_none()
    });
}
