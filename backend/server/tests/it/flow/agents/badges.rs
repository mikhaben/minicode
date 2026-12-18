use super::*;

const OPERATOR_CONVERSATION: &str = "33333333-3333-4333-8333-333333333333";

async fn badge_turn(
    mode: &str,
) -> (
    Flow,
    TestClient,
    minicode_protocol::sessions::HostProject,
    String,
    BTreeMap<String, String>,
) {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (session, env) = held_turn(&flow, &client, &project, "create-badged", mode, 1).await;
    (flow, client, project, session, env)
}

fn badges(value: &HostSession) -> Option<&BTreeMap<String, AttrValue>> {
    value.attributes.get("module:plugins")
}

#[tokio::test(flavor = "multi_thread")]
async fn badge_set_reaches_the_session_snapshot() {
    let (flow, client, project, session, env) = badge_turn("orchestrate").await;
    let other = create(&client, "create-other", &project).await;
    let (reply, ok) = cli_args(
        &flow,
        &env,
        &["badge", "set", "--key", "role", "--text", " captain "],
    )
    .await;
    assert!(ok, "{reply}");
    assert_eq!(reply["result"], json!({ "key": "role", "text": "captain" }));
    let value = snapshot(&client, &session).await;
    assert_eq!(
        badges(&value),
        Some(&BTreeMap::from([("role".to_owned(), shown("captain"))])),
        "{:?}",
        value.attributes
    );
    let listed = summary(&client, &project, &session).await;
    assert_eq!(
        listed.attributes["module:plugins"]["role"],
        shown("captain")
    );
    assert_eq!(badges(&snapshot(&client, &other).await), None);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn badge_clear_removes_the_key_and_empty_namespace() {
    let (flow, client, _project, session, env) = badge_turn("orchestrate").await;
    for (key, text) in [("role", "captain"), ("lane", "backend")] {
        cli_ok(
            &flow,
            &env,
            "badge.set",
            json!({ "key": key, "text": text }),
            None,
        )
        .await;
    }
    let (reply, ok) = cli_args(&flow, &env, &["badge", "clear", "--key", "role"]).await;
    assert!(ok, "{reply}");
    assert_eq!(reply["result"], json!({ "key": "role" }));
    let value = snapshot(&client, &session).await;
    assert_eq!(
        badges(&value),
        Some(&BTreeMap::from([("lane".to_owned(), shown("backend"))]))
    );
    cli_ok(&flow, &env, "badge.clear", json!({ "key": "lane" }), None).await;
    let cleared = snapshot(&client, &session).await;
    assert!(
        !cleared.attributes.contains_key("module:plugins"),
        "{:?}",
        cleared.attributes
    );
    let result = cli_ok(&flow, &env, "badge.clear", json!({ "key": "lane" }), None).await;
    assert_eq!(result, json!({ "key": "lane" }));
    assert_eq!(snapshot(&client, &session).await.revision, cleared.revision);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn badge_refuses_text_over_the_limit() {
    let (flow, client, _project, session, env) = badge_turn("orchestrate").await;
    let long = "a".repeat(33);
    let reply = cli_refused(
        &flow,
        &env,
        "badge.set",
        json!({ "key": "role", "text": long }),
        None,
        "limit",
    )
    .await;
    assert_eq!(
        reply["data"]["limit"],
        json!({ "name": "badge_text_chars", "max": 32, "actual": 33 }),
        "{reply}"
    );
    for input in [
        json!({ "key": "role", "text": "a\nb" }),
        json!({ "key": "Role", "text": "captain" }),
        json!({ "key": "a.b", "text": "captain" }),
    ] {
        cli_refused(&flow, &env, "badge.set", input, None, "invalid_input").await;
    }
    cli_refused(
        &flow,
        &env,
        "badge.clear",
        json!({ "key": "a.b" }),
        None,
        "invalid_input",
    )
    .await;
    assert_eq!(badges(&snapshot(&client, &session).await), None);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn badge_works_for_a_session_with_agent_mode_off() {
    let (flow, client, _project, session, env) = badge_turn("off").await;
    let (refused, ok) = cli(&flow, &env, "sessions.list", json!({}), None).await;
    assert!(!ok, "{refused}");
    cli_ok(
        &flow,
        &env,
        "badge.set",
        json!({ "key": "role", "text": "solo" }),
        None,
    )
    .await;
    let value = snapshot(&client, &session).await;
    assert_eq!(badges(&value).unwrap()["role"], shown("solo"));
    cli_ok(&flow, &env, "badge.clear", json!({ "key": "role" }), None).await;
    assert_eq!(badges(&snapshot(&client, &session).await), None);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn badge_is_refused_for_a_minibot_session() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let project = flow.open_project(&bot).await;
    let (session, env) = bot_turn(&flow, &project, "operator").await;
    for (action, input) in [
        ("badge.set", json!({ "key": "role", "text": "captain" })),
        ("badge.clear", json!({ "key": "role" })),
    ] {
        let reply = cli_refused(&flow, &env, action, input, None, "forbidden").await;
        assert_eq!(reply["data"]["reason"], "minicode_app_only", "{reply}");
    }
    assert_eq!(badges(&snapshot(&bot, &session).await), None);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn badge_set_with_the_same_text_saves_nothing() {
    let (flow, client, _project, session, env) = badge_turn("orchestrate").await;
    let mut follower = Follower::new(&client, &session).await;
    follower
        .until("the held turn's init", |value| {
            value.session.provider_session_id.as_deref() == Some(OPERATOR_CONVERSATION)
        })
        .await;
    let before = snapshot(&client, &session).await.revision;
    let input = json!({ "key": "role", "text": "captain" });
    cli_ok(&flow, &env, "badge.set", input.clone(), Some("badge-1")).await;
    let set = snapshot(&client, &session).await.revision;
    cli_ok(&flow, &env, "badge.set", input, Some("badge-2")).await;
    let again = snapshot(&client, &session).await.revision;
    assert_eq!((set, again), (before + 1, before + 1));
    release(&flow, HELD_TURNS[0]);
}
