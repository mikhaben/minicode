use std::collections::BTreeSet;
use std::sync::LazyLock;

use minicode_client::{CallError, RawRequest, Step};
use minicode_kernel::CommandId;
use minicode_protocol::agent::{AgentsActive, AgentsWatching};
use minicode_protocol::automations::AutomationsTopic;
use minicode_protocol::backend::ClientDocumentTopic;
use minicode_protocol::history::FoldersTopic;
use minicode_protocol::jobs::{JobsActiveTopic, JobsFollowTopic, JobsLogTopic};
use minicode_protocol::notifications::NotificationsTopic;
use minicode_protocol::organization::PinsTopic;
use minicode_protocol::presentation::PresentationIntents;
use minicode_protocol::remote_agents::RemoteAgentsActiveTopic;
use minicode_protocol::session_notes::SessionNotesChangedTopic;
use minicode_protocol::sessions::{HostSession, SessionTopic, SessionsListTopic};
use minicode_protocol::terminals::{TerminalTopic, TerminalsTopic};
use minicode_protocol::traits::Topic;
use minicode_protocol::{AppId, ClientKind};
use serde_json::{Value, json};

use super::{Class, METHODS, Record, TOPICS, class_of, schema_names};
use crate::flow::{Flow, Follower, command, create, idle, send};
use crate::support::daemon::TestClient;
use crate::support::pending_approval;
use crate::terminals::{FEATURES, Shell};

const MINIBOT: AppId = AppId::new("minibot");
const BLOB: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const UPLOADING_BLOB: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const AUTOMATION: &str = "minicode-only-automation";
const ARTIFACT: &str = "minicode-only-artifact";
const FOLDER: &str = "minicode-only-folder";
const DOCUMENT: &str = "minicode-only-document";
const SESSION_NOTE: &str = "minicode-only-session-note";
const JOB: &str = "minicode-only-job";
const DUE_AT: i64 = 4_000_000_000_000;

#[derive(Clone, Debug)]
struct Ids {
    project: String,
    cwd: String,
    session: String,
    run: String,
    request: String,
    queue: String,
    objective: String,
    draft: String,
    blob: String,
    terminal: String,
    automation: String,
    artifact: String,
    notification: String,
    folder: String,
    document: String,
    session_note: String,
    job: String,
}

impl Ids {
    fn owned(&self) -> Vec<&str> {
        vec![
            &self.session,
            &self.run,
            &self.request,
            &self.queue,
            &self.objective,
            &self.draft,
            &self.blob,
            &self.terminal,
            &self.automation,
            &self.artifact,
            &self.notification,
            &self.folder,
            &self.document,
            &self.session_note,
            &self.job,
        ]
    }

    fn unknown(&self) -> Ids {
        let like = |id: &str| unknown_like(id);
        Ids {
            project: self.project.clone(),
            cwd: self.cwd.clone(),
            session: like(&self.session),
            run: like(&self.run),
            request: like(&self.request),
            queue: like(&self.queue),
            objective: like(&self.objective),
            draft: like(&self.draft),
            blob: like(&self.blob),
            terminal: like(&self.terminal),
            automation: like(&self.automation),
            artifact: like(&self.artifact),
            notification: like(&self.notification),
            folder: like(&self.folder),
            document: like(&self.document),
            session_note: like(&self.session_note),
            job: like(&self.job),
        }
    }

    fn as_unknown(&self, unknown: &Ids, text: &str) -> String {
        let mut pairs: Vec<(&str, String)> = self
            .owned()
            .into_iter()
            .zip(unknown.owned().into_iter().map(str::to_owned))
            .collect();
        pairs.sort_by_key(|(id, _)| std::cmp::Reverse(id.len()));
        pairs
            .into_iter()
            .fold(text.to_owned(), |text, (id, other)| {
                text.replace(id, &other)
            })
    }
}

fn unknown_like(id: &str) -> String {
    let letters = id.chars().any(|c| c.is_ascii_alphabetic());
    id.chars()
        .map(|c| match c {
            'z' => 'a',
            'Z' => 'A',
            'a'..='y' | 'A'..='Y' => (c as u8 + 1) as char,
            '9' if !letters => '0',
            '0'..='8' if !letters => (c as u8 + 1) as char,
            other => other,
        })
        .collect()
}

