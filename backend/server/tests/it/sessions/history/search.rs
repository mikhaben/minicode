use super::*;

const PROBE: &str = "MINICODE_HISTORY_PROBE";
const CANDIDATE: &str = "sessions.search.candidate";

fn conversation(session: &str) -> (String, SearchHitKind, Option<String>, Option<String>) {
    (session.to_owned(), SearchHitKind::Conversation, None, None)
}

fn ids(summaries: &[HostSessionSummary]) -> Vec<&str> {
    summaries
        .iter()
        .map(|summary| summary.id.as_str())
        .collect()
}

fn tool(id: &str, title: &str, detail: &str) -> Block {
    Block::Tool(ToolBlock {
        id: id.to_owned(),
        call_id: None,
        title: title.to_owned(),
        kind: None,
        status: Some("completed".to_owned()),
        detail: Some(detail.to_owned()),
        preview: None,
        background: false,
        streaming: false,
        approval: None,
        agent_run: None,
    })
}

#[tokio::test]
async fn the_list_skips_blank_sessions_and_inbox_asks() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let fixture = &host.fixture;
    for (id, blocks) in [
        ("z", vec![user("u", "needle message")]),
        ("a", vec![user("u", "needle message")]),
        ("blank", Vec::new()),
        ("ask", vec![user("u", "needle message")]),
    ] {
        save(fixture, &fixture.session(id, blocks)).await;
    }
    fixture
        .sql("UPDATE sessions SET inbox_ask = 1 WHERE id = 'ask'")
        .await;
    let listed = client
        .call::<SessionsList>(SessionsListParams {
            project_id: fixture.project.id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(ids(&listed), ["a", "z"]);
    let unknown = client
        .call::<SessionsList>(SessionsListParams {
            project_id: "missing".to_owned(),
            ..Default::default()
        })
        .await;
    assert_eq!(refusal(unknown).0, ErrorCode::NotFound);
    check.assert_clean();
}

#[tokio::test]
async fn titles_then_blocks_match_with_literal_wildcards() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let fixture = &host.fixture;
    let project = fixture.project.clone();
    let blocks = vec![
        user("u", "Please needle"),
        assistant("a", "NEEDLE"),
        tool("t", "Tool", "needle detail"),
        Block::Reasoning(ReasoningBlock {
            id: "r".to_owned(),
            text: "needle hidden".to_owned(),
            streaming: false,
        }),
        Block::System(SystemBlock {
            id: "s".to_owned(),
            text: "needle hidden".to_owned(),
            notice: None,
            interjection: None,
            auth_required: false,
            start_timed_out: false,
            question_answer: None,
        }),
    ];
    save(
        fixture,
        &session_of(fixture, &project, "s", "100%_\\ NEEDLE", 100, blocks),
    )
    .await;
    let plain = vec![user("u", "nothing here")];
    save(
        fixture,
        &session_of(fixture, &project, "plain", "Plain", 90, plain),
    )
    .await;
    let nested = vec![tool("tool", "nested needle", "{\"role\":\"user\"}")];
    save(
        fixture,
        &session_of(fixture, &project, "nested", "Needle", 80, nested),
    )
    .await;

    let found = search(&client, query("needle")).await;
    assert_eq!(
        hits(&found),
        [
            conversation("s"),
            message("s", "u", "user"),
            message("s", "a", "assistant"),
            message("s", "t", "tool"),
        ]
    );
    let previews: Vec<&str> = found.hits.iter().map(|hit| hit.preview.as_str()).collect();
    assert_eq!(previews, ["", "Please needle", "NEEDLE", "needle detail"]);
    assert!(!found.truncated);
    let first = &found.hits[0];
    assert_eq!(
        (first.title.as_str(), first.cwd.as_str(), first.updated_at),
        ("100%_\\ NEEDLE", project.cwd.as_str(), 100)
    );
    for literal in ["%_\\", "%", "_"] {
        assert_eq!(
            hits(&search(&client, query(literal)).await),
            [conversation("s")],
            "{literal}"
        );
    }
    check.assert_clean();
}

