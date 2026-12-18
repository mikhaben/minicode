use std::path::{Path, PathBuf};
use std::sync::Arc;

use minicode_client::{CallError, RawRequest, Step};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::automations::AutomationsUpsert;
use minicode_protocol::minibot::{
    MinibotHome, MinibotHomeEnsure, MinibotHomeEnsureParams, MinibotProfile, MinibotProfileTopic,
    MinibotProfileTopicParams, MinibotProfileUpdate, MinibotProfileUpdateParams,
    MinibotSideChatAgent, MinibotTone,
};
use minicode_protocol::sessions::{
    AgentModeSetting, HostSessionSummary, ProjectsList, ProjectsListParams, ProjectsOpen,
    ProjectsOpenParams, RuntimeMode, SessionsConfigure, SessionsCreate, SessionsDelete,
    SessionsListParams, SessionsListSnapshot, SessionsListTopic, SessionsUpdate,
};
use minicode_protocol::{AppId, EndReason, Method};
use serde_json::json;

use crate::flow::{Flow, Follower, command, idle, send};
use crate::support::daemon::{Daemon, TestClient};
use crate::support::fake::Fake;
use crate::support::pause::wait_for;

const MINIBOT: AppId = AppId::new("minibot");
const ARRIVED: &str = "minibot.home.ensure";
const BEFORE_CREATE: &str = "minibot.home.before_create";

fn ensure_params(harness: &str, model: &str) -> MinibotHomeEnsureParams {
    MinibotHomeEnsureParams {
        app: None,
        harness: harness.parse().unwrap(),
        model: model.to_owned(),
        model_settings: None,
        runtime_mode: RuntimeMode::Supervised,
    }
}

async fn ensure(client: &TestClient) -> MinibotHome {
    client
        .call::<MinibotHomeEnsure>(ensure_params("claude", "claude:sonnet-5"))
        .await
        .unwrap()
}

