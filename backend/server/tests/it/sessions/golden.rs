use minicode_protocol::Method;
use minicode_protocol::history::{
    FoldersDelete, FoldersDeleteParams, FoldersTopic, FoldersTopicParams, FoldersUpsert,
    FoldersUpsertParams, SessionFolder, SessionSearchParams, SessionsSearch,
};
use minicode_protocol::sessions::{
    Block, HostProject, HostSession, QueueStatus, SessionTopic, SessionTopicParams, SessionView,
    SessionsApprove, SessionsCancel, SessionsCompact, SessionsConfigure, SessionsDraft,
    SessionsListParams, SessionsListTopic, SessionsQueue, SessionsQueueHold, SessionsQueueResume,
    SessionsQueueUpdate, SessionsRemoveDraft, SessionsSend,
};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::{Value, json};

use crate::flow::{Flow, Follower, command, create, idle, send, texts};
use crate::support::daemon::TestClient;
use crate::support::folder;
use crate::support::golden::{Mirror, Recorder, assert_golden};

struct Golden {
    flow: Flow,
    recorder: Recorder,
    client: TestClient,
    watcher: TestClient,
    project: HostProject,
    ends: usize,
}

impl Golden {
    async fn start(scenarios: &[&str]) -> Golden {
        let flow = Flow::start(scenarios);
        let recorder = Recorder::new();
        let root = flow.daemon.sandbox().root();
        recorder.alias(&root.display().to_string(), "<root>");
        let real = root.canonicalize().unwrap();
        recorder.alias(&real.display().to_string(), "<root>");
        recorder.step("connect");
        let client = flow.daemon.connect_observed(recorder.observer()).await;
        let watcher = flow.daemon.connect().await;
        recorder.step("open the project");
        let project = flow.open_project(&client).await;
        Golden {
            flow,
            recorder,
            client,
            watcher,
            project,
            ends: 0,
        }
    }

    async fn command<M: Method>(&self, step: &str, id: &str, params: Value) -> M::Result {
        self.recorder.step(step);
        command::<M>(&self.client, id, params).await.unwrap()
    }

    async fn read_transcript(&mut self, session: &str) {
        self.read_view("read the transcript", session, SessionView::Full)
            .await;
    }

    async fn read_view(&mut self, step: &str, session: &str, view: SessionView) {
        self.recorder.step(step);
        let params = SessionTopicParams {
            app: None,
            session_id: session.to_owned(),
            view,
            window: None,
        };
        let mut transcript = self.client.subscribe::<SessionTopic>(params).await.unwrap();
        transcript.next().await;
        drop(transcript);
        self.ends += 1;
        self.recorder
            .wait_for("the transcript's end", self.ends, |frame| {
                frame["t"] == "end"
            })
            .await;
    }

    async fn read_list(&mut self) {
        self.recorder.step("list the project's sessions");
        let params = SessionsListParams {
            app: None,
            project_id: self.project.id.clone(),
            accept_unchanged: None,
            filter: None,
            known: None,
        };
        let mut list = self
            .client
            .subscribe::<SessionsListTopic>(params)
            .await
            .unwrap();
        list.next().await;
        drop(list);
        self.ends += 1;
        self.recorder
            .wait_for("the list's end", self.ends, |frame| frame["t"] == "end")
            .await;
    }
}

fn users(value: &HostSession) -> usize {
    value
        .session
        .blocks
        .iter()
        .filter(|block| matches!(&***block, Block::User(user) if !user.draft))
        .count()
}

fn steer_accepted(value: &HostSession, text: &str) -> bool {
    value.session.blocks.iter().any(|block| match &**block {
        Block::User(user) => user.text == text && user.accepted_at.is_some(),
        _ => false,
    })
}