fn params(method: &str, ids: &Ids) -> Value {
    let session = ids.session.as_str();
    let reply = json!({ "kind": "skipped" });
    let automation = json!({
        "id": ids.automation, "name": "Probe", "prompt": "Say hello", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": ids.cwd, "workspaceMode": "current",
        "runtimeMode": "supervised", "scheduleKind": "hourly", "minute": 0, "time": "09:00",
        "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": false,
        "triggers": [{ "id": "hourly", "kind": "time", "scheduleKind": "hourly", "minute": 0,
            "time": "09:00", "dayOfWeek": 1 }]
    });
    match method {
        "artifacts.list"
        | "automations.links"
        | "commands.list"
        | "sessions.cancel"
        | "sessions.compact"
        | "sessions.fork"
        | "sessions.queue.resume"
        | "sessions.reset"
        | "sessionNotes.list"
        | "reminders.clear" => {
            json!({ "sessionId": session })
        }
        "checkpoints.fileDiff" => {
            json!({ "sessionId": session, "cwd": ids.cwd, "relative": "README.md" })
        }
        "checkpoints.keep" | "checkpoints.status" | "checkpoints.undo" => {
            json!({ "sessionId": session, "cwd": ids.cwd })
        }
        "folders.assign" => {
            json!({ "projectId": ids.project, "sessionId": session, "folderId": ids.folder })
        }
        "pins.set" => json!({ "sessionId": session, "pinned": true }),
        "reminders.set" => json!({ "sessionId": session, "dueAt": DUE_AT }),
        "sessions.send"
        | "sessions.queue"
        | "sessions.steer"
        | "sessions.draft"
        | "sessions.addObjective"
        | "sessions.editLastTurn" => {
            json!({ "sessionId": session, "text": "hi" })
        }
        "sessions.usageLimit.update" => json!({ "sessionId": session, "dismiss": true }),
        "sessions.approve" => json!({ "sessionId": session, "runId": ids.run,
            "requestId": ids.request, "decision": "allow" }),
        "sessions.answer" => json!({ "sessionId": session, "runId": ids.run,
            "requestId": ids.request, "reply": reply }),
        "sessions.keepQuestionOpen" => {
            json!({ "sessionId": session, "runId": ids.run, "requestId": ids.request })
        }
        "sessions.nativeAgents.stop" => {
            json!({ "sessionId": session, "agentId": "a", "executionId": ids.run })
        }
        "sessions.nativeAgents.message" => json!({ "sessionId": session, "agentId": "a",
            "executionId": ids.run, "intent": "steer", "text": "hi" }),
        "sessions.nativeAgents.approve" => json!({ "sessionId": session, "agentId": "a",
            "executionId": ids.run, "requestId": ids.request, "decision": "allow" }),
        "sessions.nativeAgents.answer" => json!({ "sessionId": session, "agentId": "a",
            "executionId": ids.run, "requestId": ids.request, "reply": reply }),
        "sessions.configure" => {
            json!({ "sessionId": session, "model": "claude:sonnet-5", "runtimeMode": "supervised" })
        }
        "sessions.setAgentMode" => json!({ "sessionId": session, "mode": "off" }),
        "sessions.selectWorktree" => json!({ "sessionId": session, "mode": "current" }),
        "sessions.updateObjective" => {
            json!({ "sessionId": session, "objectiveId": ids.objective, "text": "hi" })
        }
        "sessions.removeObjective" => {
            json!({ "sessionId": session, "objectiveId": ids.objective })
        }
        "sessions.removeDraft" => json!({ "sessionId": session, "draftBlockId": ids.draft }),
        "sessions.queue.update" => {
            json!({ "sessionId": session, "queueId": ids.queue, "text": "hi" })
        }
        "sessions.queue.move"
        | "sessions.queue.remove"
        | "sessions.queue.hold"
        | "sessions.queue.release"
        | "sessions.queue.steer"
        | "sessions.queue.forceSteer" => json!({ "sessionId": session, "queueId": ids.queue }),
        "sessions.undoSend" => json!({ "sessionId": session, "messageId": ids.queue }),
        "sessions.history" => json!({ "sessionId": session, "before": ids.draft, "limit": 1 }),
        "sessions.update" => {
            json!({ "projectId": ids.project, "sessionId": session, "title": "Taken" })
        }
        "sessions.markSeen" | "sessions.delete" => {
            json!({ "projectId": ids.project, "sessionId": session })
        }
        "blobs.read" => json!({ "id": ids.blob, "offset": 0 }),
        "blobs.upload" => json!({ "id": ids.blob, "offset": 1, "size": 2, "data": "Yg==",
            "name": "shot.png", "mimeType": "image/png" }),
        "notes.saveImage" => json!({ "noteId": "probe-note", "blobId": ids.blob }),
        "inbox.media.release" => json!({ "blobId": ids.blob }),
        "terminals.kill" | "terminals.status" => json!({ "terminalId": ids.terminal }),
        "terminals.resize" => json!({ "terminalId": ids.terminal, "cols": 90, "rows": 30 }),
        "automations.delete" | "automations.runNow" | "automations.runs.list" => {
            json!({ "id": ids.automation })
        }
        "automations.dismissFailure" => json!({ "id": ids.automation, "runId": ids.run }),
        "automations.grant" => json!({ "id": ids.automation, "sessionId": session }),
        "automations.markIssueSeen" => json!({ "id": ids.automation, "at": 1 }),
        "automations.upsert" => json!({ "automation": automation, "mustExist": true }),
        "artifacts.get" => json!({ "id": ids.artifact }),
        "sessionNotes.respond" => {
            json!({ "noteId": ids.session_note, "action": "answer", "text": "yes" })
        }
        "sessionNotes.dismiss" => json!({ "noteId": ids.session_note }),
        "notifications.open" => json!({ "id": ids.notification }),
        "notifications.claim" | "notifications.consumeOpen" => {
            json!({ "ids": [ids.notification] })
        }
        "folders.delete" => json!({ "projectId": ids.project, "folderId": ids.folder }),
        "folders.reorder" => json!({ "projectId": ids.project, "folderId": ids.folder,
            "sessionIds": [session], "expectedRevision": 0 }),
        "folders.upsert" => json!({ "folder": { "id": ids.folder, "projectId": ids.project,
            "name": "Probe", "collapsed": false, "sort": 0, "sessionIds": [session] } }),
        "client.document.get" => json!({ "key": ids.document }),
        "client.document.set" => json!({ "key": ids.document, "value": { "probe": true } }),
        "client.document.update" => {
            json!({ "key": ids.document, "entry": "probe", "value": true })
        }
        "sessions.list" => json!({ "projectId": ids.project }),
        "sessions.archive" => json!({ "limit": 25 }),
        "sessions.search" => json!({ "query": "hello", "includeArchived": true, "limit": 80 }),
        "sessions.listLinked" | "reminders.list" => json!({}),
        "jobs.get" | "jobs.stop" | "jobs.log.read" | "jobs.files.list" => {
            json!({ "jobId": ids.job })
        }
        "jobs.files.get" => json!({ "jobId": ids.job, "path": "probe.txt", "offset": 0 }),
        "jobs.started" => json!({ "jobId": ids.job, "pid": 1, "startedAt": "t0" }),
        "jobs.log.append" => json!({ "jobId": ids.job, "offset": 0, "dataBase64": "" }),
        "jobs.finished" => json!({ "jobId": ids.job, "outcome": { "kind": "exited", "code": 0 } }),
        "devices.active" | "jobs.list" | "remoteAgents.list" => json!({}),
        other => panic!("{other} needs a row in ownership/probes.rs's params"),
    }
}