fn refused<T: std::fmt::Debug>(answer: Result<T, CallError>) -> BackendError {
    match answer {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

async fn sessions(client: &TestClient, home: &MinibotHome) -> Vec<HostSessionSummary> {
    let params = SessionsListParams {
        app: None,
        project_id: home.project_id.clone(),
        accept_unchanged: None,
        filter: None,
        known: None,
    };
    let mut list = client.subscribe::<SessionsListTopic>(params).await.unwrap();
    match list.next().await {
        Step::Snapshot {
            data: SessionsListSnapshot::List(data),
            ..
        } => data,
        other => panic!("sessions.list opened with {other:?}"),
    }
}

async fn the_session(client: &TestClient, home: &MinibotHome) -> HostSessionSummary {
    let mut listed = sessions(client, home).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    listed.remove(0)
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a.canonicalize().unwrap() == b.canonicalize().unwrap()
}

fn pause_file(flow: &Flow, point: &str, kind: &str) -> PathBuf {
    flow.daemon
        .sandbox()
        .root()
        .join("pause")
        .join(format!("{point}.{kind}"))
}

async fn reached(flow: &Flow, point: &str) {
    wait_for(&pause_file(flow, point, "reached"), true).await;
}

fn release(flow: &Flow, point: &str) {
    std::fs::write(pause_file(flow, point, "release"), b"").unwrap();
}

async fn release_each(flow: &Flow, point: &str) {
    release(flow, point);
    wait_for(&pause_file(flow, point, "release"), false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_ensures_make_one_session() {
    let flow = Flow::with_env(
        &[],
        &[("MINICODE_TEST_PAUSE", &format!("{ARRIVED},{BEFORE_CREATE}"))],
    );
    let (desktop, phone) = (
        Arc::new(flow.daemon.connect_app(MINIBOT).await),
        Arc::new(flow.daemon.connect_app(MINIBOT).await),
    );
    let spawn = |client: &Arc<TestClient>| {
        let client = Arc::clone(client);
        tokio::spawn(async move { ensure(&client).await })
    };
    let first = spawn(&desktop);
    reached(&flow, ARRIVED).await;
    release_each(&flow, ARRIVED).await;
    reached(&flow, BEFORE_CREATE).await;
    let second = spawn(&phone);
    reached(&flow, ARRIVED).await;
    release_each(&flow, ARRIVED).await;
    release(&flow, BEFORE_CREATE);
    let (first, second) = (first.await.unwrap(), second.await.unwrap());
    assert_eq!(first, second);

    let session = the_session(&desktop, &first).await;
    assert_eq!(session.id, first.session_id);
    assert!(same_folder(
        Path::new(&session.cwd),
        &flow.daemon.data("minibot")
    ));
    assert!(same_folder(Path::new(&first.cwd), Path::new(&session.cwd)));
    assert_eq!(session.agent_mode, Some(AgentModeSetting::Orchestrate));
    assert_eq!(session.title, "Mini");
}

#[tokio::test(flavor = "multi_thread")]
async fn ensure_recreates_a_deleted_home_and_unarchives_an_archived_one() {
    let flow = Flow::start(&[]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let home = ensure(&bot).await;
    let update = json!({ "projectId": home.project_id, "sessionId": home.session_id,
        "archived": true });
    command::<SessionsUpdate>(&bot, "archive-1", update)
        .await
        .unwrap();
    assert!(the_session(&bot, &home).await.archived);

    assert_eq!(ensure(&bot).await, home);
    assert!(!the_session(&bot, &home).await.archived);

    let delete = json!({ "projectId": home.project_id, "sessionId": home.session_id });
    command::<SessionsDelete>(&bot, "delete-1", delete)
        .await
        .unwrap();
    let again = ensure(&bot).await;
    assert_ne!(again.session_id, home.session_id);
    assert_eq!(the_session(&bot, &again).await.id, again.session_id);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pending_reservation_is_replayed() {
    let flow = Flow::start(&[]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let folder = flow.daemon.data("minibot");
    std::fs::create_dir_all(&folder).unwrap();
    let project = bot
        .call::<ProjectsOpen>(ProjectsOpenParams {
            cwd: folder.to_string_lossy().into_owned(),
            app: None,
        })
        .await
        .unwrap();
    let create = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised",
        "presentation": { "title": "Mini" } });
    let interrupted = command::<SessionsCreate>(&bot, "reserved-create", create.clone())
        .await
        .unwrap()
        .session_id;
    {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        db.execute(
            "INSERT INTO minibot_profiles (app, name, shape, color, tone, onboarded, \
             pending_command_id, pending_params, updated_at) \
             VALUES ('minibot', 'Mini', 'squircle', '#3EF0B1', 'warm', 0, 'reserved-create', ?1, 0)",
            [create.to_string()],
        )
        .unwrap();
    }

    let home = ensure(&bot).await;
    assert_eq!(home.session_id, interrupted);
    assert_eq!(the_session(&bot, &home).await.id, interrupted);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_title_stays_the_name_after_onboarding_switches_harness() {
    let flow = Flow::start(&["flow/turn.jsonl"]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let home = bot
        .call::<MinibotHomeEnsure>(ensure_params("codex", "codex:gpt-5"))
        .await
        .unwrap();
    let configure = json!({ "sessionId": home.session_id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    command::<SessionsConfigure>(&bot, "configure-1", configure)
        .await
        .unwrap();
    assert_eq!(the_session(&bot, &home).await.title, "claude");

    bot.call::<MinibotProfileUpdate>(MinibotProfileUpdateParams {
        onboarded: Some(true),
        ..MinibotProfileUpdateParams::default()
    })
    .await
    .unwrap();
    assert_eq!(the_session(&bot, &home).await.title, "Mini");

    let mut follower = Follower::new(&bot, &home.session_id).await;
    send(&bot, "send-1", &home.session_id, "Say hello")
        .await
        .unwrap();
    follower.until("the turn settles", idle).await;
    assert_eq!(follower.value.session.title, "Mini");
}

#[tokio::test(flavor = "multi_thread")]
async fn profile_updates_rewrite_the_instruction_files() {
    let flow = Flow::start(&[]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    ensure(&bot).await;
    let folder = flow.daemon.data("minibot");
    let read = |file: &str| std::fs::read_to_string(folder.join(file)).unwrap();
    assert_eq!(
        read("AGENTS.md"),
        "<!-- MiniBot writes this file from its settings; edits here are replaced. -->\n# Mini\n\n\
         You are Mini, the user's personal assistant on this machine.\n\
         Be friendly and conversational, and still get to the point.\n"
    );
    assert_eq!(read("CLAUDE.md"), read("AGENTS.md"));

    let profile = bot
        .call::<MinibotProfileUpdate>(MinibotProfileUpdateParams {
            name: Some("Ada".into()),
            tone: Some(MinibotTone::Thorough),
            ..MinibotProfileUpdateParams::default()
        })
        .await
        .unwrap();
    assert_eq!(profile.name, "Ada");
    let text = read("AGENTS.md");
    assert!(
        text.contains("# Ada\n\nYou are Ada, the user's personal assistant on this machine.\n")
            && text.ends_with("Explain your reasoning and cover the details the user may need.\n"),
        "{text}"
    );
    assert_eq!(read("CLAUDE.md"), text);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_app_is_refused() {
    let flow = Flow::start(&[]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let mut topic = bot
        .subscribe::<MinibotProfileTopic>(MinibotProfileTopicParams::default())
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = topic.next().await else {
        panic!("expected the profile snapshot");
    };
    assert_eq!(
        (
            data.name.as_str(),
            data.shape.as_str(),
            data.color.as_str(),
            data.tone,
            data.onboarded,
            data.home,
            data.updated_at
        ),
        (
            "Mini",
            "squircle",
            "#3EF0B1",
            MinibotTone::Warm,
            false,
            None,
            0
        )
    );
    bot.call::<MinibotProfileUpdate>(MinibotProfileUpdateParams {
        color: Some("#112233".into()),
        ..MinibotProfileUpdateParams::default()
    })
    .await
    .unwrap();
    let Step::Event { data, .. } = topic.next().await else {
        panic!("expected the changed profile");
    };
    assert_eq!(data.color, "#112233");

    let minicode = flow.daemon.connect().await;
    let refusals = [
        refused(
            minicode
                .call::<MinibotHomeEnsure>(ensure_params("claude", "claude:sonnet-5"))
                .await,
        ),
        refused(
            minicode
                .call::<MinibotProfileUpdate>(MinibotProfileUpdateParams::default())
                .await,
        ),
    ];
    for error in refusals {
        assert_eq!(error.code, ErrorCode::Forbidden, "{error:?}");
        assert_eq!(error.reason.as_deref(), Some("minibot_app_only"));
        assert!(error.message.contains("acts for minicode"), "{error:?}");
    }
    let mut foreign = minicode
        .subscribe::<MinibotProfileTopic>(MinibotProfileTopicParams::default())
        .await
        .unwrap();
    assert!(
        matches!(
            foreign.next().await,
            Step::End {
                reason: EndReason::Failed,
                ..
            }
        ),
        "another app's subscription ends at its open"
    );
    assert!(!flow.daemon.data("minibot").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_home_project_is_listed_for_minibot() {
    let flow = Flow::start(&[]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let home = ensure(&bot).await;
    let projects = bot
        .call::<ProjectsList>(ProjectsListParams::default())
        .await
        .unwrap();
    let project = projects
        .iter()
        .find(|project| project.id == home.project_id)
        .unwrap_or_else(|| panic!("{projects:?}"));
    assert!(!project.unlisted, "{project:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_instruction_file_saves_nothing() {
    let flow = Flow::start(&[]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    ensure(&bot).await;
    let blocked = flow.daemon.data("minibot/CLAUDE.md");
    std::fs::remove_file(&blocked).unwrap();
    std::fs::create_dir(&blocked).unwrap();
    std::fs::write(blocked.join("kept"), b"").unwrap();
    let profile = || async {
        let mut topic = bot
            .subscribe::<MinibotProfileTopic>(MinibotProfileTopicParams::default())
            .await
            .unwrap();
        match topic.next().await {
            Step::Snapshot { data, .. } => (data, topic),
            other => panic!("expected the profile snapshot, got {other:?}"),
        }
    };
    let (before, mut topic) = profile().await;
    let onboarding = MinibotProfileUpdateParams {
        name: Some("Ada".into()),
        tone: Some(MinibotTone::Brief),
        onboarded: Some(true),
        ..MinibotProfileUpdateParams::default()
    };

    let error = refused(bot.call::<MinibotProfileUpdate>(onboarding.clone()).await);
    assert_eq!(error.code, ErrorCode::Internal, "{error:?}");
    assert!(
        error.message.contains(&blocked.display().to_string()),
        "{error:?}"
    );
    let (after, _) = profile().await;
    assert_eq!(after, before);
    assert!(!after.onboarded);

    std::fs::remove_dir_all(&blocked).unwrap();
    let done = bot
        .call::<MinibotProfileUpdate>(MinibotProfileUpdateParams {
            color: Some("#112233".into()),
            ..onboarding
        })
        .await
        .unwrap();
    assert!(done.onboarded);
    let Step::Event { data, .. } = topic.next().await else {
        panic!("expected the onboarded profile");
    };
    assert_eq!(data, done, "the failed update woke the topic");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_home_cwd_is_the_projects_through_a_linked_data_dir() {
    let fake = Fake::claude(&[]);
    let mut daemon = Daemon::new(fake.options());
    daemon.link_data_parent();
    daemon.launch();
    let bot = daemon.connect_app(MINIBOT).await;

    let home = ensure(&bot).await;
    let projects = bot
        .call::<ProjectsList>(ProjectsListParams::default())
        .await
        .unwrap();
    let project = projects
        .iter()
        .find(|project| project.id == home.project_id)
        .unwrap_or_else(|| panic!("{projects:?}"));
    assert_eq!(home.cwd, project.cwd);
    assert_ne!(home.cwd, daemon.data("minibot").to_string_lossy());
    let mut topic = bot
        .subscribe::<MinibotProfileTopic>(MinibotProfileTopicParams::default())
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = topic.next().await else {
        panic!("expected the profile snapshot");
    };
    assert_eq!(data.home.as_ref(), Some(&home));

    let routine = json!({
        "id": "morning", "name": "Morning", "prompt": "Plan my day", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": home.cwd, "workspaceMode": "current",
        "runtimeMode": "supervised", "scheduleKind": "daily", "minute": 0, "time": "09:00",
        "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": false,
        "triggers": [{ "id": "daily", "kind": "time", "scheduleKind": "daily", "minute": 0,
            "time": "09:00", "dayOfWeek": 1 }],
        "targetSessionId": home.session_id,
    });
    bot.request(RawRequest {
        method: AutomationsUpsert::NAME.to_owned(),
        params: json!({ "automation": routine }),
        command_id: None,
        env: None,
    })
    .await
    .unwrap();
}

fn keep_in_mind(text: &str) -> MinibotProfileUpdateParams {
    MinibotProfileUpdateParams {
        keep_in_mind: Some(text.to_owned()),
        ..MinibotProfileUpdateParams::default()
    }
}

async fn served_profile(client: &TestClient) -> MinibotProfile {
    let mut topic = client
        .subscribe::<MinibotProfileTopic>(MinibotProfileTopicParams::default())
        .await
        .unwrap();
    match topic.next().await {
        Step::Snapshot { data, .. } => data,
        other => panic!("expected the profile snapshot, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn profile_fifos_and_their_symlinks_are_ignored_and_updates_recover() {
    use crate::support::daemon::DAEMON_WAIT;
    let flow = Flow::start(&[]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    ensure(&bot).await;
    let folder = flow.daemon.data("minibot/.minibot");
    std::fs::create_dir_all(&folder).unwrap();
    for name in ["keep-in-mind.md", "side-chat-agent.json"] {
        for symlink in [false, true] {
            let path = folder.join(name);
            let fifo = folder.join("pipe");
            minicode_platform::fs::test_fifo(flow.daemon.sandbox().root(), &fifo).unwrap();
            if symlink {
                std::os::unix::fs::symlink(&fifo, &path).unwrap();
            } else {
                std::fs::rename(&fifo, &path).unwrap();
            }
            let profile = tokio::time::timeout(DAEMON_WAIT, served_profile(&bot))
                .await
                .expect("profile must not block on a FIFO");
            assert!(profile.keep_in_mind.is_empty());
            assert!(profile.side_chat_agent.is_none());
            tokio::time::timeout(DAEMON_WAIT, ensure(&bot))
                .await
                .expect("ensure must not block on a FIFO");
            std::fs::remove_file(path).unwrap();
            if symlink {
                std::fs::remove_file(fifo).unwrap();
            }
        }
    }
    crate::support::logs::wait_in_folder(
        &flow.daemon.data("logs"),
        "minibot.profile_file",
        |record| record["error_kind"] == "file.not_regular",
    );
    let regular = folder.join("regular.md");
    std::fs::write(&regular, b"linked\xff").unwrap();
    std::os::unix::fs::symlink(&regular, folder.join("keep-in-mind.md")).unwrap();
    assert_eq!(served_profile(&bot).await.keep_in_mind, "linked\u{fffd}");
    let profile = bot
        .call::<MinibotProfileUpdate>(keep_in_mind("valid again"))
        .await
        .unwrap();
    assert_eq!(profile.keep_in_mind, "valid again");
    ensure(&bot).await;
    assert_eq!(served_profile(&bot).await.keep_in_mind, "valid again");
}

#[tokio::test(flavor = "multi_thread")]
async fn keep_in_mind_stays_in_the_instruction_files() {
    let flow = Flow::start(&[]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    ensure(&bot).await;
    let folder = flow.daemon.data("minibot");
    let read = |file: &str| std::fs::read_to_string(folder.join(file)).unwrap();
    let plain = read("AGENTS.md");
    assert_eq!(served_profile(&bot).await.keep_in_mind, "");
    let section = "\n## Always keep in mind\n\nCall me Robin\n";

    let profile = bot
        .call::<MinibotProfileUpdate>(keep_in_mind("Call me Robin"))
        .await
        .unwrap();
    assert_eq!(profile.keep_in_mind, "Call me Robin");
    assert_eq!(served_profile(&bot).await, profile);
    assert_eq!(read("AGENTS.md"), format!("{plain}{section}"));
    assert_eq!(read("CLAUDE.md"), read("AGENTS.md"));
    assert_eq!(read(".minibot/keep-in-mind.md"), "Call me Robin");

    ensure(&bot).await;
    assert_eq!(read("AGENTS.md"), format!("{plain}{section}"));
    assert_eq!(read("CLAUDE.md"), read("AGENTS.md"));

    bot.call::<MinibotProfileUpdate>(MinibotProfileUpdateParams {
        name: Some("Ada".into()),
        tone: Some(MinibotTone::Thorough),
        ..MinibotProfileUpdateParams::default()
    })
    .await
    .unwrap();
    let text = read("AGENTS.md");
    println!("AGENTS.md after keepInMind, ensure, and a name and tone change:\n{text}");
    assert!(
        text.contains("# Ada\n") && text.ends_with(section),
        "{text}"
    );
    assert_eq!(text.matches("## Always keep in mind").count(), 1, "{text}");
    assert_eq!(read("CLAUDE.md"), text);

    let cleared = bot
        .call::<MinibotProfileUpdate>(keep_in_mind(""))
        .await
        .unwrap();
    assert_eq!(cleared.keep_in_mind, "");
    let text = read("AGENTS.md");
    assert!(!text.contains("Always keep in mind"), "{text}");
    assert_eq!(read("CLAUDE.md"), text);
    assert!(!folder.join(".minibot/keep-in-mind.md").exists());
    ensure(&bot).await;
    assert_eq!(read("AGENTS.md"), text);
}

#[tokio::test(flavor = "multi_thread")]
async fn keep_in_mind_is_limited_on_write_and_read_lossily() {
    let flow = Flow::start(&[]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    ensure(&bot).await;
    let folder = flow.daemon.data("minibot");
    let plain = std::fs::read_to_string(folder.join("AGENTS.md")).unwrap();

    let accented = "\u{e9}".repeat(4000);
    let fits = bot
        .call::<MinibotProfileUpdate>(keep_in_mind(&format!("{accented}\n\n")))
        .await
        .unwrap();
    assert_eq!(fits.keep_in_mind, accented);
    let error = refused(
        bot.call::<MinibotProfileUpdate>(keep_in_mind(&"x".repeat(4001)))
            .await,
    );
    assert_eq!(error.code, ErrorCode::LimitExceeded, "{error:?}");
    assert!(
        error
            .message
            .ends_with("minibot_keep_in_mind_chars=4000, asked for 4001"),
        "{error:?}"
    );
    let error = refused(bot.call::<MinibotProfileUpdate>(keep_in_mind("a\0b")).await);
    assert_eq!(error.code, ErrorCode::BadRequest, "{error:?}");
    assert_eq!(error.reason.as_deref(), Some("invalid_params"));
    assert_eq!(served_profile(&bot).await.keep_in_mind, accented);

    std::fs::write(
        folder.join(".minibot/keep-in-mind.md"),
        b"Call me \xffRobin",
    )
    .unwrap();
    assert_eq!(
        served_profile(&bot).await.keep_in_mind,
        "Call me \u{fffd}Robin"
    );
    ensure(&bot).await;
    assert_eq!(
        std::fs::read_to_string(folder.join("AGENTS.md")).unwrap(),
        format!("{plain}\n## Always keep in mind\n\nCall me \u{fffd}Robin\n")
    );
}

fn side_chat_agent(agent: Option<MinibotSideChatAgent>) -> MinibotProfileUpdateParams {
    MinibotProfileUpdateParams {
        side_chat_agent: Some(agent),
        ..MinibotProfileUpdateParams::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_side_chat_agent_is_stored_until_cleared() {
    let flow = Flow::start(&[]);
    let bot = flow.daemon.connect_app(MINIBOT).await;
    ensure(&bot).await;
    let file = flow
        .daemon
        .data("minibot")
        .join(".minibot/side-chat-agent.json");
    assert_eq!(served_profile(&bot).await.side_chat_agent, None);

    let agent = MinibotSideChatAgent {
        harness: "codex".parse().unwrap(),
        model: "gpt-5.4".into(),
        model_settings: [("effort".to_owned(), "high".to_owned())].into(),
    };
    let profile = bot
        .call::<MinibotProfileUpdate>(side_chat_agent(Some(agent.clone())))
        .await
        .unwrap();
    assert_eq!(profile.side_chat_agent.as_ref(), Some(&agent));
    assert_eq!(served_profile(&bot).await, profile);
    assert!(file.is_file());

    bot.call::<MinibotProfileUpdate>(MinibotProfileUpdateParams {
        name: Some("Ada".into()),
        ..MinibotProfileUpdateParams::default()
    })
    .await
    .unwrap();
    ensure(&bot).await;
    assert_eq!(
        served_profile(&bot).await.side_chat_agent.as_ref(),
        Some(&agent)
    );

    let error = refused(
        bot.call::<MinibotProfileUpdate>(side_chat_agent(Some(MinibotSideChatAgent {
            model: "x".repeat(201),
            ..agent.clone()
        })))
        .await,
    );
    assert_eq!(error.code, ErrorCode::LimitExceeded, "{error:?}");
    assert!(
        error.message.ends_with("model_chars=200, asked for 201"),
        "{error:?}"
    );
    let error = refused(
        bot.call::<MinibotProfileUpdate>(side_chat_agent(Some(MinibotSideChatAgent {
            model_settings: [("reasoning-effort".to_owned(), "high".to_owned())].into(),
            ..agent.clone()
        })))
        .await,
    );
    assert_eq!(error.reason.as_deref(), Some("invalid_params"), "{error:?}");
    assert_eq!(
        served_profile(&bot).await.side_chat_agent.as_ref(),
        Some(&agent)
    );

    let cleared = bot
        .call::<MinibotProfileUpdate>(side_chat_agent(None))
        .await
        .unwrap();
    assert_eq!(cleared.side_chat_agent, None);
    assert!(!file.exists());

    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"{\"harness\":").unwrap();
    let profile = served_profile(&bot).await;
    assert_eq!(
        (profile.name.as_str(), profile.side_chat_agent),
        ("Ada", None)
    );
}
