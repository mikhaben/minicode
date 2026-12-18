use super::*;

const CHECKED: &str = "agents.automations.checked";

fn checked_file(flow: &Flow, kind: &str) -> std::path::PathBuf {
    flow.daemon
        .sandbox()
        .root()
        .join("pause")
        .join(format!("{CHECKED}.{kind}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn ac4_cl14_saves_an_agent_may_not_make_are_refused() {
    let fake = Fake::claude(&[
        "agents/operator.jsonl",
        "agents/operator-second.jsonl",
        "automations/any-turn-held.jsonl",
    ])
    .with_catalog("claude/22-catalog.jsonl");
    let points = format!("{},automations.run_turn", HELD_TURNS.join(","));
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", &points)]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let (session, env) = held_turn(&flow, &client, &project, "create-code", "orchestrate", 1).await;
    let (other, operator) =
        held_turn(&flow, &client, &project, "create-operator", "operator", 2).await;
    let save = "automations.save";

    let wide = with(daily("Wide"), json!({ "runtimeMode": "full-access" }));
    let reply = cli_refused(&flow, &env, save, wide.clone(), Some("wide"), "forbidden").await;
    assert_eq!(
        reply["data"]["reason"], "automation_wider_access",
        "{reply}"
    );
    let message = reply["error"].as_str().unwrap();
    assert!(
        message.contains("supervised") && message.contains("full-access"),
        "{reply}"
    );
    let same = with(daily("Same"), json!({ "runtimeMode": "supervised" }));
    let same = cli_ok(&flow, &env, save, same, Some("same")).await;
    assert_eq!(same["runtimeMode"], "supervised");
    let saved = cli_ok(&flow, &operator, save, wide, Some("operator-wide")).await;
    assert_eq!(saved["runtimeMode"], "full-access", "{saved}");

    for (field, value) in [
        ("projectCwd", json!(project.cwd)),
        ("worktreeCwd", json!("/tmp/x")),
        ("reuseSession", json!(true)),
        ("title", json!("T")),
        ("mascot", json!("cat")),
    ] {
        let input = with(daily("Targeted"), json!({ "target": "self", field: value }));
        let request = format!("targeted-{field}");
        let reply = cli_refused(&flow, &env, save, input, Some(&request), "invalid_input").await;
        assert!(reply["error"].as_str().unwrap().contains(field), "{reply}");
    }
    let targeted = with(daily("Targeted"), json!({ "target": "self" }));
    let targeted = cli_ok(&flow, &env, save, targeted, Some("targeted")).await;
    assert_eq!(targeted["cwd"], json!(project.cwd), "{targeted}");
    let moved = json!({ "id": targeted["id"], "target": "new" });
    let moved = cli_ok(&flow, &env, save, moved, Some("to-new")).await;
    assert_eq!(moved.get("targetSessionId"), None, "{moved}");

    let isolated = with(
        daily("Isolated"),
        json!({ "title": "Morning", "reuseSession": true }),
    );
    let isolated = cli_ok(&flow, &env, save, isolated, Some("isolated")).await;
    assert_eq!(isolated["title"], json!("Morning"), "{isolated}");
    let retarget = json!({ "id": isolated["id"], "target": "self" });
    let retargeted = cli_ok(&flow, &env, save, retarget, Some("retarget")).await;
    assert_eq!(retargeted.get("title"), None, "{retargeted}");
    assert_eq!(retargeted["reuseSession"], json!(false), "{retargeted}");

    let both = with(
        daily("Both"),
        json!({ "time": "08:00", "triggers": [
        { "kind": "time", "scheduleKind": "daily", "time": "09:00" }] }),
    );
    cli_refused(&flow, &env, save, both, Some("both"), "invalid_input").await;
    let triggers = json!({ "name": "Two", "prompt": "Check", "triggers": [
        { "kind": "time", "scheduleKind": "daily", "time": "09:00" },
        { "kind": "time", "scheduleKind": "hourly", "minute": 15 } ] });
    let two = cli_ok(&flow, &env, save, triggers, Some("two")).await;
    assert_eq!(two["triggers"].as_array().unwrap().len(), 2, "{two}");
    assert_eq!(two["scheduleKind"], "daily", "{two}");
    let renamed = json!({ "id": two["id"], "name": "Still two" });
    let renamed = cli_ok(&flow, &env, save, renamed, Some("rename-two")).await;
    assert_eq!(renamed["triggers"], two["triggers"], "{renamed}");
    cli_refused(
        &flow,
        &env,
        save,
        json!({ "name": "N" }),
        Some("short"),
        "invalid_input",
    )
    .await;

    let unknown = with(daily("Bad"), json!({ "model": "nonsense" }));
    cli_refused(
        &flow,
        &env,
        save,
        unknown,
        Some("bad-model"),
        "invalid_input",
    )
    .await;
    let setting = with(
        daily("Bad"),
        json!({ "modelSettings": { "effort": "nonsense" } }),
    );
    cli_refused(
        &flow,
        &env,
        save,
        setting,
        Some("bad-setting"),
        "invalid_input",
    )
    .await;
    let effort = with(
        daily("Good"),
        json!({ "model": "claude:opus", "effort": "high" }),
    );
    let good = cli_ok(&flow, &env, save, effort, Some("good")).await;
    assert_eq!(good["model"], "claude:opus");
    assert_eq!(good["modelSettings"]["effort"], "high", "{good}");

    let remote = with(
        daily("Far"),
        json!({ "projectCwd": "remote://env-box/home/me/app" }),
    );
    cli_refused(&flow, &env, save, remote, Some("far"), "unsupported").await;
    let far: Value = {
        let mut definition = saved.clone();
        definition["id"] = json!("far-away");
        definition["cwd"] = json!("remote://env-box/home/me/app");
        client
            .request(RawRequest {
                method: AutomationsUpsert::NAME.to_owned(),
                params: json!({ "automation": definition }),
                command_id: None,
                env: None,
            })
            .await
            .unwrap()
    };
    let touch = json!({ "id": far["id"], "enabled": false });
    cli_refused(
        &flow,
        &operator,
        save,
        touch,
        Some("far-save"),
        "unsupported",
    )
    .await;
    let run = json!({ "id": far["id"] });
    cli_refused(
        &flow,
        &operator,
        "automations.run",
        run,
        Some("far-run"),
        "unsupported",
    )
    .await;

    let foreign = with(daily("Foreign"), json!({ "target": other }));
    let reply = cli_refused(&flow, &env, save, foreign, Some("foreign"), "forbidden").await;
    assert_eq!(reply["data"]["reason"], "not_your_child", "{reply}");
    let operated = with(daily("Operated"), json!({ "target": session }));
    let operated = cli_ok(&flow, &operator, save, operated, Some("operated")).await;
    assert_eq!(operated["targetSessionId"], json!(session), "{operated}");
    let start = json!({ "prompt": "Check the files" });
    let child = cli_ok(&flow, &env, "sessions.start", start, Some("child")).await;
    let child = child["sessionId"].as_str().unwrap().to_owned();
    let into_child = with(daily("Into child"), json!({ "target": child }));
    let into_child = cli_ok(&flow, &env, save, into_child, Some("into-child")).await;
    assert_eq!(into_child["targetSessionId"], json!(child), "{into_child}");
    assert_eq!(
        into_child["creatorSessionId"],
        json!(session),
        "{into_child}"
    );
    for point in HELD_TURNS.iter().copied().chain(["automations.run_turn"]) {
        release(&flow, point);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn effort_goes_under_the_setting_the_chosen_model_has() {
    let claude =
        Fake::claude(&["agents/operator-full.jsonl"]).with_catalog("claude/22-catalog.jsonl");
    let pi = Fake::new("pi", &["automations/pi-turn.jsonl"]).with_catalog("pi/catalog.jsonl");
    let mut options = Fake::options_all(&[&claude, &pi]);
    options
        .env
        .push(("MINICODE_TEST_PAUSE".to_owned(), HELD_TURNS[0].to_owned()));
    let daemon = crate::support::daemon::Daemon::start(options);
    let project_dir = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project_dir).unwrap();
    let flow = Flow {
        daemon,
        fake: claude,
        project_dir,
    };
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let (_, env) =
        super::super::held_full_turn(&flow, &client, &project, "create-code", "orchestrate", 1)
            .await;
    let input = with(
        daily("On Pi"),
        json!({ "harness": "pi", "model": "pi:openai/gpt-5", "effort": "high" }),
    );
    let saved = cli_ok(&flow, &env, "automations.save", input, Some("on-pi")).await;
    let settings = saved["modelSettings"].as_object().unwrap();
    assert!(!settings.contains_key("effort"), "{saved}");
    let key = settings
        .iter()
        .find(|(_, value)| **value == json!("high"))
        .map(|(key, _)| key.clone())
        .unwrap_or_else(|| panic!("{saved}"));
    let run = cli_ok(
        &flow,
        &env,
        "automations.run",
        json!({ "id": saved["id"] }),
        Some("run"),
    )
    .await;
    let session = run["sessionId"].as_str().unwrap().to_owned();
    let value = Follower::new(&client, &session).await.value;
    assert_eq!(value.session.harness.as_str(), "pi");
    assert_eq!(value.session.model, "pi:openai/gpt-5");
    assert_eq!(
        value.session.model_settings.get(&key).map(String::as_str),
        Some("high")
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_an_automation_started_may_not_schedule() {
    let fake = Fake::claude(&["automations/any-turn-held.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", "automations.run_turn")]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    save_routine(&client, "nightly", "Nightly", &project.cwd, None).await;
    let run = command::<AutomationsRunNow>(&client, "run-1", json!({ "id": "nightly" }))
        .await
        .unwrap();
    reached(&flow, "automations.run_turn");
    assert!(run.session_id.is_some());
    let env = flow.fake.starts()[0].env.clone();
    let reply = cli_refused(
        &flow,
        &env,
        "automations.save",
        daily("Again"),
        Some("again"),
        "forbidden",
    )
    .await;
    assert_eq!(
        reply["data"]["reason"], "automation_run_may_not_schedule",
        "{reply}"
    );
    let listed = cli_ok(&flow, &env, "automations.list", json!({}), None).await;
    assert_eq!(listed["automations"], json!([]), "{listed}");
    release(&flow, "automations.run_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_never_acts_on_its_automation_made_again_after_its_check() {
    let fake = Fake::claude(&["agents/operator-full.jsonl"]);
    let points = format!("{},{CHECKED}", HELD_TURNS[0]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", &points)]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let (session, env) =
        super::super::held_full_turn(&flow, &client, &project, "create-code", "orchestrate", 1)
            .await;

    for (action, id, input) in [
        (
            "automations.delete",
            "again-delete",
            json!({ "id": "again-delete" }),
        ),
        ("automations.run", "again-run", json!({ "id": "again-run" })),
        (
            "automations.save",
            "again-save",
            json!({ "id": "again-save", "name": "Mine again" }),
        ),
    ] {
        let mine = client
            .request(RawRequest {
                method: AutomationsUpsert::NAME.to_owned(),
                params: json!({ "automation": with(
                    routine_definition(id, "Mine", &project.cwd, None),
                    json!({ "creatorSessionId": session }),
                ) }),
                command_id: None,
                env: None,
            })
            .await
            .unwrap();
        assert_eq!(mine["creatorSessionId"], json!(session));
        let acting = cli(&flow, &env, action, input, Some(id));
        let meanwhile = async {
            wait_for(&checked_file(&flow, "reached"), true).await;
            client
                .call::<AutomationsDelete>(AutomationIdParams {
                    app: None,
                    id: id.to_owned(),
                })
                .await
                .unwrap();
            save_routine(&client, id, "Theirs", &project.cwd, None).await;
            std::fs::write(checked_file(&flow, "release"), b"").unwrap();
            wait_for(&checked_file(&flow, "release"), false).await;
        };
        let ((reply, ok), ()) = tokio::join!(acting, meanwhile);
        assert!(!ok, "{action}: {reply}");
        assert_eq!(reply["code"], "not_found", "{action}: {reply}");

        let mut topic = client
            .subscribe::<AutomationsTopic>(AutomationsTopicParams::default())
            .await
            .unwrap();
        let Step::Snapshot { data, .. } = topic.next().await else {
            panic!("expected the automations snapshot");
        };
        let kept = data
            .iter()
            .find(|automation| automation.definition.id == id)
            .unwrap_or_else(|| panic!("{action}: {data:?}"));
        assert_eq!(kept.definition.name, "Theirs", "{action}");
        assert_eq!(kept.definition.creator_session_id, None, "{action}");
        let runs = client
            .call::<AutomationsRunsList>(AutomationIdParams {
                app: None,
                id: id.to_owned(),
            })
            .await
            .unwrap();
        assert_eq!(runs, [], "{action}");
    }
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_never_acts_on_an_automation_moved_after_its_check() {
    let fake = Fake::claude(&["agents/operator-full.jsonl"]);
    let points = format!("{},{CHECKED}", HELD_TURNS[0]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", &points)]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let project = flow.open_project(&bot).await;
    let (session, env) =
        super::super::held_full_turn(&flow, &bot, &project, "create-bot", "orchestrate", 1).await;
    let other = create(&bot, "create-other", &project).await;

    for (action, id, input) in [
        (
            "automations.delete",
            "moved-delete",
            json!({ "id": "moved-delete" }),
        ),
        ("automations.run", "moved-run", json!({ "id": "moved-run" })),
        (
            "automations.save",
            "moved-save",
            json!({ "id": "moved-save", "name": "Mine again", "prompt": "Mine",
                "scheduleKind": "daily" }),
        ),
    ] {
        save_routine(&bot, id, "Mine", &project.cwd, Some(&session)).await;
        let acting = cli(&flow, &env, action, input, Some(id));
        let meanwhile = async {
            wait_for(&checked_file(&flow, "reached"), true).await;
            if action == "automations.save" {
                bot.call::<AutomationsDelete>(AutomationIdParams {
                    app: None,
                    id: id.to_owned(),
                })
                .await
                .unwrap();
            }
            save_routine(&bot, id, "Theirs", &project.cwd, Some(&other)).await;
            std::fs::write(checked_file(&flow, "release"), b"").unwrap();
            wait_for(&checked_file(&flow, "release"), false).await;
        };
        let ((reply, ok), ()) = tokio::join!(acting, meanwhile);
        assert!(!ok, "{action}: {reply}");
        assert_eq!(reply["code"], "not_found", "{action}: {reply}");

        let mut topic = bot
            .subscribe::<AutomationsTopic>(AutomationsTopicParams::default())
            .await
            .unwrap();
        let Step::Snapshot { data, .. } = topic.next().await else {
            panic!("expected the automations snapshot");
        };
        let kept = data
            .iter()
            .find(|automation| automation.definition.id == id)
            .unwrap_or_else(|| panic!("{action}: {data:?}"));
        assert_eq!(kept.definition.name, "Theirs", "{action}");
        assert_eq!(
            kept.definition.target_session_id.as_deref(),
            Some(other.as_str()),
            "{action}"
        );
        let runs = bot
            .call::<AutomationsRunsList>(AutomationIdParams {
                app: None,
                id: id.to_owned(),
            })
            .await
            .unwrap();
        assert_eq!(runs, [], "{action}");
    }
    release(&flow, HELD_TURNS[0]);
}

const BEFORE_PREPARE: &str = "automations.launch.before_prepare";

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_run_never_launches_into_a_session_retargeted_after_admission() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let points = format!("{},{BEFORE_PREPARE}", HELD_TURNS[0]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", &points)]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let project = flow.open_project(&bot).await;
    let (session, env) = held_turn(&flow, &bot, &project, "create-bot", "orchestrate", 1).await;
    let other = create(&bot, "create-other", &project).await;
    save_routine(&bot, "moved-launch", "Mine", &project.cwd, Some(&session)).await;

    let running = cli(
        &flow,
        &env,
        "automations.run",
        json!({ "id": "moved-launch" }),
        Some("run-launch"),
    );
    let meanwhile = async {
        let pause = flow.daemon.sandbox().root().join("pause");
        wait_for(&pause.join(format!("{BEFORE_PREPARE}.reached")), true).await;
        save_routine(&bot, "moved-launch", "Theirs", &project.cwd, Some(&other)).await;
        std::fs::write(pause.join(format!("{BEFORE_PREPARE}.release")), b"").unwrap();
    };
    let ((reply, ok), ()) = tokio::join!(running, meanwhile);
    assert!(!ok, "{reply}");
    assert_eq!(reply["code"], "not_found", "{reply}");

    let runs = bot
        .call::<AutomationsRunsList>(AutomationIdParams {
            app: None,
            id: "moved-launch".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].status, AutomationRunStatus::Failed, "{runs:?}");
    for id in [&session, &other] {
        let follower = Follower::new(&bot, id).await;
        assert_eq!(follower.value.session.queued_messages, [], "{id}");
        assert!(
            !follower.value.session.blocks.iter().any(|block| matches!(
                &**block,
                Block::User(UserBlock { text, .. }) if text.contains("Check the news")
            )),
            "{id}"
        );
    }
    release(&flow, HELD_TURNS[0]);
}