async fn answer(client: &TestClient, method: &str, params: Value, call: &str) -> Value {
    let command = METHOD_COMMANDS.contains(method);
    let answer = client
        .request(RawRequest {
            method: method.to_owned(),
            params,
            command_id: command.then(|| CommandId(format!("{call}-{method}"))),
            env: None,
        })
        .await;
    match answer {
        Ok(value) => json!({ "ok": value }),
        Err(CallError::Server(error)) => json!({ "refused": error }),
        Err(other) => json!({ "failed": other.to_string() }),
    }
}

static METHOD_COMMANDS: LazyLock<BTreeSet<String>> = LazyLock::new(|| {
    super::schema()["methods"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, method)| method["attrs"]["command"] == true)
        .map(|(name, _)| name.clone())
        .collect()
});

fn step<T: Topic>(step: Step<T>) -> Value {
    match step {
        Step::Snapshot { data, .. } => json!({ "snapshot": data }),
        Step::Event { data, .. } => json!({ "event": data }),
        Step::End { reason, error, .. } => json!({ "end": format!("{reason:?}"), "error": error }),
        Step::Bytes { .. } | Step::Replay { .. } => json!("bytes"),
    }
}

async fn opened<T: Topic>(client: &TestClient, params: Value) -> Value {
    let params = serde_json::from_value(params).unwrap();
    match client.subscribe::<T>(params).await {
        Ok(mut subscription) => step(subscription.next().await),
        Err(CallError::Server(error)) => json!({ "refused": error }),
        Err(other) => json!({ "failed": other.to_string() }),
    }
}

