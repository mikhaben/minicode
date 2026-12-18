use minicode_client::Step;
use minicode_protocol::HarnessId;
use minicode_protocol::accounts::{
    AccountProvider, AccountsKeepAlive, AccountsKeepAliveParams, AccountsSignInCancel,
    AccountsSignInCancelParams, AccountsSignInCode, AccountsSignInCodeParams, AccountsSignInStart,
    AccountsSignInStartParams, AccountsSignInTopic, AccountsSignInTopicParams, SignInFlow,
    SignInProgress, SignInState,
};
use minicode_protocol::accounts::{
    AccountsForget, AccountsForgetParams, AccountsPark, AccountsParkParams,
};
use minicode_protocol::backend::NoParams;
use minicode_protocol::sessions::{
    HostModelCatalog, ModelsChangedTopic, ModelsList, ModelsListParams, SessionsCreate,
};
use serde_json::json;

use crate::support::daemon::{
    DAEMON_WAIT, Daemon, DaemonOptions, TestClient, TestSubscription, wait_for_file,
};
use crate::support::fake::Fake;

pub(super) const CODE: &str = "4/0synthetic-code";

const EXCHANGING: &str = "antigravity.exchanging";

pub(crate) const GOOGLE_CODE_SCENARIOS: [&str; 3] = [
    "antigravity/22-signin-methods.jsonl",
    "antigravity/23-signin-login.jsonl",
    "antigravity/24-signin-check.jsonl",
];

pub(crate) async fn sign_in_google(client: &TestClient) {
    super::signin::managing_seen_by(client, AccountProvider::Antigravity).await;
    let started = client
        .call::<AccountsSignInStart>(AccountsSignInStartParams {
            provider: AccountProvider::Antigravity,
            flow: SignInFlow::Code,
            account_id: None,
        })
        .await
        .unwrap();
    linked(client).await;
    client
        .call::<AccountsSignInCode>(AccountsSignInCodeParams {
            signin_id: started.signin_id,
            code: CODE.into(),
        })
        .await
        .unwrap();
    assert_eq!(ended(client).await.state, SignInState::Succeeded);
}

pub(super) fn agy(scenarios: &[&str]) -> (Daemon, Fake) {
    agy_with(scenarios, &[])
}

fn agy_with(scenarios: &[&str], env: &[(&str, &str)]) -> (Daemon, Fake) {
    let paths: Vec<String> = scenarios
        .iter()
        .map(|name| format!("antigravity/{name}.jsonl"))
        .collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let fake = Fake::new("agy", &paths);
    let mut options = fake.options();
    options.env.extend(
        env.iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
    );
    (Daemon::start(DaemonOptions { env: options.env }), fake)
}

pub(super) async fn linked(client: &TestClient) -> String {
    progress_until(client, |progress| progress.url.is_some())
        .await
        .url
        .expect("a sign-in link")
}

pub(super) async fn ended(client: &TestClient) -> SignInProgress {
    progress_until(client, |progress| {
        !matches!(
            progress.state,
            SignInState::Waiting | SignInState::Exchanging | SignInState::Adopting
        )
    })
    .await
}

