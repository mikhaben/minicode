use super::*;
use minicode_protocol::session_notes::{
    SessionNote, SessionNoteAction, SessionNoteIdParams, SessionNoteKind, SessionNoteResolver,
    SessionNoteState, SessionNotesChangedTopic, SessionNotesDismiss, SessionNotesList,
    SessionNotesParams, SessionNotesPostpone, SessionNotesRespond, SessionNotesRespondParams,
};
use minicode_protocol::sessions::{SessionAttention, SessionAttentionKind, SessionsListEvent};

mod files;

fn sticky_flow(scenarios: &[&str], pauses: &str) -> Flow {
    Flow::with_fake(Fake::claude(scenarios), &[("MINICODE_TEST_PAUSE", pauses)])
}

async fn listed(client: &TestClient, session: &str) -> Vec<SessionNote> {
    client
        .call::<SessionNotesList>(SessionNotesParams {
            session_id: session.to_owned(),
            app: None,
        })
        .await
        .unwrap()
        .notes
}

async fn respond(
    client: &TestClient,
    note: &str,
    action: SessionNoteAction,
    text: Option<&str>,
) -> Result<SessionNote, CallError> {
    client
        .call::<SessionNotesRespond>(SessionNotesRespondParams {
            note_id: note.to_owned(),
            action,
            text: text.map(str::to_owned),
            choices: Vec::new(),
            files: Vec::new(),
            app: None,
        })
        .await
}

async fn pick(
    client: &TestClient,
    note: &str,
    choices: &[&str],
    text: Option<&str>,
) -> Result<SessionNote, CallError> {
    client
        .call::<SessionNotesRespond>(SessionNotesRespondParams {
            note_id: note.to_owned(),
            action: SessionNoteAction::Answer,
            text: text.map(str::to_owned),
            choices: choices.iter().map(|choice| (*choice).to_owned()).collect(),
            files: Vec::new(),
            app: None,
        })
        .await
}

fn delivered_body(flow: &Flow, note: &str) -> String {
    let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
    let messages: String = db
        .query_row(
            "SELECT messages FROM agent_batches WHERE delivery_id = ?1",
            [format!("sticky:{note}")],
            |row| row.get(0),
        )
        .unwrap();
    let messages: Value = serde_json::from_str(&messages).unwrap();
    messages[0]["body"].as_str().unwrap().to_owned()
}

async fn dismiss(client: &TestClient, note: &str) -> Result<SessionNote, CallError> {
    client
        .call::<SessionNotesDismiss>(SessionNoteIdParams {
            note_id: note.to_owned(),
            app: None,
        })
        .await
}

async fn postpone(client: &TestClient, note: &str) -> Result<SessionNote, CallError> {
    client
        .call::<SessionNotesPostpone>(SessionNoteIdParams {
            note_id: note.to_owned(),
            app: None,
        })
        .await
}