async fn topic(client: &TestClient, name: &str, ids: &Ids) -> Value {
    let project = json!({ "projectId": ids.project });
    match name {
        "session" => {
            let params = json!({ "sessionId": ids.session, "view": "full" });
            opened::<SessionTopic>(client, params).await
        }
        "agents.watching" => {
            opened::<AgentsWatching>(client, json!({ "sessionId": ids.session })).await
        }
        "terminal" => opened::<TerminalTopic>(client, json!({ "terminalId": ids.terminal })).await,
        "client.document" => {
            opened::<ClientDocumentTopic>(client, json!({ "key": ids.document })).await
        }
        "automations" => opened::<AutomationsTopic>(client, json!({})).await,
        "terminals" => opened::<TerminalsTopic>(client, json!({})).await,
        "notifications" => opened::<NotificationsTopic>(client, json!({})).await,
        "folders" => opened::<FoldersTopic>(client, project).await,
        "pins" => opened::<PinsTopic>(client, project).await,
        "sessionNotes.changed" => {
            let params = json!({ "sessionId": ids.session });
            opened::<SessionNotesChangedTopic>(client, params).await
        }
        "sessions.list" => opened::<SessionsListTopic>(client, project).await,
        "agents.active" => opened::<AgentsActive>(client, json!({})).await,
        "remoteAgents.active" => opened::<RemoteAgentsActiveTopic>(client, json!({})).await,
        "jobs.active" => opened::<JobsActiveTopic>(client, json!({})).await,
        "jobs.follow" => opened::<JobsFollowTopic>(client, json!({ "jobId": ids.job })).await,
        "jobs.log" => {
            opened::<JobsLogTopic>(client, json!({ "jobId": ids.job, "offset": 0 })).await
        }
        "presentation.intents" => opened::<PresentationIntents>(client, json!({})).await,
        other => panic!("{other} needs a row in ownership/probes.rs's topics"),
    }
}

async fn records(client: &TestClient, states: &[&Ids]) -> Value {
    let mut seen = Vec::new();
    for ids in states {
        seen.push(json!({
            "session": topic(client, "session", ids).await,
            "blob": answer(client, "blobs.read", params("blobs.read", ids), "owner").await,
        }));
    }
    let ids = states[0];
    let mut every = Vec::new();
    for name in [
        "automations",
        "terminals",
        "notifications",
        "folders",
        "pins",
    ] {
        every.push(topic(client, name, ids).await);
    }
    for method in [
        "reminders.list",
        "terminals.status",
        "artifacts.get",
        "client.document.get",
        "sessionNotes.list",
    ] {
        every.push(answer(client, method, params(method, ids), "owner").await);
    }
    json!({ "states": seen, "records": every })
}

