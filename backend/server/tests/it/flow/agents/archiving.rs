use super::*;

fn attach(flow: &Flow, parent: &str, child: &str) {
    let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute(
        "INSERT INTO agent_creations (session_id, creator_id, creator_harness, parent_id, kind, \
         depth, may_orchestrate, reports_at_creation) \
         VALUES (?2, ?1, 'claude', ?1, 'attached', 1, 1, 1)",
        [parent, child],
    )
    .unwrap();
}

async fn watching_until(
    client: &TestClient,
    watcher: &str,
    done: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let mut topic = client
        .subscribe::<AgentsWatching>(AgentsWatchingParams {
            session_id: watcher.to_owned(),
            app: None,
        })
        .await
        .unwrap();
    loop {
        let list = match topic.next().await {
            Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
            other => panic!("expected the list, got {other:?}"),
        };
        let ids: Vec<String> = list
            .sessions
            .into_iter()
            .map(|entry| entry.session_id)
            .collect();
        if done(&ids) {
            return ids;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_cannot_archive_over_a_message_the_user_is_sending() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (_, env) = held_turn(&flow, &client, &project, "create-1", "operator", 1).await;
    let root = create(&client, "create-root", &project).await;
    let below = create(&client, "create-below", &project).await;
    attach(&flow, &root, &below);
    let params = json!({ "sessionId": below, "text": "Wait", "undoMs": 10_000 });
    command::<SessionsSend>(&client, "held", params)
        .await
        .unwrap();

    for id in [&root, &below] {
        let input = json!({ "sessionId": id });
        let (refused, ok) = cli(&flow, &env, "sessions.archive", input, None).await;
        assert!(!ok, "{refused}");
        assert_eq!(refused["code"], "blocked", "{refused}");
        assert_eq!(refused["data"]["reason"], "user_message_held", "{refused}");
        assert!(!summary(&client, &project, &root).await.archived);
        let row = summary(&client, &project, &below).await;
        assert!(!row.archived && row.sending, "{row:?}");
    }
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_is_refused_archiving_a_running_child_and_archives_a_settled_one() {
    let fake = Fake::claude(&["agents/operator.jsonl", "agents/operator-second.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", &HELD_TURNS.join(","))]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (parent, env) = held_turn(&flow, &client, &project, "create-1", "orchestrate", 1).await;
    let (running, _) = held_turn(&flow, &client, &project, "create-2", "off", 2).await;
    attach(&flow, &parent, &running);
    let settled = create(&client, "create-settled", &project).await;
    attach(&flow, &parent, &settled);
    let input = json!({ "sessionId": running });
    let (refused, ok) = cli(&flow, &env, "sessions.archive", input, Some("a1")).await;
    assert!(!ok, "{refused}");
    assert_eq!(refused["data"]["reason"], "session_working", "{refused}");
    let input = json!({ "sessionId": settled });
    let (archived, ok) = cli(&flow, &env, "sessions.archive", input, Some("a2")).await;
    assert!(ok, "{archived}");

    let (list, ok) = cli(&flow, &env, "sessions.list", json!({}), None).await;
    assert!(ok, "{list}");
    assert_eq!(listed(&list), vec![running.clone()], "{list}");
    assert_eq!(list["result"]["archivedOmitted"], 1, "{list}");
    for point in HELD_TURNS {
        release(&flow, point);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parent_archives_and_unarchives_its_child() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (parent, env) = held_turn(&flow, &client, &project, "create-1", "orchestrate", 1).await;
    let other = create(&client, "create-other", &project).await;
    let child = create(&client, "create-child", &project).await;
    attach(&flow, &parent, &child);
    let input = json!({ "sessionId": child });
    let (archived, ok) = cli(&flow, &env, "sessions.archive", input.clone(), Some("a1")).await;
    assert!(ok, "{archived}");
    assert_eq!(
        archived["result"],
        json!({ "sessionId": child, "archived": true, "affected": 0 })
    );
    let row = summary(&client, &project, &child).await;
    let by = row.archived_by.as_ref().expect("who archived");
    assert_eq!(by.kind, minicode_protocol::sessions::ActorKind::Agent);
    assert_eq!(by.session_id.as_deref(), Some(parent.as_str()));
    let ids = watching_until(&client, &parent, |ids| !ids.contains(&child)).await;
    assert_eq!(ids, Vec::<String>::new());

    let (unarchived, ok) = cli(&flow, &env, "sessions.unarchive", input.clone(), Some("u1")).await;
    assert!(ok, "{unarchived}");
    assert_eq!(unarchived["result"]["archived"], false);
    let (replayed, ok) = cli(&flow, &env, "sessions.archive", input.clone(), Some("a1")).await;
    assert!(ok, "{replayed}");
    assert_eq!(replayed["result"], archived["result"]);
    let row = summary(&client, &project, &child).await;
    assert!(!row.archived, "a replay ran again: {row:?}");
    assert_eq!(row.archived_by, None);
    watching_until(&client, &parent, |ids| ids.contains(&child)).await;

    let (_, ok) = cli(&flow, &env, "sessions.archive", input.clone(), Some("a2")).await;
    assert!(ok);
    let (hidden, ok) = cli(&flow, &env, "sessions.list", json!({}), None).await;
    assert!(ok, "{hidden}");
    assert_eq!(listed(&hidden), Vec::<String>::new());
    assert_eq!(hidden["result"]["archivedOmitted"], 1);
    let (shown, ok) = cli(
        &flow,
        &env,
        "sessions.list",
        json!({ "archived": true }),
        None,
    )
    .await;
    assert!(ok, "{shown}");
    assert_eq!(listed(&shown), std::slice::from_ref(&child));
    assert_eq!(shown["result"]["archivedOmitted"], 0);

    let (refused, ok) = cli(
        &flow,
        &env,
        "sessions.archive",
        json!({ "sessionId": other }),
        None,
    )
    .await;
    assert!(!ok, "{refused}");
    assert_eq!(refused["code"], "forbidden", "{refused}");
    assert_eq!(refused["data"]["reason"], "not_your_child", "{refused}");
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_operator_archives_any_session_and_stops_a_tree() {
    let fake = Fake::claude(&["agents/operator.jsonl", "agents/operator-second.jsonl"]);
    let points = HELD_TURNS.join(",");
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", &points)]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (operator, env) = held_turn(&flow, &client, &project, "create-1", "operator", 1).await;
    let root = create(&client, "create-root", &project).await;
    let (below, _) = held_turn(&flow, &client, &project, "create-2", "orchestrate", 2).await;
    attach(&flow, &root, &below);

    let (refused, ok) = cli(
        &flow,
        &env,
        "sessions.archive",
        json!({ "sessionId": root }),
        None,
    )
    .await;
    assert!(!ok, "{refused}");
    assert_eq!(refused["data"]["reason"], "session_working", "{refused}");
    assert!(!summary(&client, &project, &root).await.archived);

    let (alone, ok) = cli(
        &flow,
        &env,
        "sessions.stop",
        json!({ "sessionId": root }),
        None,
    )
    .await;
    assert!(ok, "{alone}");
    assert_eq!(alone["result"]["alreadyStopped"], true, "{alone}");
    let running = summary(&client, &project, &below).await;
    assert_eq!(
        running.status,
        SessionStatus::Running,
        "a plain stop cascaded"
    );

    let (stopped, ok) = cli(
        &flow,
        &env,
        "sessions.stop",
        json!({ "sessionId": root, "agents": true }),
        None,
    )
    .await;
    assert!(ok, "{stopped}");
    assert_eq!(
        stopped["result"],
        json!({ "sessionId": root, "stopped": true })
    );
    let turn = summary(&client, &project, &below)
        .await
        .latest_turn
        .unwrap();
    let by = turn.stopped_by.expect("who stopped the turn below");
    assert_eq!(by.session_id.as_deref(), Some(operator.as_str()));
    release(&flow, HELD_TURNS[1]);
    let mut follower = Follower::new(&client, &below).await;
    follower
        .until("the stopped turn below ended", |value| {
            value.status != SessionStatus::Running
        })
        .await;

    let (archived, ok) = cli(
        &flow,
        &env,
        "sessions.archive",
        json!({ "sessionId": root }),
        None,
    )
    .await;
    assert!(ok, "{archived}");
    assert_eq!(archived["result"]["affected"], 1, "{archived}");
    let by = summary(&client, &project, &below)
        .await
        .archived_by
        .unwrap();
    assert_eq!(by.session_id.as_deref(), Some(operator.as_str()));
    let (back, ok) = cli(
        &flow,
        &env,
        "sessions.unarchive",
        json!({ "sessionId": root }),
        None,
    )
    .await;
    assert!(ok, "{back}");
    assert!(!summary(&client, &project, &below).await.archived);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn sessions_list_pages_settled_sessions_and_never_hides_live_work() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (operator, env) = held_turn(&flow, &client, &project, "create-1", "operator", 1).await;
    let mut settled = Vec::new();
    for n in 0..25 {
        settled.push(create(&client, &format!("settled-{n}"), &project).await);
    }
    let mut archived = Vec::new();
    for n in 0..3 {
        let id = create(&client, &format!("archived-{n}"), &project).await;
        let params = json!({ "projectId": project.id, "sessionId": id, "archived": true });
        command::<SessionsUpdate>(&client, &format!("archive-{n}"), params)
            .await
            .unwrap();
        archived.push(id);
    }
    let later_dir = flow.daemon.sandbox().root().join("later");
    std::fs::create_dir(&later_dir).unwrap();
    let later = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            cwd: later_dir.to_string_lossy().into_owned(),
            app: None,
        })
        .await
        .unwrap();
    let live = create(&client, "create-live", &later).await;
    let params = json!({ "sessionId": live, "text": "Wait", "undoMs": 10_000 });
    command::<SessionsSend>(&client, "live-send", params)
        .await
        .unwrap();

    let (first, ok) = cli(&flow, &env, "sessions.list", json!({}), None).await;
    assert!(ok, "{first}");
    let page = listed(&first);
    assert_eq!(page.len(), 22, "{first}");
    assert!(page.contains(&operator) && page.contains(&live), "{first}");
    assert_eq!(first["result"]["archivedOmitted"], 3);
    assert!(archived.iter().all(|id| !page.contains(id)));
    let next = first["result"]["nextBefore"].as_str().unwrap();

    let (second, ok) = cli(
        &flow,
        &env,
        "sessions.list",
        json!({ "before": next }),
        None,
    )
    .await;
    assert!(ok, "{second}");
    let rest = listed(&second);
    assert_eq!(rest.len(), 5, "{second}");
    assert!(second["result"].get("nextBefore").is_none(), "{second}");
    let mut seen: Vec<&String> = page
        .iter()
        .filter(|id| **id != operator && **id != live)
        .chain(rest.iter())
        .collect();
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), settled.len());
    assert!(settled.iter().all(|id| seen.contains(&id)));

    let (all, ok) = cli(
        &flow,
        &env,
        "sessions.list",
        json!({ "archived": true, "limit": 100 }),
        None,
    )
    .await;
    assert!(ok, "{all}");
    assert!(archived.iter().all(|id| listed(&all).contains(id)));
    assert_eq!(all["result"]["archivedOmitted"], 0);

    let (over, ok) = cli(&flow, &env, "sessions.list", json!({ "limit": 101 }), None).await;
    assert!(!ok, "{over}");
    assert!(
        over["error"]
            .as_str()
            .unwrap()
            .ends_with("sessions_list_limit=100, asked for 101"),
        "{over}"
    );
    let (garbage, ok) = cli(
        &flow,
        &env,
        "sessions.list",
        json!({ "before": "garbage" }),
        None,
    )
    .await;
    assert!(!ok, "{garbage}");
    assert_eq!(garbage["code"], "invalid_input", "{garbage}");

    let cwd = later_dir.to_string_lossy();
    let (only, ok) = cli(
        &flow,
        &env,
        "sessions.list",
        json!({ "projectCwd": cwd }),
        None,
    )
    .await;
    assert!(ok, "{only}");
    assert_eq!(listed(&only), std::slice::from_ref(&live));
    release(&flow, HELD_TURNS[0]);
}