fn refused(result: Result<SessionNote, CallError>) -> minicode_protocol::WireError {
    match result {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn id(sticky: &Value) -> String {
    sticky["id"].as_str().unwrap().to_owned()
}

fn sticky_deliveries(flow: &Flow) -> Vec<String> {
    let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
    let mut rows = db
        .prepare(
            "SELECT delivery_id FROM agent_batches WHERE delivery_id LIKE 'sticky:%' ORDER BY rowid",
        )
        .unwrap();
    rows.query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn delivered_texts(flow: &Flow) -> Vec<String> {
    crate::support::fake::stdin(&flow.fake.log())
        .into_iter()
        .filter(|data| data["type"] == "user")
        .filter_map(|data| {
            data["message"]["content"][0]["text"]
                .as_str()
                .map(str::to_owned)
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_asks_a_question_and_the_clients_see_it_live() {
    let flow = sticky_flow(&["agents/operator.jsonl"], HELD_TURNS[0]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (session, env) = held_turn(&flow, &client, &project, "create-sticky", "off", 1).await;
    let mut live = client
        .subscribe::<SessionNotesChangedTopic>(SessionNotesParams {
            session_id: session.clone(),
            app: None,
        })
        .await
        .unwrap();
    match live.next().await {
        Step::Snapshot { data, .. } => assert!(data.notes.is_empty(), "{data:?}"),
        other => panic!("expected the empty snapshot, got {other:?}"),
    }
    let (question, ok) = cli_args(
        &flow,
        &env,
        &[
            "sticky",
            "async-ask",
            "--prompt",
            "Keep the CSV export?",
            "--choices",
            r#"["Keep it","Drop it"]"#,
        ],
    )
    .await;
    assert!(ok, "{question}");
    assert_eq!(question["result"]["choices"], json!(["Keep it", "Drop it"]));
    assert_eq!(question["result"]["state"], "open");
    assert_eq!(question["result"]["sessionId"], session.as_str());

    let notes = listed(&client, &session).await;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].kind, SessionNoteKind::Question);
    assert_eq!(notes[0].id, id(&question["result"]));
    assert!(
        notes
            .iter()
            .all(|note| note.state == SessionNoteState::Open && note.resolved_at.is_none())
    );

    let mut seen = Vec::new();
    while seen.is_empty() {
        match live.next().await {
            Step::Event { data, .. } => seen = data.notes,
            other => panic!("expected the sticky notes to arrive live, got {other:?}"),
        }
    }
    assert_eq!(seen, notes);
    let own = cli_ok(&flow, &env, "sticky.list", json!({}), None).await;
    assert_eq!(own["notes"].as_array().unwrap().len(), 1, "{own}");
    release(&flow, HELD_TURNS[0]);
}

async fn open_ask_becomes(
    list: &mut crate::support::daemon::TestSubscription<SessionsListTopic>,
    session: &str,
    want: Option<(SessionAttentionKind, &str)>,
) {
    let want = want.map(|(kind, title)| SessionAttention {
        kind,
        title: title.to_owned(),
    });
    loop {
        match list.next().await {
            Step::Event {
                data: SessionsListEvent::Upsert { session: row },
                ..
            } if row.id == session => {
                assert!(!row.needs_input, "{row:?}");
                if row.open_ask == want {
                    return;
                }
            }
            Step::Event { .. } => {}
            other => panic!("expected the row's open ask to become {want:?}, got {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_row_carries_its_oldest_open_ask_until_it_closes() {
    let flow = sticky_flow(&["agents/operator.jsonl"], HELD_TURNS[0]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (session, env) = held_turn(&flow, &client, &project, "create-sticky", "off", 1).await;
    let mut list = client
        .subscribe::<SessionsListTopic>(SessionsListParams {
            app: None,
            project_id: project.id.clone(),
            accept_unchanged: None,
            filter: None,
            known: None,
        })
        .await
        .unwrap();
    assert!(matches!(list.next().await, Step::Snapshot { .. }));
    let question = json!({ "prompt": "Keep the CSV export?", "choices": ["Keep it", "Drop it"] });
    let question = id(&cli_ok(&flow, &env, "sticky.async-ask", question, None).await);
    let asked = Some((SessionAttentionKind::Question, "Keep the CSV export?"));
    open_ask_becomes(&mut list, &session, asked).await;
    let proposal =
        json!({ "prompt": "Split the migration in two", "choices": ["Split","Keep together"] });
    let proposal = id(&cli_ok(&flow, &env, "sticky.async-ask", proposal, None).await);
    let row = crate::flow::summary(&client, &project, &session).await;
    assert_eq!(row.status, SessionStatus::Running);
    assert_eq!(
        row.open_ask.map(|ask| ask.kind),
        Some(SessionAttentionKind::Question)
    );

    postpone(&client, &question).await.unwrap();
    let row = crate::flow::summary(&client, &project, &session).await;
    assert_eq!(
        row.open_ask.map(|ask| ask.title).as_deref(),
        Some("Keep the CSV export?"),
        "a postponed question still waits for the user"
    );
    dismiss(&client, &question).await.unwrap();
    let proposed = Some((SessionAttentionKind::Question, "Split the migration in two"));
    open_ask_becomes(&mut list, &session, proposed).await;
    dismiss(&client, &proposal).await.unwrap();
    open_ask_becomes(&mut list, &session, None).await;
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_response_steers_a_running_turn_and_starts_an_idle_one() {
    let flow = sticky_flow(&["agents/sticky.jsonl"], "agents.sticky_turn");
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised", "agentMode": "off",
        "initialMessage": { "text": "Leave sticky notes" } });
    let session = command::<SessionsCreate>(&client, "create-sticky", params)
        .await
        .unwrap()
        .session_id;
    reached(&flow, "agents.sticky_turn");
    let env = flow.fake.starts()[0].env.clone();
    let mut feed = Follower::new(&client, &session).await;
    let question = cli_ok(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "Keep the CSV export?", "choices": ["Keep it", "Drop it"] }),
        Some("ask-1"),
    )
    .await;
    let proposal = cli_ok(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "Split the migration in two", "choices": ["Split","Keep together"] }),
        Some("decide-1"),
    )
    .await;
    let (question, proposal) = (id(&question), id(&proposal));

    let answered = respond(
        &client,
        &question,
        SessionNoteAction::Answer,
        Some("Keep it"),
    )
    .await
    .unwrap();
    assert_eq!(answered.state, SessionNoteState::Answered);
    assert_eq!(answered.resolved_by, Some(SessionNoteResolver::User));
    assert_eq!(answered.response.as_deref(), Some("Keep it"));
    assert!(answered.resolved_at.is_some());
    let again = respond(
        &client,
        &question,
        SessionNoteAction::Answer,
        Some("Keep it"),
    )
    .await
    .unwrap();
    assert_eq!(again, answered);
    let other = refused(
        respond(
            &client,
            &question,
            SessionNoteAction::Answer,
            Some("Drop it"),
        )
        .await,
    );
    assert_eq!(other.code, ErrorCode::Conflict);
    assert_eq!(other.reason.as_deref(), Some("session_note_resolved"));
    assert_eq!(sticky_deliveries(&flow), [format!("sticky:{question}")]);

    release(&flow, "agents.sticky_turn");
    let steered = feed
        .until("the answer steers the running turn", |value| {
            idle(value)
                && super::super::texts(value, "assistant")
                    .iter()
                    .any(|text| text == "Heard the answer.")
        })
        .await;
    let blocks = agent_blocks(steered);
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    let message = &blocks[0].agent_messages[0];
    assert_eq!(message.kind, AgentMessageKind::Notice);
    assert_eq!(message.to, session);
    assert!(
        message
            .body
            .starts_with(&format!("Async ask {question} answered: Keep it")),
        "{}",
        message.body
    );
    assert!(message.body.contains("You asked: Keep the CSV export?"));
    let steers: Vec<_> = crate::support::fake::stdin(&flow.fake.log())
        .into_iter()
        .filter(|data| data["priority"] == "next")
        .collect();
    assert_eq!(steers.len(), 1, "{steers:?}");

    let changed = respond(
        &client,
        &proposal,
        SessionNoteAction::Answer,
        Some("One commit is enough"),
    )
    .await
    .unwrap();
    assert_eq!(changed.state, SessionNoteState::Answered);
    let woken = feed
        .until("the change starts a turn in the idle session", |value| {
            idle(value)
                && super::super::texts(value, "assistant")
                    .iter()
                    .any(|text| text == "Changing the plan.")
        })
        .await;
    let blocks = agent_blocks(woken);
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    assert!(
        blocks[1].agent_messages[0].body.starts_with(&format!(
            "Async ask {proposal} answered: One commit is enough"
        )),
        "{:?}",
        blocks[1].agent_messages
    );
    assert!(
        delivered_texts(&flow)
            .iter()
            .any(|text| text.contains(&format!("Async ask {proposal} answered"))),
        "{:?}",
        delivered_texts(&flow)
    );
    assert_eq!(
        sticky_deliveries(&flow),
        [format!("sticky:{question}"), format!("sticky:{proposal}")]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn postponing_tells_a_running_agent_and_rides_the_next_turn_of_an_idle_one() {
    let flow = sticky_flow(&["agents/sticky.jsonl"], "agents.sticky_turn");
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised", "agentMode": "off",
        "initialMessage": { "text": "Leave sticky notes" } });
    let session = command::<SessionsCreate>(&client, "create-sticky", params)
        .await
        .unwrap()
        .session_id;
    reached(&flow, "agents.sticky_turn");
    let env = flow.fake.starts()[0].env.clone();
    let mut feed = Follower::new(&client, &session).await;
    let mut asked = Vec::new();
    for prompt in ["Keep the CSV export?", "Which region?"] {
        let input = json!({ "prompt": prompt, "choices": ["Yes", "No"] });
        asked.push(id(
            &cli_ok(&flow, &env, "sticky.async-ask", input, None).await
        ));
    }
    let [export, region] = &asked[..] else {
        unreachable!()
    };

    let postponed = postpone(&client, export).await.unwrap();
    assert_eq!(postponed.state, SessionNoteState::Postponed);
    assert_eq!((postponed.resolved_at, postponed.resolved_by), (None, None));
    assert_eq!(postpone(&client, export).await.unwrap(), postponed);
    assert_eq!(
        sticky_deliveries(&flow),
        [format!("sticky:{export}:postponed")]
    );
    let waiting = cli_ok(&flow, &env, "sticky.list", json!({}), None).await;
    let states: Vec<_> = waiting["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|note| note["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["postponed", "open"]);

    release(&flow, "agents.sticky_turn");
    let steered = feed
        .until("the running turn hears the postponement", |value| {
            idle(value)
                && super::super::texts(value, "assistant")
                    .iter()
                    .any(|text| text == "Heard the answer.")
        })
        .await;
    let blocks = agent_blocks(steered);
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    assert_eq!(
        blocks[0].agent_messages[0].body,
        format!(
            "Async ask {export} postponed: the user will answer later. Keep going without it.\n\n\
             You asked: Keep the CSV export?"
        )
    );

    postpone(&client, region).await.unwrap();
    let answered = respond(&client, export, SessionNoteAction::Answer, Some("Yes"))
        .await
        .unwrap();
    assert_eq!(answered.state, SessionNoteState::Answered);
    assert_eq!(answered.resolved_by, Some(SessionNoteResolver::User));
    let woken = feed
        .until("the late answer starts the idle session's turn", |value| {
            idle(value)
                && super::super::texts(value, "assistant")
                    .iter()
                    .any(|text| text == "Changing the plan.")
        })
        .await;
    let heard: Vec<String> = agent_blocks(woken)
        .iter()
        .skip(1)
        .map(|block| {
            block
                .agent_messages
                .iter()
                .map(|message| message.body.lines().next().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(" | ")
        })
        .collect();
    assert_eq!(
        heard,
        [format!(
            "Async ask {region} postponed: the user will answer later. Keep going without it. | \
             Async ask {export} answered: Yes"
        )],
        "the postponement started no turn of its own"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn dismissing_sends_nothing_and_the_agent_resolves_its_own_sticky_notes() {
    let flow = sticky_flow(&["agents/operator.jsonl"], HELD_TURNS[0]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (session, env) = held_turn(&flow, &client, &project, "create-sticky", "off", 1).await;
    let note = id(&cli_ok(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "Keep the flag?", "choices": ["Keep","Drop"] }),
        None,
    )
    .await);
    let question = id(&cli_ok(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "Which region?", "choices": ["eu-west", "us-east"] }),
        None,
    )
    .await);
    let proposal = id(&cli_ok(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "Rename the table", "choices": ["Rename","Keep"] }),
        None,
    )
    .await);

    let dismissed = dismiss(&client, &note).await.unwrap();
    assert_eq!(dismissed.state, SessionNoteState::Dismissed);
    assert_eq!(dismissed.resolved_by, Some(SessionNoteResolver::User));
    assert_eq!(dismiss(&client, &note).await.unwrap(), dismissed);

    let resolved = cli_ok(
        &flow,
        &env,
        "sticky.resolve",
        json!({ "id": question, "text": "Found it in the config" }),
        None,
    )
    .await;
    assert_eq!(resolved["state"], "resolved");
    assert_eq!(resolved["resolvedBy"], "agent");
    assert_eq!(resolved["response"], "Found it in the config");
    let stale = refused(
        respond(
            &client,
            &question,
            SessionNoteAction::Answer,
            Some("eu-west"),
        )
        .await,
    );
    assert_eq!(stale.code, ErrorCode::Conflict);
    assert_eq!(stale.reason.as_deref(), Some("session_note_resolved"));
    let stale = refused(dismiss(&client, &question).await);
    assert_eq!(stale.reason.as_deref(), Some("session_note_resolved"));
    let stale = refused(postpone(&client, &question).await);
    assert_eq!(stale.reason.as_deref(), Some("session_note_resolved"));
    let again = cli_refused(
        &flow,
        &env,
        "sticky.resolve",
        json!({ "id": note }),
        None,
        "stale_request",
    )
    .await;
    assert_eq!(again["data"]["reason"], "session_note_resolved", "{again}");

    let bare = refused(respond(&client, &proposal, SessionNoteAction::Answer, None).await);
    assert_eq!(bare.reason.as_deref(), Some("session_note_action"));
    let answered = pick(&client, &proposal, &["Rename"], None).await.unwrap();
    assert_eq!(answered.state, SessionNoteState::Answered);
    assert_eq!(answered.response.as_deref(), Some("Rename"));

    let open = cli_ok(&flow, &env, "sticky.list", json!({}), None).await;
    assert_eq!(open["notes"], json!([]), "{open}");
    let all = cli_ok(&flow, &env, "sticky.list", json!({ "all": true }), None).await;
    let states: Vec<_> = all["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|note| note["state"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(states, ["dismissed", "resolved", "answered"]);
    assert_eq!(sticky_deliveries(&flow), [format!("sticky:{proposal}")]);
    assert_eq!(listed(&client, &session).await.len(), 3);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_multi_select_question_takes_several_of_its_choices_and_a_single_one_takes_one() {
    let flow = sticky_flow(&["agents/operator.jsonl"], HELD_TURNS[0]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (session, env) = held_turn(&flow, &client, &project, "create-sticky", "off", 1).await;
    let several = cli_ok(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "Which exports stay?", "choices": ["CSV", "PDF", "JSON"],
            "multiSelect": true }),
        None,
    )
    .await;
    assert_eq!(several["multiSelect"], true, "{several}");
    let several = id(&several);
    let one = cli_ok(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "Which region?", "choices": ["eu-west", "us-east"] }),
        None,
    )
    .await;
    assert_eq!(one.get("multiSelect"), None, "{one}");
    let one = id(&one);
    for bare in [
        json!({ "prompt": "Which looks do you want?" }),
        json!({ "prompt": "Which looks do you want?", "choices": [] }),
        json!({ "prompt": "Which looks do you want?", "choices": ["Only"], "multiSelect": true }),
    ] {
        let refused =
            cli_refused(&flow, &env, "sticky.async-ask", bare, None, "invalid_input").await;
        let error = refused["error"].as_str().unwrap();
        for advice in ["2 to 4 --choices", "split several picks", "in your reply"] {
            assert!(error.contains(advice), "{advice}: {error}");
        }
    }

    let notes = listed(&client, &session).await;
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(notes[0].multi_select);
    assert!(!notes[1].multi_select);

    let stranger = refused(pick(&client, &several, &["XML"], None).await);
    assert_eq!(stranger.code, ErrorCode::BadRequest);
    assert_eq!(stranger.reason.as_deref(), Some("session_note_action"));
    let two = refused(pick(&client, &one, &["eu-west", "us-east"], None).await);
    assert_eq!(two.reason.as_deref(), Some("session_note_action"));
    let empty = refused(pick(&client, &several, &[], None).await);
    assert_eq!(empty.reason.as_deref(), Some("session_note_action"));

    let answered = pick(
        &client,
        &several,
        &["CSV", "JSON", "CSV"],
        Some("Drop PDF next release"),
    )
    .await
    .unwrap();
    assert_eq!(answered.state, SessionNoteState::Answered);
    assert_eq!(
        answered.response.as_deref(),
        Some("CSV\nJSON\nDrop PDF next release")
    );
    assert_eq!(
        pick(
            &client,
            &several,
            &["CSV", "JSON"],
            Some("Drop PDF next release")
        )
        .await
        .unwrap(),
        answered
    );
    assert_eq!(
        delivered_body(&flow, &several),
        format!(
            "Async ask {several} answered:\nCSV\nJSON\nDrop PDF next release\n\n\
             You asked: Which exports stay?"
        )
    );
    let single = pick(&client, &one, &["us-east"], None).await.unwrap();
    assert_eq!(single.response.as_deref(), Some("us-east"));
    assert!(
        delivered_body(&flow, &one).starts_with(&format!("Async ask {one} answered: us-east\n")),
        "{}",
        delivered_body(&flow, &one)
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_sticky_limit_fails_naming_the_limit_and_the_value() {
    let flow = sticky_flow(&["agents/operator.jsonl"], HELD_TURNS[0]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (session, env) = held_turn(&flow, &client, &project, "create-sticky", "off", 1).await;
    let limited = |reply: &Value, name: &str, max: u64, actual: u64| {
        assert_eq!(
            reply["data"]["limit"],
            json!({ "name": name, "max": max, "actual": actual }),
            "{reply}"
        );
        assert!(
            reply["error"]
                .as_str()
                .unwrap()
                .ends_with(&format!("{name}={max}, asked for {actual}")),
            "{reply}"
        );
    };
    let long = "a".repeat(1001);
    let reply = cli_refused(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": long, "choices": ["Yes", "No"] }),
        None,
        "limit",
    )
    .await;
    limited(&reply, "session_note_text_chars", 1000, 1001);
    let reply = cli_refused(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "Pick one", "choices": ["a", "b", "c", "d", "e"] }),
        None,
        "limit",
    )
    .await;
    limited(&reply, "session_note_choices", 4, 5);
    let reply = cli_refused(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "Pick one", "choices": ["a", "b".repeat(81)] }),
        None,
        "limit",
    )
    .await;
    limited(&reply, "session_note_choice_chars", 80, 81);
    cli_refused(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "  ", "choices": ["Yes","No"] }),
        None,
        "invalid_input",
    )
    .await;

    let mut question = String::new();
    for index in 0..20 {
        let text = format!("Sticky {index}");
        let input = json!({ "prompt": text, "choices": ["Yes", "No"] });
        let added = cli_ok(&flow, &env, "sticky.async-ask", input, None).await;
        if index == 0 {
            question = id(&added);
        }
    }
    let reply = cli_refused(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "One more", "choices": ["Yes","No"] }),
        None,
        "limit",
    )
    .await;
    limited(&reply, "session_open_notes", 20, 21);
    assert_eq!(listed(&client, &session).await.len(), 20);

    let error = refused(respond(&client, &question, SessionNoteAction::Answer, Some(&long)).await);
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    let limit = error.limit.unwrap();
    assert_eq!(
        (limit.name.as_str(), limit.max, limit.actual),
        ("session_note_text_chars", 1000, 1001)
    );
    cli_ok(
        &flow,
        &env,
        "sticky.resolve",
        json!({ "id": question }),
        None,
    )
    .await;
    cli_ok(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "Room again", "choices": ["Yes","No"] }),
        None,
    )
    .await;
    assert!(sticky_deliveries(&flow).is_empty());
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_cannot_reach_another_sessions_sticky_notes() {
    let flow = sticky_flow(
        &["agents/operator.jsonl", "agents/operator-second.jsonl"],
        &HELD_TURNS.join(","),
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (first, first_env) = held_turn(&flow, &client, &project, "create-first", "off", 1).await;
    let (second, second_env) = held_turn(&flow, &client, &project, "create-second", "off", 2).await;
    let question = id(&cli_ok(
        &flow,
        &first_env,
        "sticky.async-ask",
        json!({ "prompt": "Ship it?", "choices": ["Yes", "No"] }),
        None,
    )
    .await);

    let reply = cli_refused(
        &flow,
        &second_env,
        "sticky.resolve",
        json!({ "id": question }),
        None,
        "not_found",
    )
    .await;
    assert!(
        !reply["error"].as_str().unwrap().contains("Ship it?"),
        "{reply}"
    );
    let theirs = cli_ok(
        &flow,
        &second_env,
        "sticky.list",
        json!({ "all": true }),
        None,
    )
    .await;
    assert_eq!(theirs["notes"], json!([]));
    assert!(listed(&client, &second).await.is_empty());
    assert_eq!(
        listed(&client, &first).await[0].state,
        SessionNoteState::Open
    );

    let bot = flow.daemon.connect_app(MINIBOT).await;
    let hidden = bot
        .call::<SessionNotesList>(SessionNotesParams {
            session_id: first.clone(),
            app: None,
        })
        .await;
    match hidden {
        Err(CallError::Server(error)) => {
            assert_eq!(error.code, ErrorCode::NotFound);
            assert_eq!(error.reason.as_deref(), Some("session_not_found"));
        }
        other => panic!("MiniBot read Minicode's sticky notes: {other:?}"),
    }
    let hidden = refused(respond(&bot, &question, SessionNoteAction::Answer, Some("yes")).await);
    assert_eq!(hidden.reason.as_deref(), Some("session_note_not_found"));
    let hidden = refused(dismiss(&bot, &question).await);
    assert_eq!(hidden.reason.as_deref(), Some("session_note_not_found"));
    let hidden = refused(postpone(&bot, &question).await);
    assert_eq!(hidden.reason.as_deref(), Some("session_note_not_found"));
    assert_eq!(
        listed(&client, &first).await[0].state,
        SessionNoteState::Open
    );
    release(&flow, HELD_TURNS[0]);
    release(&flow, HELD_TURNS[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn sticky_notes_survive_a_daemon_restart_and_answers_still_reach_the_session() {
    let mut flow = sticky_flow(
        &["agents/operator.jsonl", "agents/sticky-resumed.jsonl"],
        HELD_TURNS[0],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (session, env) = held_turn(&flow, &client, &project, "create-sticky", "off", 1).await;
    let note = cli_ok(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "Reset nightly?", "choices": ["Yes","No"] }),
        None,
    )
    .await;
    let question = id(&cli_ok(
        &flow,
        &env,
        "sticky.async-ask",
        json!({ "prompt": "Which region?", "choices": ["eu-west", "us-east"] }),
        None,
    )
    .await);
    let before = listed(&client, &session).await;
    release(&flow, HELD_TURNS[0]);
    Follower::new(&client, &session)
        .await
        .until("the turn settles before the restart", idle)
        .await;
    drop(client);
    flow.daemon.stop();
    flow.daemon.restart();

    let client = flow.daemon.connect().await;
    assert_eq!(listed(&client, &session).await, before);
    assert_eq!(before[0].id, id(&note));
    let answered = respond(
        &client,
        &question,
        SessionNoteAction::Answer,
        Some("eu-west"),
    )
    .await
    .unwrap();
    assert_eq!(answered.state, SessionNoteState::Answered);
    let mut feed = Follower::new(&client, &session).await;
    let woken = feed
        .until("the answer starts a resumed turn", |value| {
            idle(value)
                && super::super::texts(value, "assistant")
                    .iter()
                    .any(|text| text == "Answer received after the restart.")
        })
        .await;
    let blocks = agent_blocks(woken);
    assert!(
        blocks.iter().any(|block| block.agent_messages[0]
            .body
            .starts_with(&format!("Async ask {question} answered: eu-west"))),
        "{blocks:?}"
    );
}