fn settled(turns: usize) -> impl Fn(&HostSession) -> bool {
    move |value| idle(value) && value.run_id.is_some() && users(value) == turns
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_view() {
    let mut golden = Golden::start(&["sessions/chat_view.jsonl"]).await;
    golden.recorder.step("create a Claude session");
    let session = create(&golden.client, "create-1", &golden.project).await;
    let mut follower = Follower::new(&golden.watcher, &session).await;
    golden.recorder.step("send a turn");
    send(
        &golden.client,
        "send-1",
        &session,
        "Read the README, then list the files",
    )
    .await
    .unwrap();
    let waiting = follower
        .until("the permission request", |value| {
            value.session.blocks.iter().any(|block| {
                matches!(&**block, Block::Tool(tool)
                    if tool.approval.as_ref().is_some_and(|approval| approval.decided.is_none()))
            })
        })
        .await
        .clone();
    let approval = json!({ "sessionId": session, "runId": waiting.run_id.clone().unwrap(),
        "requestId": "perm_1", "decision": "allow" });
    golden
        .command::<SessionsApprove>("approve the command", "approve-1", approval)
        .await;
    follower
        .until("the turn", |value| {
            idle(value) && texts(value, "assistant") == ["A README and src."]
        })
        .await;
    golden
        .read_view(
            "read the transcript in the chat view",
            &session,
            SessionView::Chat,
        )
        .await;
    golden.read_transcript(&session).await;
    assert_golden("sessions", "chat_view_g7", &golden.recorder);
}

#[tokio::test(flavor = "multi_thread")]
async fn compact() {
    let mut golden = Golden::start(&["sessions/compact.jsonl"]).await;
    golden.recorder.step("create a Claude session");
    let session = create(&golden.client, "create-1", &golden.project).await;
    let mut follower = Follower::new(&golden.watcher, &session).await;
    let params = json!({ "sessionId": session });
    golden
        .command::<SessionsCompact>("compact, confirmed", "compact-1", params.clone())
        .await;
    follower.until("the first compaction", settled(1)).await;
    golden
        .command::<SessionsCompact>("compact, unconfirmed", "compact-2", params)
        .await;
    follower.until("the second compaction", settled(2)).await;
    golden.read_transcript(&session).await;
    golden.read_list().await;
    assert_golden("sessions", "compact_g7", &golden.recorder);
}

#[tokio::test(flavor = "multi_thread")]
async fn configure_d230() {
    let mut golden =
        Golden::start(&["sessions/configure-1.jsonl", "sessions/configure-2.jsonl"]).await;
    golden.recorder.step("create a Claude session");
    let session = create(&golden.client, "create-1", &golden.project).await;
    let mut follower = Follower::new(&golden.watcher, &session).await;
    let send =
        |id: &str, text: &str| (id.to_owned(), json!({ "sessionId": session, "text": text }));
    let (id, params) = send("send-1", "First");
    golden
        .command::<SessionsSend>("send the first turn", &id, params)
        .await;
    follower.until("the first turn", settled(1)).await;
    golden
        .command::<SessionsConfigure>(
            "change the model",
            "configure-1",
            json!({ "sessionId": session, "model": "claude:opus", "runtimeMode": "supervised" }),
        )
        .await;
    let (id, params) = send("send-2", "Second");
    golden
        .command::<SessionsSend>("send on the new model", &id, params)
        .await;
    follower.until("the second turn", settled(2)).await;
    golden.read_transcript(&session).await;
    let starts = golden.flow.fake.starts();
    assert_eq!(starts.len(), 2, "{starts:#?}");
    assert_golden("sessions", "configure_d230_g7", &golden.recorder);
}

#[tokio::test(flavor = "multi_thread")]
async fn drafts_cards_v2_d230() {
    let mut golden = Golden::start(&["sessions/note.jsonl"]).await;
    golden.recorder.step("create a Claude session");
    let session = create(&golden.client, "create-1", &golden.project).await;
    let mut follower = Follower::new(&golden.watcher, &session).await;
    golden
        .command::<SessionsDraft>(
            "save a draft",
            "draft-1",
            json!({ "sessionId": session, "text": "Later" }),
        )
        .await;
    golden
        .command::<SessionsRemoveDraft>(
            "remove the draft",
            "remove-1",
            json!({ "sessionId": session, "draftBlockId": "draft-1" }),
        )
        .await;
    golden
        .command::<SessionsDraft>(
            "save another draft",
            "draft-2",
            json!({ "sessionId": session, "text": "Remember the cookie" }),
        )
        .await;
    let note = json!({ "id": "note-1", "slug": "design", "title": "Design",
        "body": "Keep sessions in a cookie." });
    golden.read_transcript(&session).await;
    golden
        .command::<SessionsSend>(
            "send the note alone",
            "send-1",
            json!({ "sessionId": session, "text": "", "presentation": { "noteCard": note } }),
        )
        .await;
    follower.until("the note's turn", settled(1)).await;
    golden.read_transcript(&session).await;
    assert_golden("sessions", "drafts_cards_v2_d230_g7", &golden.recorder);
}

fn alias_root(flow: &Flow, recorder: &Recorder) {
    crate::support::alias_root(flow.daemon.sandbox().root(), recorder);
}

async fn session_with_turn(
    client: &TestClient,
    watcher: &TestClient,
    project: &HostProject,
    command: &str,
    prompt: &str,
) -> String {
    let session = create(client, &format!("create-{command}"), project).await;
    let mut follower = Follower::new(watcher, &session).await;
    send(client, &format!("send-{command}"), &session, prompt)
        .await
        .unwrap();
    follower
        .until("the turn to settle with an answer", |value| {
            idle(value) && !texts(value, "assistant").is_empty()
        })
        .await;
    session
}

fn search_for(query: &str) -> SessionSearchParams {
    SessionSearchParams {
        app: None,
        query: query.to_owned(),
        project_id: None,
        include_archived: false,
        per_session: false,
        limit: 80,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn search() {
    let flow = Flow::start(&["history/needle.jsonl", "history/haystack.jsonl"]);
    let recorder = Recorder::new();
    alias_root(&flow, &recorder);
    recorder.step("connect");
    let client = flow.daemon.connect_observed(recorder.observer()).await;
    let watcher = flow.daemon.connect().await;
    recorder.step("open the project");
    let project = flow.open_project(&client).await;
    recorder.step("a turn about a needle");
    session_with_turn(&client, &watcher, &project, "1", "Where is the needle?").await;
    recorder.step("a newer turn about a haystack");
    session_with_turn(&client, &watcher, &project, "2", "Find the haystack").await;

    recorder.step("search every project");
    client
        .call::<SessionsSearch>(search_for("needle"))
        .await
        .unwrap();
    recorder.step("search with a limit");
    let limited = SessionSearchParams {
        limit: 2,
        ..search_for("needle")
    };
    client.call::<SessionsSearch>(limited).await.unwrap();
    recorder.step("search one project ignoring case");
    let scoped = SessionSearchParams {
        project_id: Some(project.id.clone()),
        ..search_for("HAYSTACK")
    };
    client.call::<SessionsSearch>(scoped).await.unwrap();
    recorder.step("search a literal wildcard");
    client
        .call::<SessionsSearch>(search_for("%"))
        .await
        .unwrap();
    recorder.step("search a blank query");
    client
        .call::<SessionsSearch>(search_for(" \n "))
        .await
        .unwrap();
    recorder.step("search an unknown project");
    let unknown = SessionSearchParams {
        project_id: Some("no-such-project".to_owned()),
        ..search_for("needle")
    };
    client.call::<SessionsSearch>(unknown).await.unwrap_err();

    assert_golden("sessions", "search_g7", &recorder);
}

#[tokio::test(flavor = "multi_thread")]
async fn folders() {
    let flow = Flow::start(&[]);
    let recorder = Recorder::new();
    alias_root(&flow, &recorder);
    recorder.step("connect");
    let client = flow.daemon.connect_observed(recorder.observer()).await;
    let mirror = Mirror::default();
    let watcher = flow.daemon.connect_observed(mirror.observer()).await;
    recorder.step("open the project and a session");
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;

    recorder.step("follow the project's folders");
    let params = FoldersTopicParams {
        app: None,
        project_id: project.id.clone(),
    };
    let topic = watcher.subscribe::<FoldersTopic>(params).await.unwrap();
    mirror.flush(&recorder, 1).await;

    recorder.step("add a folder");
    let work = SessionFolder {
        name: "  Focus  ".to_owned(),
        custom_color: Some("#AABBCC".to_owned()),
        ..folder("focus", &project, 1, &[&session, "blank-tab", &session])
    };
    let upsert = |folder| client.call::<FoldersUpsert>(FoldersUpsertParams { folder, app: None });
    upsert(work).await.unwrap();
    mirror.flush(&recorder, 1).await;

    recorder.step("add a folder that takes a member");
    let later = SessionFolder {
        color_index: Some(2),
        collapsed: true,
        ..folder("later", &project, 0, &["blank-tab"])
    };
    upsert(later).await.unwrap();
    mirror.flush(&recorder, 1).await;

    recorder.step("add a folder without members");
    upsert(folder("empty", &project, 3, &[])).await.unwrap();
    mirror.flush(&recorder, 1).await;

    recorder.step("refuse a blank name");
    let blank = SessionFolder {
        name: " ".to_owned(),
        ..folder("blank", &project, 0, &[&session])
    };
    upsert(blank).await.unwrap_err();

    recorder.step("delete a folder");
    let delete = |folder_id: &str| {
        client.call::<FoldersDelete>(FoldersDeleteParams {
            app: None,
            project_id: project.id.clone(),
            folder_id: folder_id.to_owned(),
        })
    };
    delete("focus").await.unwrap();
    mirror.flush(&recorder, 1).await;

    recorder.step("delete a folder that is gone");
    delete("focus").await.unwrap();
    mirror.flush(&recorder, 0).await;

    recorder.step("stop following");
    drop(topic);
    mirror.flush(&recorder, 1).await;

    assert_golden("sessions", "folders_g7", &recorder);
}

async fn read_transcript(client: &TestClient, recorder: &Recorder, session: &str, ends: usize) {
    let params = SessionTopicParams {
        app: None,
        session_id: session.to_owned(),
        view: SessionView::Full,
        window: None,
    };
    let mut transcript = client.subscribe::<SessionTopic>(params).await.unwrap();
    transcript.next().await;
    drop(transcript);
    recorder
        .wait_for("the transcript's end", ends, |frame| frame["t"] == "end")
        .await;
}

async fn read_list(client: &TestClient, recorder: &Recorder, project: &HostProject, ends: usize) {
    let params = SessionsListParams {
        app: None,
        project_id: project.id.clone(),
        accept_unchanged: None,
        filter: None,
        known: None,
    };
    let mut list = client.subscribe::<SessionsListTopic>(params).await.unwrap();
    list.next().await;
    drop(list);
    recorder
        .wait_for("the list's end", ends, |frame| frame["t"] == "end")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_continue() {
    let mut flow = Flow::start(&["flow/midturn.jsonl", "flow/continue.jsonl"]);
    let recorder = Recorder::new();
    alias_root(&flow, &recorder);
    recorder.step("connect");
    let (project, session) = {
        let client = flow.daemon.connect_observed(recorder.observer()).await;
        let watcher = flow.daemon.connect().await;
        recorder.step("open the project");
        let project = flow.open_project(&client).await;
        recorder.step("create a Claude session");
        let session = create(&client, "create-1", &project).await;
        let mut follower = Follower::new(&watcher, &session).await;
        recorder.step("send a prompt");
        send(&client, "send-1", &session, "Count").await.unwrap();
        follower
            .until("the counting to stream", |value| {
                texts(value, "assistant") == ["Counting: 1, 2,"]
            })
            .await;
        (project, session)
    };

    recorder.detach();
    flow.daemon.kill9();
    flow.daemon.restart();
    recorder.step("reconnect after the kill");
    let client = flow.daemon.connect_observed(recorder.observer()).await;
    let watcher = flow.daemon.connect().await;
    let mut follower = Follower::new(&watcher, &session).await;
    follower
        .until("the continue to settle", |value| {
            idle(value) && texts(value, "assistant").last().map(String::as_str) == Some("3, 4, 5.")
        })
        .await;
    recorder.step("read the transcript");
    read_transcript(&client, &recorder, &session, 1).await;
    recorder.step("list the project's sessions");
    read_list(&client, &recorder, &project, 2).await;
    drop((client, watcher, follower));
    recorder.detach();

    flow.daemon.stop();
    flow.daemon.restart();
    recorder.step("reconnect after a clean restart");
    let client = flow.daemon.connect_observed(recorder.observer()).await;
    recorder.step("no turn runs");
    let probe = json!({ "sessionId": session, "runId": "none" });
    command::<minicode_protocol::sessions::SessionsCancel>(&client, "probe-1", probe)
        .await
        .unwrap_err();
    recorder.step("read the transcript again");
    read_transcript(&client, &recorder, &session, 3).await;

    let log = flow.fake.log();
    assert_eq!(crate::support::fake::starts(&log).len(), 2, "{log:#?}");
    assert_eq!(
        crate::support::fake::user_texts(&log),
        ["Count", "Continue from where you left off."]
    );
    assert_golden("sessions", "restart_continue_g7", &recorder);
}

#[tokio::test(flavor = "multi_thread")]
async fn delete() {
    use minicode_protocol::blobs::{BlobReadParams, BlobsRead, BlobsUpload};
    use minicode_protocol::sessions::SessionsDelete;

    const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\ngolden-image";
    const IMAGE_ID: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let flow = Flow::start(&["blobs/image_turn.jsonl"]);
    let recorder = Recorder::new();
    alias_root(&flow, &recorder);
    recorder.step("connect");
    let client = flow.daemon.connect_observed(recorder.observer()).await;
    let mirror = Mirror::default();
    let watcher = flow.daemon.connect_observed(mirror.observer()).await;
    let following = flow.daemon.connect().await;
    recorder.step("open the project");
    let project = flow.open_project(&client).await;
    recorder.step("create a Claude session");
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&following, &session).await;
    recorder.step("upload an image and send it on a turn");
    let upload = crate::blobs::chunk(IMAGE_ID, 0, 20, IMAGE);
    client.call::<BlobsUpload>(upload).await.unwrap();
    let params = json!({ "sessionId": session, "text": "What is in this picture?",
        "attachments": [{ "blobId": IMAGE_ID, "name": "shot.png", "mimeType": "image/png",
            "kind": "image", "size": 20 }] });
    command::<SessionsSend>(&client, "send-1", params)
        .await
        .unwrap();
    follower
        .until("the turn to settle with the reply", |value| {
            idle(value) && texts(value, "assistant") == ["A tiny PNG."]
        })
        .await;
    recorder.step("put the session in a folder");
    let upsert = FoldersUpsertParams {
        app: None,
        folder: folder("work", &project, 0, &[&session]),
    };
    client.call::<FoldersUpsert>(upsert).await.unwrap();

    recorder.step("follow the session, the list and the folders");
    let _transcript = watcher
        .subscribe::<SessionTopic>(SessionTopicParams {
            app: None,
            session_id: session.clone(),
            view: SessionView::Full,
            window: None,
        })
        .await
        .unwrap();
    let list = SessionsListParams {
        app: None,
        project_id: project.id.clone(),
        accept_unchanged: None,
        filter: None,
        known: None,
    };
    let _list = watcher.subscribe::<SessionsListTopic>(list).await.unwrap();
    let folders = FoldersTopicParams {
        app: None,
        project_id: project.id.clone(),
    };
    let _folders = watcher.subscribe::<FoldersTopic>(folders).await.unwrap();
    mirror.flush(&recorder, 3).await;

    let delete = |id: &'static str| {
        let params = json!({ "projectId": project.id, "sessionId": session });
        command::<SessionsDelete>(&client, id, params)
    };
    recorder.step("delete the session");
    delete("delete-1").await.unwrap();
    mirror.flush(&recorder, 3).await;
    recorder.step("repeat the delete");
    delete("delete-1").await.unwrap();
    recorder.step("delete it again");
    delete("delete-2").await.unwrap_err();
    recorder.step("send to the deleted session");
    send(&client, "send-2", &session, "More").await.unwrap_err();
    recorder.step("read its image");
    let read = BlobReadParams {
        app: None,
        id: IMAGE_ID.to_owned(),
        offset: 0,
        length: None,
    };
    client.call::<BlobsRead>(read).await.unwrap_err();
    mirror.flush(&recorder, 0).await;

    assert_golden("sessions", "delete_g7", &recorder);
}

#[tokio::test(flavor = "multi_thread")]
async fn metadata() {
    use minicode_protocol::sessions::SessionsUpdate;

    let flow = Flow::start(&[]);
    let recorder = Recorder::new();
    alias_root(&flow, &recorder);
    recorder.step("connect");
    let client = flow.daemon.connect_observed(recorder.observer()).await;
    recorder.step("open the project");
    let project = flow.open_project(&client).await;
    recorder.step("create a Claude session");
    let session = create(&client, "create-1", &project).await;
    let update = |id: &'static str, patch: Value| {
        let mut params = json!({ "projectId": project.id, "sessionId": session });
        params
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        command::<SessionsUpdate>(&client, id, params)
    };
    let issue = json!({ "kind": "issue", "repo": "example/repo", "number": 42,
        "url": "https://github.com/example/repo/issues/42" });
    for (step, id, patch) in [
        (
            "rename it",
            "rename-1",
            json!({ "title": "  claude · Renamed  " }),
        ),
        ("archive it", "archive-1", json!({ "archived": true })),
        (
            "link an issue",
            "link-1",
            json!({ "linkedWorkItem": issue }),
        ),
        (
            "clear the link",
            "clear-1",
            json!({ "linkedWorkItem": null }),
        ),
        (
            "repeat the rename",
            "rename-1",
            json!({ "title": "  claude · Renamed  " }),
        ),
    ] {
        recorder.step(step);
        update(id, patch).await.unwrap();
    }
    let wrong = json!({ "kind": "pr", "repo": "example/repo", "number": 42,
        "url": "https://github.com/example/repo/issues/42" });
    for (step, id, patch) in [
        ("refuse an empty patch", "empty-1", json!({})),
        ("refuse a blank title", "blank-1", json!({ "title": " " })),
        (
            "refuse a long title",
            "long-1",
            json!({ "title": "x".repeat(201) }),
        ),
        (
            "refuse a mismatched link",
            "wrong-1",
            json!({ "linkedWorkItem": wrong }),
        ),
    ] {
        recorder.step(step);
        update(id, patch).await.unwrap_err();
    }
    recorder.step("refuse another project's id");
    let params = json!({ "projectId": "another-project", "sessionId": session, "archived": false });
    command::<SessionsUpdate>(&client, "foreign-1", params)
        .await
        .unwrap_err();
    recorder.step("refuse an unknown session");
    let params =
        json!({ "projectId": project.id, "sessionId": "no-such-session", "archived": true });
    command::<SessionsUpdate>(&client, "unknown-1", params)
        .await
        .unwrap_err();
    recorder.step("list the project's sessions");
    read_list(&client, &recorder, &project, 1).await;

    assert_golden("sessions", "metadata_g7", &recorder);
}

async fn queue_follow_ups(client: &TestClient) {
    let params = SettingsSetParams {
        key: SettingKey::SessionsFollowUpBehavior,
        value: json!("queue"),
    };
    client.call::<SettingsSet>(params).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_stop_resume() {
    let mut golden = Golden::start(&["sessions/queue_stop.jsonl"]).await;
    golden.recorder.step("make follow-ups wait for the turn");
    queue_follow_ups(&golden.client).await;
    golden.recorder.step("create a Claude session");
    let session = create(&golden.client, "create-1", &golden.project).await;
    let mut follower = Follower::new(&golden.watcher, &session).await;
    golden
        .command::<SessionsSend>(
            "send a turn",
            "send-1",
            json!({ "sessionId": session, "text": "Count to five" }),
        )
        .await;
    let streaming = follower
        .until("the counting to stream", |value| {
            texts(value, "assistant") == ["Counting: 1, 2,"]
        })
        .await
        .clone();
    golden
        .command::<SessionsQueue>(
            "queue a follow-up",
            "queue-1",
            json!({ "sessionId": session, "text": "Now count back" }),
        )
        .await;
    golden
        .command::<SessionsCancel>(
            "stop the turn",
            "stop-1",
            json!({ "sessionId": session, "runId": streaming.run_id.clone().unwrap() }),
        )
        .await;
    follower
        .until("the paused queue", |value| {
            idle(value) && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    golden.read_transcript(&session).await;
    golden
        .command::<SessionsQueueResume>(
            "resume the queue",
            "resume-1",
            json!({ "sessionId": session }),
        )
        .await;
    let done = follower
        .until("the queued turn", |value| {
            idle(value) && users(value) == 3 && value.session.queued_messages.is_empty()
        })
        .await
        .clone();
    assert_eq!(
        texts(&done, "user"),
        [
            "Count to five",
            "Continue from where you left off.",
            "Now count back"
        ]
    );
    golden.read_transcript(&session).await;
    golden.read_list().await;
    assert_eq!(
        crate::support::fake::user_texts(&golden.flow.fake.log()),
        [
            "Count to five",
            "Continue from where you left off.",
            "Now count back"
        ]
    );
    assert_golden("sessions", "queue_stop_resume_g7", &golden.recorder);
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_steer_turn_metrics() {
    let mut golden = Golden::start(&["sessions/queue_steer.jsonl"]).await;
    golden.recorder.step("create a Claude session");
    let session = create(&golden.client, "create-1", &golden.project).await;
    let mut follower = Follower::new(&golden.watcher, &session).await;
    golden
        .command::<SessionsSend>(
            "send a turn",
            "send-1",
            json!({ "sessionId": session, "text": "Fix the login bug" }),
        )
        .await;
    follower
        .until("the reply to stream", |value| {
            texts(value, "assistant") == ["Looking at the login code"]
        })
        .await;
    golden
        .command::<SessionsQueue>(
            "queue a follow-up",
            "queue-1",
            json!({ "sessionId": session, "text": "Also cover it with a test" }),
        )
        .await;
    follower
        .until("the steered turn", |value| {
            idle(value)
                && texts(value, "assistant").contains(&"Fixed, with a test.".to_owned())
                && steer_accepted(value, "Also cover it with a test")
        })
        .await;
    golden.read_transcript(&session).await;
    golden.read_list().await;
    let steered: Vec<Value> = crate::support::fake::stdin(&golden.flow.fake.log())
        .into_iter()
        .filter(|line| line["priority"] == "now")
        .collect();
    assert_eq!(steered.len(), 1, "{steered:#?}");
    assert_golden("sessions", "queue_steer_turn_metrics_g7", &golden.recorder);
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_hold() {
    let mut golden = Golden::start(&["sessions/queue_hold.jsonl"]).await;
    golden.recorder.step("make follow-ups wait for the turn");
    queue_follow_ups(&golden.client).await;
    golden.recorder.step("connect the client that holds");
    let holder = golden
        .flow
        .daemon
        .connect_observed(golden.recorder.observer())
        .await;
    golden.recorder.step("create a Claude session");
    let session = create(&holder, "create-1", &golden.project).await;
    let mut follower = Follower::new(&golden.watcher, &session).await;
    golden.recorder.step("send a turn");
    send(&holder, "send-1", &session, "List the files")
        .await
        .unwrap();
    let waiting = follower
        .until("the permission request", |value| {
            value.session.blocks.iter().any(|block| {
                matches!(&**block, Block::Tool(tool)
                    if tool.approval.as_ref().is_some_and(|approval| approval.decided.is_none()))
            })
        })
        .await
        .clone();
    golden.recorder.step("queue a follow-up");
    let later = json!({ "sessionId": session, "text": "Then read the README" });
    command::<SessionsQueue>(&holder, "queue-1", later)
        .await
        .unwrap();
    golden.recorder.step("hold it to edit it");
    let hold = json!({ "sessionId": session, "queueId": "queue-1" });
    command::<SessionsQueueHold>(&holder, "hold-1", hold)
        .await
        .unwrap();
    golden.recorder.step("another client's edit is refused");
    let edit = json!({ "sessionId": session, "queueId": "queue-1", "text": "Mine" });
    command::<SessionsQueueUpdate>(&golden.client, "edit-1", edit)
        .await
        .unwrap_err();
    golden.recorder.step("approve the tool");
    let approval = json!({ "sessionId": session, "runId": waiting.run_id.clone().unwrap(),
        "requestId": "perm_1", "decision": "allow" });
    command::<SessionsApprove>(&holder, "approve-1", approval)
        .await
        .unwrap();
    follower
        .until("the first turn", |value| {
            idle(value) && texts(value, "assistant").contains(&"Two entries.".to_owned())
        })
        .await;
    golden.read_transcript(&session).await;
    drop(holder);
    follower
        .until("the held message's turn", |value| {
            idle(value)
                && texts(value, "assistant").contains(&"It describes the project.".to_owned())
        })
        .await;
    golden.read_transcript(&session).await;
    golden.read_list().await;
    assert_eq!(
        crate::support::fake::user_texts(&golden.flow.fake.log()),
        ["List the files", "Then read the README"]
    );
    assert_golden("sessions", "queue_hold_g7", &golden.recorder);
}