fn json_id(value: &HostSession, find: impl Fn(&Value) -> Option<String>) -> String {
    find(&serde_json::to_value(value).unwrap()).expect("the session holds the record")
}

async fn upload(client: &TestClient, id: &str, bytes: &str) {
    let params = json!({ "id": id, "offset": 0, "size": 2, "data": bytes,
        "name": "shot.png", "mimeType": "image/png" });
    let uploaded = answer(client, "blobs.upload", params, "owner").await;
    assert!(uploaded.get("ok").is_some(), "{uploaded}");
}

async fn ok(client: &TestClient, method: &str, params: Value, call: &str) -> Value {
    let answered = answer(client, method, params, call).await;
    answered
        .get("ok")
        .cloned()
        .unwrap_or_else(|| panic!("{method}: {answered}"))
}

async fn minicodes_records(flow: &Flow, minicode: &TestClient) -> (Ids, Ids) {
    let project = flow.open_project(minicode).await;
    let mut notices = minicode
        .subscribe::<NotificationsTopic>(serde_json::from_value(json!({})).unwrap())
        .await
        .unwrap();
    let busy = create(minicode, "create-busy", &project).await;
    let mut waiting = Follower::new(minicode, &busy).await;
    send(minicode, "send-busy", &busy, "List the files")
        .await
        .unwrap();
    let held = waiting
        .until("the permission request", |value| {
            pending_approval(value).is_some()
        })
        .await
        .clone();
    let settled = create(minicode, "create-settled", &project).await;
    let mut follower = Follower::new(minicode, &settled).await;
    send(minicode, "send-settled", &settled, "Say hello")
        .await
        .unwrap();
    follower
        .until("the turn settles with its reply", |value| {
            idle(value)
                && crate::flow::texts(value, "assistant")
                    .last()
                    .map(String::as_str)
                    == Some("Hello, world.")
        })
        .await;
    let request = pending_approval(&held).unwrap();
    let run = held.run_id.clone().unwrap();
    let queue = json!({ "sessionId": busy, "text": "after the approval", "followUp": "queue" });
    command::<minicode_protocol::sessions::SessionsQueue>(minicode, "queue-busy", queue)
        .await
        .unwrap();
    let queued = waiting
        .until("the queued message", |value| {
            serde_json::to_value(value).unwrap()["session"]["queuedMessages"]
                .as_array()
                .is_some_and(|queue| !queue.is_empty())
        })
        .await
        .clone();
    let queue_id = json_id(&queued, |value| {
        value["session"]["queuedMessages"][0]["id"]
            .as_str()
            .map(str::to_owned)
    });
    let objective = json!({ "sessionId": settled, "text": "Keep it short" });
    command::<minicode_protocol::sessions::SessionsAddObjective>(minicode, "objective", objective)
        .await
        .unwrap();
    let draft = json!({ "sessionId": settled, "text": "Unsent" });
    command::<minicode_protocol::sessions::SessionsDraft>(minicode, "draft", draft)
        .await
        .unwrap();
    let marked = follower
        .until("the objective and the draft", |value| {
            let value = serde_json::to_value(value).unwrap();
            value["objectives"]
                .as_array()
                .is_some_and(|objectives| !objectives.is_empty())
                && value["session"]["blocks"]
                    .as_array()
                    .is_some_and(|blocks| blocks.iter().any(|block| block["draft"] == true))
        })
        .await
        .clone();
    let objective = json_id(&marked, |value| {
        value["objectives"][0]["id"].as_str().map(str::to_owned)
    });
    let draft = json_id(&marked, |value| {
        value["session"]["blocks"]
            .as_array()?
            .iter()
            .find(|block| block["draft"] == true)?["id"]
            .as_str()
            .map(str::to_owned)
    });
    upload(minicode, BLOB, "YWI=").await;
    let partial = json!({ "id": UPLOADING_BLOB, "offset": 0, "size": 2, "data": "YQ==",
        "name": "shot.png", "mimeType": "image/png" });
    ok(minicode, "blobs.upload", partial, "owner").await;
    let terminal =
        crate::terminals::create(minicode, "terminal", flow.daemon.sandbox().home()).await;
    let ids = Ids {
        project: project.id.clone(),
        cwd: project.cwd.clone(),
        session: settled.clone(),
        run: format!("{settled}-run"),
        request: format!("{settled}-request"),
        queue: format!("{settled}-queue"),
        objective,
        draft,
        blob: BLOB.to_owned(),
        terminal,
        automation: AUTOMATION.to_owned(),
        artifact: ARTIFACT.to_owned(),
        notification: String::new(),
        folder: FOLDER.to_owned(),
        document: DOCUMENT.to_owned(),
        session_note: SESSION_NOTE.to_owned(),
        job: JOB.to_owned(),
    };
    let upsert = params("automations.upsert", &ids);
    ok(
        minicode,
        "automations.upsert",
        json!({ "automation": upsert["automation"] }),
        "owner",
    )
    .await;
    ok(
        minicode,
        "reminders.set",
        params("reminders.set", &ids),
        "owner",
    )
    .await;
    ok(minicode, "pins.set", params("pins.set", &ids), "owner").await;
    let folder = json!({ "folder": { "id": FOLDER, "projectId": ids.project, "name": "Mine",
        "collapsed": false, "sort": 0, "sessionIds": [settled] } });
    ok(minicode, "folders.upsert", folder, "owner").await;
    ok(
        minicode,
        "client.document.set",
        params("client.document.set", &ids),
        "owner",
    )
    .await;
    let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
    db.execute(
        "INSERT INTO artifacts (id, session_id, kind, title, body, source_cwd, created_at, \
         updated_at) VALUES (?1, ?2, 'document', 'Report', '# Report', NULL, 1, 1)",
        [ARTIFACT, settled.as_str()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO agent_session_notes (id, session_id, kind, text, multi_select, state, \
         created_at) VALUES (?1, ?2, 'question', 'Ship it?', 0, 'open', 1)",
        [SESSION_NOTE, settled.as_str()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO jobs (id, seq, role, app, cwd, title, locks_json, state, owner_pid, \
         owner_started_at, request_fingerprint, created_at, queued_at, updated_at) \
         VALUES (?1, 1, 'local', 'minicode', ?2, 'Probe job', '[]', 'queued', 1, 't0', 'fp', \
         1, 1, 1)",
        [JOB, ids.cwd.as_str()],
    )
    .unwrap();
    let notification = loop {
        let pending = match notices.next().await {
            Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
            other => panic!("the notifications topic went on with {:?}", step(other)),
        };
        let pending = serde_json::to_value(pending).unwrap();
        let found = pending
            .as_array()
            .into_iter()
            .flatten()
            .chain(pending["pending"].as_array().into_iter().flatten())
            .find_map(|notification| notification["id"].as_str().map(str::to_owned));
        if let Some(found) = found {
            break found;
        }
    };
    let settled_ids = Ids {
        notification: notification.clone(),
        ..ids.clone()
    };
    let busy_ids = Ids {
        session: busy,
        run,
        request,
        queue: queue_id,
        blob: UPLOADING_BLOB.to_owned(),
        notification,
        ..ids
    };
    (settled_ids, busy_ids)
}

async fn probe(minibot: &TestClient, name: &str, ids: &Ids, call: &str) -> Option<String> {
    let unknown = ids.unknown();
    let (foreign, absent) = match class_of(METHODS, name) {
        Class::Takes(_) => (
            answer(minibot, name, params(name, ids), &format!("{call}-foreign")).await,
            answer(
                minibot,
                name,
                params(name, &unknown),
                &format!("{call}-absent"),
            )
            .await,
        ),
        _ => return None,
    };
    let foreign = ids.as_unknown(&unknown, &foreign.to_string());
    let absent = absent.to_string();
    (foreign != absent).then(|| {
        format!("{name} [{call}]: another app's record {foreign} / an unknown one {absent}")
    })
}

async fn probe_topic(minibot: &TestClient, name: &str, ids: &Ids, call: &str) -> Option<String> {
    let unknown = ids.unknown();
    let foreign = ids.as_unknown(&unknown, &topic(minibot, name, ids).await.to_string());
    let absent = topic(minibot, name, &unknown).await.to_string();
    (foreign != absent).then(|| {
        format!("topic {name} [{call}]: another app's record {foreign} / an unknown one {absent}")
    })
}

fn reveals(answer: &Value, asked: &Value, ids: &Ids) -> Option<String> {
    let text = answer.to_string();
    let asked = asked.to_string();
    ids.owned()
        .into_iter()
        .filter(|id| !id.is_empty() && !asked.contains(*id))
        .find(|id| text.contains(*id))
        .map(|id| format!("names another app's {id}: {text}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn another_apps_records_answer_as_unknown_ones_on_every_method_and_topic() {
    let shell = Shell::new();
    let env: Vec<(String, String)> = shell.options().env;
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let flow = Flow::with_env(&["flow/approval.jsonl", "flow/turn.jsonl"], &env);
    let features = || {
        let mut features = crate::support::duties(ClientKind::Desktop);
        features.extend(FEATURES.iter().map(|feature| (*feature).to_owned()));
        features
    };
    let minicode = flow
        .daemon
        .connect_as(ClientKind::Desktop, AppId::MINICODE, features())
        .await;
    let minibot = flow
        .daemon
        .connect_as(ClientKind::Desktop, MINIBOT, features())
        .await;
    let (settled, busy) = minicodes_records(&flow, &minicode).await;
    let before = records(&minicode, &[&settled, &busy]).await;
    assert_eq!(
        before["states"][1]["session"]["snapshot"]["value"]["status"], "running",
        "the busy session's turn ended before the probes"
    );
    assert_eq!(
        before["states"][1]["session"]["snapshot"]["value"]["session"]["queuedMessages"][0]["id"],
        busy.queue.as_str(),
        "the busy session's message left its queue before the probes"
    );

    let mut holes = Vec::new();
    let methods = schema_names("methods");
    let topics = schema_names("topics");
    for name in &methods {
        if class_of(METHODS, name) == Class::ListsOwn {
            let asked = params(name, &settled);
            let listed = answer(&minibot, name, asked.clone(), "list").await;
            for ids in [&settled, &busy] {
                holes.extend(reveals(&listed, &asked, ids).map(|hole| format!("{name} {hole}")));
            }
        }
    }
    for name in &topics {
        if class_of(TOPICS, name) == Class::ListsOwn {
            let listed = topic(&minibot, name, &settled).await;
            for ids in [&settled, &busy] {
                holes.extend(
                    reveals(&listed, &json!({}), ids).map(|hole| format!("topic {name} {hole}")),
                );
            }
        }
    }
    for (state, ids) in [("settled", &settled), ("busy", &busy)] {
        for name in &methods {
            holes.extend(probe(&minibot, name, ids, state).await);
        }
        for name in &topics {
            if matches!(class_of(TOPICS, name), Class::Takes(_)) {
                holes.extend(probe_topic(&minibot, name, ids, state).await);
            }
        }
    }
    for name in &methods {
        if matches!(class_of(METHODS, name), Class::WritesOwn(_)) {
            let asked = params(name, &settled);
            let written = answer(&minibot, name, asked.clone(), "own").await;
            for ids in [&settled, &busy] {
                holes.extend(reveals(&written, &asked, ids).map(|hole| format!("{name} {hole}")));
            }
        }
    }
    let after = records(&minicode, &[&settled, &busy]).await;
    assert!(
        holes.is_empty(),
        "{} holes:\n{}",
        holes.len(),
        holes.join("\n")
    );
    assert_eq!(
        after, before,
        "another app's calls changed Minicode's records"
    );
    let taken = METHODS
        .iter()
        .filter(|(_, class)| matches!(class, Class::Takes(_)))
        .count();
    assert!(taken > 60, "{taken} methods take an app's record");
    assert!(
        METHODS
            .iter()
            .any(|(_, class)| *class == Class::Takes(Record::Blob))
    );
}