#[tokio::test]
async fn search_scopes_projects_and_archives_and_ignores_a_blank_query() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let fixture = &host.fixture;
    let a = fixture.project.clone();
    let b = add_project(fixture, "b").await;
    let blocks = || vec![user("u", "needle message")];
    let mut archived = session_of(fixture, &a, "a", "Needle title", 100, blocks());
    archived.archived = true;
    save(fixture, &archived).await;
    save(
        fixture,
        &session_of(fixture, &b, "b", "Needle title", 100, blocks()),
    )
    .await;

    let scoped = |project: &HostProject, include_archived| SessionSearchParams {
        project_id: Some(project.id.clone()),
        include_archived,
        ..query("needle")
    };
    assert!(search(&client, scoped(&a, false)).await.hits.is_empty());
    assert_eq!(
        hits(&search(&client, scoped(&a, true)).await),
        [conversation("a"), message("a", "u", "user")]
    );
    let everywhere = search(&client, query("needle")).await;
    assert!(everywhere.hits.iter().all(|hit| hit.session_id == "b"));
    assert_eq!(everywhere.hits.len(), 2);
    assert_eq!(
        search(&client, query(" \n ")).await,
        SessionSearchResult::default()
    );
    let unknown = SessionSearchParams {
        project_id: Some("missing".to_owned()),
        ..query("needle")
    };
    assert_eq!(
        refusal(client.call::<SessionsSearch>(unknown).await).0,
        ErrorCode::NotFound
    );
    check.assert_clean();
}

#[tokio::test]
async fn a_huge_transcript_hides_no_older_hit() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let fixture = &host.fixture;
    let project = fixture.project.clone();
    let huge = vec![user("u", &"x".repeat(8 * 1024 * 1024))];
    save(
        fixture,
        &session_of(fixture, &project, "huge", "Needle title", 200, huge),
    )
    .await;
    let small = vec![user("u", "needle message")];
    save(
        fixture,
        &session_of(fixture, &project, "small", "Needle title", 100, small),
    )
    .await;

    let found = search(&client, query("needle")).await;
    assert_eq!(
        hits(&found),
        [
            conversation("huge"),
            conversation("small"),
            message("small", "u", "user")
        ]
    );
    assert!(!found.truncated);
    let one = search(
        &client,
        SessionSearchParams {
            limit: 1,
            ..query("needle")
        },
    )
    .await;
    assert_eq!(hits(&one), [conversation("huge")]);
    assert!(one.truncated);
    check.assert_clean();
}

#[tokio::test]
async fn search_stops_at_the_products_caps() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let fixture = &host.fixture;
    let in_project = |project: &HostProject, text: &str| SessionSearchParams {
        project_id: Some(project.id.clone()),
        ..query(text)
    };

    let titles = fixture.project.clone();
    for n in 0..41 {
        let blocks = vec![user("u", "hay")];
        let id = format!("t{n:02}");
        save(
            fixture,
            &session_of(fixture, &titles, &id, "needle", 1000 - n, blocks),
        )
        .await;
    }
    let found = search(&client, in_project(&titles, "needle")).await;
    assert_eq!(found.hits.len(), 40);
    assert!(
        found
            .hits
            .iter()
            .all(|hit| hit.kind == SearchHitKind::Conversation)
    );
    assert_eq!(found.hits[39].session_id, "t39");
    assert!(found.truncated);

    let messages = add_project(fixture, "messages").await;
    let blocks = (0..41)
        .map(|n| user(&format!("b{n:02}"), "needle"))
        .collect();
    save(
        fixture,
        &session_of(fixture, &messages, "m", "hay", 100, blocks),
    )
    .await;
    let found = search(&client, in_project(&messages, "needle")).await;
    assert_eq!(found.hits.len(), 40);
    assert_eq!(found.hits[39].block_id.as_deref(), Some("b39"));
    assert!(found.truncated);

    let candidates = add_project(fixture, "candidates").await;
    let needle = format!("{}y", "x".repeat(200));
    let decoy = format!("{}z", "x".repeat(200));
    save(
        fixture,
        &session_of(
            fixture,
            &candidates,
            "real",
            "hay",
            1,
            vec![user("u", &needle)],
        ),
    )
    .await;
    for n in 0..399 {
        let id = format!("d{n:03}");
        let blocks = vec![user("u", &decoy)];
        save(
            fixture,
            &session_of(fixture, &candidates, &id, "hay", 1000 - n, blocks),
        )
        .await;
    }
    let found = search(&client, in_project(&candidates, &needle)).await;
    assert_eq!(hits(&found), [message("real", "u", "user")]);
    assert!(!found.truncated);
    let blocks = vec![user("u", &decoy)];
    save(
        fixture,
        &session_of(fixture, &candidates, "d999", "hay", 2000, blocks),
    )
    .await;
    let found = search(&client, in_project(&candidates, &needle)).await;
    assert_eq!(hits(&found), [message("real", "u", "user")]);
    assert!(!found.truncated);

    let over = search_limit(&client, 81).await;
    let limit = over.limit.clone().unwrap();
    assert_eq!(
        (over.code, limit.name.as_str(), limit.max, limit.actual),
        (ErrorCode::LimitExceeded, "search_hits", 80, 81)
    );
    assert_eq!(search_limit(&client, 0).await.code, ErrorCode::BadRequest);
    check.assert_clean();
}