async fn progress_until(
    client: &TestClient,
    done: impl Fn(&SignInProgress) -> bool,
) -> SignInProgress {
    let mut topic = client
        .subscribe::<AccountsSignInTopic>(AccountsSignInTopicParams {
            provider: AccountProvider::Antigravity,
        })
        .await
        .unwrap();
    loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = topic.next().await else {
            panic!("the sign-in topic sent something else");
        };
        if let Some(progress) = data
            && done(&progress)
        {
            return progress;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paired_phone_signs_agy_in_with_the_code_its_page_shows() {
    let (daemon, fake) = agy(&["22-signin-methods", "23-signin-login", "24-signin-check"]);
    let desktop = daemon.connect().await;
    super::signin::managing_seen_by(&desktop, AccountProvider::Antigravity).await;
    let mut phone = crate::transport::auth::paired_mobile(&daemon, "phone-agy").await;
    phone
        .send(&crate::transport::req(
            1,
            "accounts.signin.start",
            json!({ "provider": "antigravity", "flow": "code" }),
            None,
        ))
        .await;
    let started: SignInProgress = serde_json::from_value(phone.res(1).await.0.unwrap()).unwrap();
    assert_eq!(started.state, SignInState::Waiting);
    assert_eq!(
        started.url, None,
        "start answers before agy prints its link"
    );
    assert!(
        linked(&desktop)
            .await
            .starts_with("https://accounts.google.com/o/oauth2/auth?")
    );
    phone
        .send(&crate::transport::req(
            2,
            "accounts.signin.code",
            json!({ "signinId": started.signin_id, "code": "not a code" }),
            None,
        ))
        .await;
    let malformed = phone.res(2).await.0.unwrap_err();
    assert_eq!(malformed.reason.as_deref(), Some("code_malformed"));
    assert!(!malformed.message.contains("not a code"));
    phone
        .send(&crate::transport::req(
            4,
            "accounts.signin.code",
            json!({ "signinId": started.signin_id, "code": format!("https://antigravity.google/oauth-callback?code={CODE}&state=another-sign-in") }),
            None,
        ))
        .await;
    let foreign = phone.res(4).await.0.unwrap_err();
    assert_eq!(foreign.reason.as_deref(), Some("state_mismatch"));
    phone
        .send(&crate::transport::req(
            3,
            "accounts.signin.code",
            json!({ "signinId": started.signin_id, "code": format!(" {CODE} ") }),
            None,
        ))
        .await;
    let sent: SignInProgress = serde_json::from_value(phone.res(3).await.0.unwrap()).unwrap();
    assert_eq!(sent.state, SignInState::Exchanging);
    let last = ended(&desktop).await;
    assert_eq!(last.state, SignInState::Succeeded, "{last:?}");
    assert_eq!(last.signin_id, started.signin_id);
    let starts = fake.starts();
    assert_eq!(starts.len(), 3, "methods, login, then the ACP check");
    assert_eq!(starts[1].args, ["acp", "--login"]);
    let gemini = daemon.sandbox().home().join(".gemini");
    let landed = std::fs::read_to_string(gemini.join("antigravity-cli/antigravity-oauth-token"))
        .expect("the signed-in Google login is active in agy's native folder");
    assert!(landed.contains("agy-synthetic-access"), "{landed}");
    assert_eq!(
        files_holding(&daemon.data_dir(), CODE.as_bytes()),
        Vec::<std::path::PathBuf>::new(),
        "the daemon never stores or logs the code"
    );
}

fn files_holding(dir: &std::path::Path, needle: &[u8]) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .flat_map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                files_holding(&path, needle)
            } else {
                std::fs::read(&path)
                    .ok()
                    .filter(|bytes| bytes.windows(needle.len()).any(|window| window == needle))
                    .map(|_| vec![path])
                    .unwrap_or_default()
            }
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_stops_agys_login_and_a_second_start_waits_for_it() {
    let (daemon, fake) = agy(&["22-signin-methods", "25-signin-login-held"]);
    let client = daemon.connect().await;
    super::signin::managing_seen_by(&client, AccountProvider::Antigravity).await;
    let start = AccountsSignInStartParams {
        provider: AccountProvider::Antigravity,
        flow: SignInFlow::Code,
        account_id: None,
    };
    let started = client
        .call::<AccountsSignInStart>(start.clone())
        .await
        .unwrap();
    linked(&client).await;
    let second = client.call::<AccountsSignInStart>(start).await.unwrap_err();
    assert!(
        format!("{second:?}").contains("signin_running"),
        "{second:?}"
    );
    client
        .call::<AccountsSignInCancel>(AccountsSignInCancelParams {
            signin_id: started.signin_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(ended(&client).await.state, SignInState::Cancelled);
    let starts = fake.starts();
    assert_eq!(starts.len(), 2, "no ACP check after a cancel");
    let alive = std::process::Command::new("/bin/kill")
        .args(["-0", &starts[1].pid.to_string()])
        .status()
        .unwrap();
    assert!(!alive.success(), "agy --login was stopped");
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_refuses_device_flow_and_keep_alive_runs_cleanly() {
    let daemon = Daemon::start(Default::default());
    let client = daemon.connect().await;
    let refused = client
        .call::<AccountsSignInStart>(AccountsSignInStartParams {
            provider: AccountProvider::Antigravity,
            flow: SignInFlow::Device,
            account_id: None,
        })
        .await
        .unwrap_err();
    assert!(
        format!("{refused:?}").contains("flow_unsupported"),
        "{refused:?}"
    );
    super::signin::managing_seen_by(&client, AccountProvider::Antigravity).await;
    let pool = client
        .call::<AccountsKeepAlive>(AccountsKeepAliveParams {
            provider: AccountProvider::Antigravity,
        })
        .await
        .unwrap();
    assert!(pool.accounts.is_empty(), "{pool:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn agy_sign_in_refuses_an_unmanaged_daemon_and_an_unknown_account_before_agy_starts() {
    let (daemon, fake) = agy(&["22-signin-methods", "25-signin-login-held"]);
    let client = daemon.connect().await;
    let start = |account_id: Option<&str>| AccountsSignInStartParams {
        provider: AccountProvider::Antigravity,
        flow: SignInFlow::Code,
        account_id: account_id.map(str::to_owned),
    };
    let unmanaged = client
        .call::<AccountsSignInStart>(start(None))
        .await
        .unwrap_err();
    assert!(
        format!("{unmanaged:?}").contains("credentials_unmanaged"),
        "{unmanaged:?}"
    );
    super::signin::managing_seen_by(&client, AccountProvider::Antigravity).await;
    let unknown = client
        .call::<AccountsSignInStart>(start(Some("no-such-account")))
        .await
        .unwrap_err();
    assert!(
        format!("{unknown:?}").contains("unknown_account"),
        "{unknown:?}"
    );
    assert!(fake.starts().is_empty(), "{:?}", fake.starts());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_after_the_code_was_sent_is_refused_and_the_sign_in_completes() {
    let (daemon, _fake) = agy_with(
        &[
            "22-signin-methods",
            "35-signin-login-exchanging",
            "24-signin-check",
        ],
        &[("MINICODE_TEST_PAUSE", EXCHANGING)],
    );
    let client = daemon.connect().await;
    super::signin::managing_seen_by(&client, AccountProvider::Antigravity).await;
    let started = client
        .call::<AccountsSignInStart>(AccountsSignInStartParams {
            provider: AccountProvider::Antigravity,
            flow: SignInFlow::Code,
            account_id: None,
        })
        .await
        .unwrap();
    linked(&client).await;
    let sent = client
        .call::<minicode_protocol::accounts::AccountsSignInCode>(
            minicode_protocol::accounts::AccountsSignInCodeParams {
                signin_id: started.signin_id.clone(),
                code: CODE.into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(sent.state, SignInState::Exchanging);
    let pause = daemon.sandbox().root().join("pause");
    wait_for_file(&pause.join(format!("{EXCHANGING}.reached")));
    let refused = client
        .call::<AccountsSignInCancel>(AccountsSignInCancelParams {
            signin_id: started.signin_id.clone(),
        })
        .await
        .unwrap_err();
    assert!(
        format!("{refused:?}").contains("signin_committing"),
        "{refused:?}"
    );
    std::fs::write(pause.join(format!("{EXCHANGING}.release")), b"").unwrap();
    assert_eq!(ended(&client).await.state, SignInState::Succeeded);
}

#[tokio::test(flavor = "multi_thread")]
async fn agy_ending_its_login_before_the_code_fails_the_sign_in_on_its_own() {
    let (daemon, _fake) = agy(&["22-signin-methods", "34-signin-login-exits"]);
    let client = daemon.connect().await;
    super::signin::managing_seen_by(&client, AccountProvider::Antigravity).await;
    client
        .call::<AccountsSignInStart>(AccountsSignInStartParams {
            provider: AccountProvider::Antigravity,
            flow: SignInFlow::Code,
            account_id: None,
        })
        .await
        .unwrap();
    let last = ended(&client).await;
    assert_eq!(last.state, SignInState::Failed, "{last:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_before_the_link_arrives_leaves_no_agy_running() {
    let (daemon, fake) = agy(&["22-signin-methods", "25-signin-login-held"]);
    let client = daemon.connect().await;
    super::signin::managing_seen_by(&client, AccountProvider::Antigravity).await;
    let started = client
        .call::<AccountsSignInStart>(AccountsSignInStartParams {
            provider: AccountProvider::Antigravity,
            flow: SignInFlow::Code,
            account_id: None,
        })
        .await
        .unwrap();
    assert_eq!(started.url, None);
    client
        .call::<AccountsSignInCancel>(AccountsSignInCancelParams {
            signin_id: started.signin_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(ended(&client).await.state, SignInState::Cancelled);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    for start in fake.starts() {
        while minicode_testkit::contract::process_alive(start.pid)
            .await
            .unwrap()
        {
            assert!(
                std::time::Instant::now() < deadline,
                "{:?} was left running",
                start.args
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
}

fn renamed_catalog(fake: &Fake, start: usize, name: &str) {
    let path = fake.catalog_path(start);
    let scenario = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, scenario.replace("Gemini 3.5 Flash", name)).unwrap();
}

async fn agy_models(client: &TestClient) -> HostModelCatalog {
    client
        .call::<ModelsList>(ModelsListParams {
            project_id: None,
            harnesses: Some(vec![HarnessId::new("antigravity")]),
        })
        .await
        .unwrap()
}

fn has_agy_model(listed: &HostModelCatalog, name: &str) -> bool {
    listed.errors.is_empty()
        && listed
            .models
            .get(&HarnessId::new("antigravity"))
            .is_some_and(|models| models.iter().any(|model| model.name == name))
}

async fn agy_models_changed(changes: &mut TestSubscription<ModelsChangedTopic>) {
    tokio::time::timeout(DAEMON_WAIT, async {
        loop {
            let event = changes.next().await;
            let Step::Event { data, .. } = event else {
                panic!("expected model changes, got {event:?}");
            };
            if data.harnesses.contains(&HarnessId::new("antigravity")) {
                break;
            }
        }
    })
    .await
    .expect("the account change must publish models.changed for agy without a refresh tick");
}

#[tokio::test(flavor = "multi_thread")]
async fn agys_models_are_listed_again_after_sign_in_and_park() {
    let fake = Fake::new(
        "agy",
        &[
            "antigravity/22-signin-methods.jsonl",
            "antigravity/23-signin-login.jsonl",
            "antigravity/24-signin-check.jsonl",
        ],
    )
    .with_catalogs(&[
        "antigravity/11-catalog.jsonl",
        "antigravity/11-catalog.jsonl",
        "antigravity/11-catalog.jsonl",
    ]);
    renamed_catalog(&fake, 2, "Signed in to Flash");
    renamed_catalog(&fake, 3, "Parked Flash");
    let daemon = Daemon::start(DaemonOptions {
        env: fake.options().env,
    });
    let client = daemon.connect().await;
    super::signin::managing_seen_by(&client, AccountProvider::Antigravity).await;
    let first = agy_models(&client).await;
    assert!(has_agy_model(&first, "Gemini 3.5 Flash"), "{first:?}");
    let mut changes = client
        .subscribe::<ModelsChangedTopic>(NoParams {})
        .await
        .unwrap();
    assert!(matches!(changes.next().await, Step::Snapshot { .. }));
    let started = client
        .call::<AccountsSignInStart>(AccountsSignInStartParams {
            provider: AccountProvider::Antigravity,
            flow: SignInFlow::Code,
            account_id: None,
        })
        .await
        .unwrap();
    linked(&client).await;
    client
        .call::<AccountsSignInCode>(AccountsSignInCodeParams {
            signin_id: started.signin_id,
            code: CODE.into(),
        })
        .await
        .unwrap();
    let progress = ended(&client).await;
    assert_eq!(progress.state, SignInState::Succeeded);
    assert!(
        progress.account_id.is_some() && progress.error.is_none() && progress.reason.is_none(),
        "{progress:?}"
    );
    agy_models_changed(&mut changes).await;
    let listed = agy_models(&client).await;
    assert!(has_agy_model(&listed, "Signed in to Flash"), "{listed:?}");
    client
        .call::<AccountsPark>(AccountsParkParams {
            provider: AccountProvider::Antigravity,
            place_id: "default".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap();
    agy_models_changed(&mut changes).await;
    let parked = agy_models(&client).await;
    assert!(has_agy_model(&parked, "Parked Flash"), "{parked:?}");
    let catalogs = fake.catalog_starts();
    assert_eq!(catalogs.len(), 3);
    assert_eq!(catalogs[2].args, ["acp"]);
}

fn google_fake(after_sign_in: &[&str]) -> Fake {
    let [methods, login, check] = GOOGLE_CODE_SCENARIOS;
    let mut scenarios = vec![
        methods,
        login,
        check,
        "antigravity/42-fallback-target.jsonl",
    ];
    scenarios.extend_from_slice(after_sign_in);
    Fake::new("agy", &scenarios).with_catalog("antigravity/11-catalog.jsonl")
}

async fn first_google_turn(
    fake: Fake,
    options: DaemonOptions,
) -> (crate::flow::Flow, TestClient, String, crate::flow::Follower) {
    use crate::flow::{Flow, Follower, command, idle, send, texts};

    let daemon = Daemon::start(options);
    crate::support::strict_agy_tools(daemon.sandbox().home());
    let project_dir = daemon.sandbox().root().join("project");
    std::fs::create_dir_all(&project_dir).unwrap();
    let flow = Flow {
        daemon,
        fake,
        project_dir,
    };
    let client = flow.daemon.connect_desktop(None).await;
    sign_in_google(&client).await;
    let project = flow.open_project(&client).await;
    let session = command::<SessionsCreate>(&client, "create", json!({
        "projectId": project.id, "harness":"antigravity", "model":"antigravity:gemini-3.5-flash",
        "runtimeMode":"supervised"
    })).await.unwrap().session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "Remember the first turn")
        .await
        .unwrap();
    follower
        .until("the original turn settles", |value| {
            idle(value)
                && texts(value, "assistant")
                    .iter()
                    .any(|text| text == "Continued on Gemini.")
        })
        .await;
    (flow, client, session, follower)
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_reopens_on_the_saved_google_credential_and_recovers_fresh_after_login_change()
{
    use crate::flow::{Follower, idle, send, texts};
    use crate::support::fake::stdin;

    let fake = google_fake(&[
        "antigravity/46-managed-resume.jsonl",
        "antigravity/50-managed-resume-not-found.jsonl",
    ]);
    let options = fake.options();
    let (mut flow, _client, session, _follower) = first_google_turn(fake, options).await;
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect_desktop(None).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "same", &session, "Use the same login")
        .await
        .unwrap();
    follower
        .until("the original login resumes", |value| {
            idle(value)
                && texts(value, "assistant")
                    .iter()
                    .any(|text| text == "Resumed under the original Google login.")
        })
        .await;
    flow.daemon.stop();

    let path = flow
        .daemon
        .sandbox()
        .home()
        .join(".gemini/antigravity-cli/antigravity-oauth-token");
    let mut replaced: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    replaced["token"]["refresh_token"] = json!("synthetic-replacement-refresh");
    std::fs::write(&path, replaced.to_string()).unwrap();
    flow.daemon.restart();
    let client = flow.daemon.connect_desktop(None).await;
    let mut follower = Follower::new(&client, &session).await;
    send(
        &client,
        "replaced",
        &session,
        "Continue after rotating Google login",
    )
    .await
    .unwrap();
    let fresh = follower
        .until("the rotated login starts fresh seamlessly", |value| {
            idle(value)
                && texts(value, "assistant")
                    .iter()
                    .any(|text| text == "Fresh conversation under the same Google login.")
        })
        .await;
    assert_eq!(fresh.session.provider_session_id.as_deref(), Some("agy_2"));
    assert!(
        stdin(&flow.fake.log())
            .iter()
            .any(|frame| frame["method"] == "session/new")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_verified_google_login_whose_conversation_agy_lost_starts_fresh_with_the_history() {
    use crate::flow::{Follower, idle, send, texts};
    use crate::support::fake::stdin;

    let fake = google_fake(&["antigravity/50-managed-resume-not-found.jsonl"]);
    let options = fake.options();
    let (mut flow, _client, session, _follower) = first_google_turn(fake, options).await;
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect_desktop(None).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "again", &session, "Carry on").await.unwrap();
    let fresh = follower
        .until(
            "the ordinary send continues in a fresh conversation",
            |value| {
                idle(value)
                    && texts(value, "assistant")
                        .iter()
                        .any(|text| text == "Fresh conversation under the same Google login.")
            },
        )
        .await;
    assert_eq!(fresh.session.provider_session_id.as_deref(), Some("agy_2"));
    let prompts: Vec<String> = stdin(&flow.fake.log())
        .iter()
        .filter(|frame| {
            frame["method"] == "session/prompt" && frame["params"]["sessionId"] == "agy_2"
        })
        .map(|frame| frame["params"].to_string())
        .collect();
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].contains("Remember the first turn"),
        "{prompts:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_away_and_back_across_a_restart_resumes_the_google_conversation_on_its_login() {
    use crate::flow::{Follower, command, idle, send, texts};
    use crate::support::fake::stdin;
    use minicode_protocol::sessions::SessionsConfigure;

    let agy = google_fake(&["antigravity/46-managed-resume.jsonl"]);
    let claude = Fake::claude(&[]).with_catalog("claude/22-catalog.jsonl");
    let options = Fake::options_all(&[&agy, &claude]);
    let (mut flow, client, session, mut follower) = first_google_turn(agy, options).await;
    let away = json!({ "sessionId": session, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    command::<SessionsConfigure>(&client, "away", away)
        .await
        .unwrap();
    let switched = follower
        .until("the switch hands the conversation over", |value| {
            value.session.harness.as_str() == "claude"
        })
        .await;
    assert_eq!(switched.session.provider_session_id, None);
    assert_eq!(
        switched
            .session
            .handoff
            .as_ref()
            .and_then(|handoff| handoff.conversation.as_deref()),
        Some("agy_1")
    );
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect_desktop(None).await;
    let mut follower = Follower::new(&client, &session).await;
    let back = json!({ "sessionId": session, "harness": "antigravity",
        "model": "antigravity:gemini-3.5-flash", "runtimeMode": "supervised" });
    command::<SessionsConfigure>(&client, "back", back)
        .await
        .unwrap();
    send(&client, "again", &session, "Pick up where we were")
        .await
        .unwrap();
    let resumed = follower
        .until("the original Google conversation resumes", |value| {
            idle(value)
                && texts(value, "assistant")
                    .iter()
                    .any(|text| text == "Resumed under the original Google login.")
        })
        .await;
    assert_eq!(
        resumed.session.provider_session_id.as_deref(),
        Some("agy_1")
    );
    assert_eq!(
        stdin(&flow.fake.log())
            .iter()
            .filter(|frame| {
                frame["method"] == "session/resume" && frame["params"]["sessionId"] == "agy_1"
            })
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn restarting_and_forgetting_google_after_a_crash_removes_the_private_oauth_copy() {
    const AFTER_COPY: &str = "agy-private-oauth.copied";
    let (mut daemon, _fake) = agy_with(
        &[
            "22-signin-methods",
            "23-signin-login",
            "24-signin-check",
            "22-signin-methods",
            "47-crash-with-private-home",
        ],
        &[("MINICODE_TEST_PAUSE", AFTER_COPY)],
    );
    let client = daemon.connect().await;
    super::signin::managing_seen_by(&client, AccountProvider::Antigravity).await;
    async fn submit_code(client: &TestClient, account_id: Option<String>) {
        let started = client
            .call::<AccountsSignInStart>(AccountsSignInStartParams {
                provider: AccountProvider::Antigravity,
                flow: SignInFlow::Code,
                account_id,
            })
            .await
            .unwrap();
        linked(client).await;
        client
            .call::<AccountsSignInCode>(AccountsSignInCodeParams {
                signin_id: started.signin_id,
                code: CODE.into(),
            })
            .await
            .unwrap();
    }

    submit_code(&client, None).await;
    let id = ended(&client)
        .await
        .account_id
        .expect("a stored Google login");
    client
        .call::<AccountsPark>(AccountsParkParams {
            provider: AccountProvider::Antigravity,
            place_id: "default".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap();
    submit_code(&client, Some(id.clone())).await;
    wait_for_file(
        &daemon
            .sandbox()
            .root()
            .join("pause")
            .join(format!("{AFTER_COPY}.reached")),
    );
    let homes = daemon.data("accounts/antigravity-homes");
    let abandoned = homes.read_dir().unwrap().next().unwrap().unwrap().path();
    assert!(
        abandoned
            .join(".gemini/antigravity-cli/antigravity-oauth-token")
            .is_file()
    );
    let refused = client
        .call::<AccountsForget>(AccountsForgetParams {
            provider: AccountProvider::Antigravity,
            account_id: id.clone(),
        })
        .await
        .unwrap_err();
    assert!(format!("{refused:?}").contains("google_private_home_busy"));
    drop(client);
    daemon.kill9();
    assert!(
        abandoned.exists(),
        "a daemon kill bypasses the routine cleanup"
    );
    daemon.restart();
    let client = daemon.connect().await;
    super::signin::managing_seen_by(&client, AccountProvider::Antigravity).await;
    assert!(
        !abandoned.exists(),
        "restart must remove the abandoned OAuth home before enabling actions"
    );
    client
        .call::<AccountsForget>(AccountsForgetParams {
            provider: AccountProvider::Antigravity,
            account_id: id,
        })
        .await
        .unwrap();
    let state = super::signin::snapshot(&client, AccountProvider::Antigravity).await;
    assert!(state.accounts.is_empty());
    assert!(homes.read_dir().unwrap().next().is_none());
}