async fn search_limit(client: &Client, limit: u32) -> BackendError {
    server_error(
        client
            .call::<SessionsSearch>(SessionSearchParams {
                limit,
                ..query("needle")
            })
            .await,
    )
}

#[tokio::test]
async fn cancelling_one_search_leaves_another_intact() {
    if std::env::var_os(PROBE).is_none() {
        return pause::run_alone(
            module_path!(),
            PROBE,
            "cancelling_one_search_leaves_another_intact",
            CANDIDATE,
        );
    }
    let host = Host::start().await;
    let fixture = &host.fixture;
    let project = fixture.project.clone();
    let blocks = vec![user("u", "needle message")];
    save(
        fixture,
        &session_of(fixture, &project, "s", "Needle title", 100, blocks),
    )
    .await;
    let frames = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
    let seen = Arc::clone(&frames);
    let client = Arc::new(
        Client::connect(
            Endpoint::Socket(host.fixture.sandbox.root().join("host.sock")),
            ClientOptions {
                id: "searcher".to_owned(),
                kind: ClientKind::Desktop,
                name: "searcher".to_owned(),
                app: Some(AppId::MINICODE),
                device: None,
                version: None,
                stamp: None,
                grant: None,
                features: Vec::new(),
                observer: Some(Arc::new(move |frame| {
                    if let Observed::Received(text) = frame {
                        seen.lock()
                            .unwrap()
                            .push(serde_json::from_str(text).unwrap());
                    }
                })),
            },
        )
        .await
        .unwrap(),
    );
    let first = tokio::spawn({
        let client = Arc::clone(&client);
        async move { client.call::<SessionsSearch>(query("needle")).await }
    });
    reached(CANDIDATE).await;
    let second = tokio::spawn({
        let client = Arc::clone(&client);
        async move { client.call::<SessionsSearch>(query("needle")).await }
    });
    first.abort();
    let deadline = tokio::time::Instant::now() + WAIT;
    while !frames
        .lock()
        .unwrap()
        .iter()
        .any(|frame| frame["t"] == "res" && frame["err"]["code"] == "cancelled")
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no cancelled answer"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    release(CANDIDATE);
    let other = second.await.unwrap().unwrap();
    assert_eq!(hits(&other), [conversation("s"), message("s", "u", "user")]);
}

fn linked(kind: WorkItemKind, number: u64) -> LinkedWorkItem {
    let path = if kind == WorkItemKind::Pr {
        "pull"
    } else {
        "issues"
    };
    LinkedWorkItem {
        kind,
        repo: "fixture/repo".to_owned(),
        number,
        url: format!("https://github.com/fixture/repo/{path}/{number}"),
    }
}

#[tokio::test]
async fn linked_sessions_match_by_kind_repo_and_number() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let fixture = &host.fixture;
    let project = fixture.project.clone();
    let issue = linked(WorkItemKind::Issue, 1);
    for (id, item, updated_at, blocks) in [
        ("issue", Some(issue.clone()), 100, vec![user("u", "fix")]),
        (
            "pr",
            Some(linked(WorkItemKind::Pr, 1)),
            200,
            vec![user("u", "review")],
        ),
        ("blank", Some(issue.clone()), 150, Vec::new()),
        ("tie", Some(issue.clone()), 150, vec![user("u", "again")]),
        ("ask", Some(issue.clone()), 300, vec![user("u", "ask")]),
        ("unlinked", None, 400, vec![user("u", "plain")]),
    ] {
        let mut value = session_of(fixture, &project, id, "Title", updated_at, blocks);
        value.session.linked_work_item = item;
        save(fixture, &value).await;
    }
    fixture
        .sql("UPDATE sessions SET inbox_ask = 1 WHERE id = 'ask'")
        .await;
    let call = |work_item| {
        client.call::<SessionsListLinked>(SessionsListLinkedParams {
            app: None,
            work_item,
        })
    };
    assert_eq!(
        ids(&call(None).await.unwrap()),
        ["pr", "blank", "tie", "issue"]
    );
    let matched = call(Some(issue.clone())).await.unwrap();
    assert_eq!(ids(&matched), ["blank", "tie", "issue"]);
    assert_eq!(matched[0].linked_work_item.as_ref(), Some(&issue));
    let other = LinkedWorkItem {
        repo: "fixture/other".to_owned(),
        ..issue.clone()
    };
    assert!(call(Some(other)).await.unwrap().is_empty());
    let unknown = LinkedWorkItem {
        kind: WorkItemKind::Unknown,
        ..issue
    };
    assert_eq!(refusal(call(Some(unknown)).await).0, ErrorCode::BadRequest);
    check.assert_clean();
}
