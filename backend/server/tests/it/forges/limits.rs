use std::sync::Arc;

use hyper::http::Method;
use minicode_forges::WorkItemSource;
use minicode_forges::config::ForgeConfig;
use minicode_forges::gitlab::GitlabSource;
use minicode_forges::http::ProviderHttp;
use minicode_kernel::Clock;
use minicode_kernel::error::ErrorCode;
use minicode_platform::http::HttpReadLimit;
use minicode_protocol::ForgeId;
use minicode_protocol::inbox::InboxConfigureParams;
use minicode_testkit::http::FakeHttp;
use tokio_util::sync::CancellationToken;

use crate::support::sandbox::Sandbox;

#[tokio::test]
async fn pr_creation_failures_after_dispatch_are_uncertain() {
    use crate::workspace::fixtures::{FakeGh, Repository};
    use minicode_forges::{
        CodeHost,
        forge::PrDraft,
        github::{Github, GithubForge},
    };
    for (stdout, exit) in [
        ("", 1),
        ("", 0),
        ("created without URL", 0),
        ("https://github.com/acme/app/pull/9", 0),
    ] {
        let repository = Repository::new().await;
        let gh = FakeGh::new(
            repository.sandbox.root(),
            &[minicode_testkit::gh::GhRule {
                args: vec!["pr".into(), "create".into()],
                stdout: stdout.into(),
                stderr: String::new(),
                exit,
            }],
        );
        let env = repository.env.clone();
        let git = minicode_forges::git_remote::ForgeGit::new(
            repository.runner_with(&gh.env()),
            repository.sandbox.home().to_owned(),
            &env,
            CancellationToken::new(),
        );
        let forge = GithubForge(Github::new(git, &repository.sandbox.root().join("data")));
        let draft = |title| PrDraft {
            title,
            body: "body",
            base: "main",
            head: "feature",
        };
        let result = forge.create_pr(&repository.root, draft("title")).await;
        assert_eq!(gh.calls().len(), 1);
        if stdout.starts_with("https://") {
            assert_eq!(result.unwrap(), stdout);
        } else {
            let error = result.unwrap_err();
            assert!(error.uncertain, "{error:?}");
        }
        let error = forge
            .create_pr(&repository.root, draft(" "))
            .await
            .unwrap_err();
        assert!(!error.uncertain);
        assert_eq!(gh.calls().len(), 1);
    }
}

#[tokio::test]
async fn an_answer_past_the_response_limit_is_refused_naming_the_limit() {
    let sandbox = Sandbox::new();
    let data = sandbox.root().join("data");
    minicode_platform::fs::ensure_private_dir(&data).unwrap();
    let http = Arc::new(FakeHttp::default());
    http.script(
        Method::GET,
        "https://gitlab.com/api/v4/user",
        Err(HttpReadLimit {
            max: 8_388_608,
            actual: 8_388_609,
        }),
    );
    let gitlab = GitlabSource::new(
        ForgeConfig::new(&data),
        ProviderHttp::new(http.clone(), Clock::system(), CancellationToken::new()),
        git(&sandbox),
    );
    let error = gitlab
        .configure(&InboxConfigureParams {
            provider: ForgeId::new("gitlab"),
            url: Some("https://gitlab.com".into()),
            token: "test".to_owned(),
        })
        .await
        .unwrap_err()
        .into_error();
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(error.uncertain);
    assert_eq!(
        error.message,
        "GitLab's answer was too long: max_inbox_response_bytes=8388608, asked for 8388609"
    );
}

pub(super) fn git(sandbox: &Sandbox) -> minicode_forges::git_remote::ForgeGit {
    use minicode_platform::process::{LoginEnvironment, git::GitRunner};
    let env = sandbox.env();
    let runner = GitRunner::with_user_umask(
        Arc::new(LoginEnvironment::new(None, true).with_inherited(env.clone())),
        crate::support::guard(),
        0o022,
    )
    .unwrap();
    minicode_forges::git_remote::ForgeGit::new(
        runner,
        sandbox.home().to_owned(),
        &env,
        CancellationToken::new(),
    )
}

#[tokio::test]
async fn gitlab_resource_refusal_does_not_latch_valid_credentials() {
    use minicode_forges::{
        Forge, ForgeError,
        paced::{Outcome, Paced},
    };
    use minicode_platform::http::HttpOutcome;
    use minicode_protocol::inbox::{ItemQuery, ItemScope, StateFilter, WorkItemKind};
    let sandbox = Sandbox::new();
    let data = sandbox.root().join("data");
    minicode_platform::fs::ensure_private_dir(&data).unwrap();
    let http = Arc::new(FakeHttp::default());
    let response = |status, body: &'static str| {
        Ok(HttpOutcome::Response {
            status,
            body: bytes::Bytes::from_static(body.as_bytes()),
            headers: Vec::new(),
        })
    };
    http.script(
        Method::GET,
        "https://gitlab.com/api/v4/user",
        response(200, r#"{"id":1}"#),
    );
    let source = GitlabSource::new(
        ForgeConfig::new(&data),
        ProviderHttp::new(http.clone(), Clock::system(), CancellationToken::new()),
        git(&sandbox),
    );
    source
        .configure(&InboxConfigureParams {
            provider: ForgeId::new("gitlab"),
            url: Some("https://gitlab.com".into()),
            token: "test".into(),
        })
        .await
        .unwrap();
    let url = "https://gitlab.com/api/v4/projects/group%2Frepo/issues?state=opened&order_by=updated_at&sort=desc&per_page=10&with_labels_details=true&scope=all";
    http.script(
        Method::GET,
        url,
        response(403, r#"{"message":"Forbidden"}"#),
    );
    http.script(
        Method::GET,
        url,
        response(401, r#"{"message":"Unauthorized"}"#),
    );
    let scope = ItemScope::Repository {
        cwd: sandbox.root().to_string_lossy().into_owned(),
        repo: "group/repo".into(),
    };
    let query = ItemQuery {
        kind: Some(WorkItemKind::Issue),
        assigned_to_me: false,
        state: StateFilter::Open,
        search: String::new(),
        limit: Some(10),
    };
    let failure = source.items(&scope, &query).await.unwrap_err();
    assert!(matches!(failure, ForgeError::Refused(_)), "{failure:?}");
    assert_eq!(failure.error().code, ErrorCode::Forbidden);
    assert_eq!(
        failure.error().reason.as_deref(),
        Some("provider_resource_refused")
    );
    let clock = minicode_kernel::ManualClock::new(1_000);
    let paced = Paced::new(clock.clock());
    paced.record(ForgeId::new("gitlab"), 0, Outcome::of_error(&failure));
    assert!(matches!(
        paced.waiting(source.descriptor()),
        Some(ForgeError::Refused(_))
    ));
    clock.set_ms(31_001);
    assert!(paced.waiting(source.descriptor()).is_none());
    let invalid = source.items(&scope, &query).await.unwrap_err();
    assert!(matches!(invalid, ForgeError::CredentialsInvalid(_)));
    paced.record(
        ForgeId::new("gitlab"),
        paced.generation(ForgeId::new("gitlab")),
        Outcome::of_error(&invalid),
    );
    clock.set_ms(1_000_000);
    assert!(matches!(
        paced.waiting(source.descriptor()),
        Some(ForgeError::CredentialsInvalid(_))
    ));
}

#[tokio::test]
async fn a_gitlab_call_is_recorded_with_its_typed_cause_and_no_token() {
    use minicode_platform::http::HttpOutcome;
    let captured = crate::support::logs::Captured::install();
    let sandbox = Sandbox::new();
    let data = sandbox.root().join("data");
    minicode_platform::fs::ensure_private_dir(&data).unwrap();
    let http = Arc::new(FakeHttp::default());
    http.script(
        Method::GET,
        "https://gitlab.com/api/v4/user",
        Ok(HttpOutcome::Response {
            status: 401,
            body: bytes::Bytes::from_static(br#"{"message":"401 Unauthorized ANSWER-SENTINEL"}"#),
            headers: Vec::new(),
        }),
    );
    let gitlab = GitlabSource::new(
        ForgeConfig::new(&data),
        ProviderHttp::new(http.clone(), Clock::system(), CancellationToken::new()),
        git(&sandbox),
    );
    gitlab
        .configure(&InboxConfigureParams {
            provider: ForgeId::new("gitlab"),
            url: Some("https://gitlab.com".into()),
            token: "glpat-TOKEN-SENTINEL".to_owned(),
        })
        .await
        .unwrap_err();
    let call = &captured.of("forge.call.completed")[0];
    assert_eq!(
        (
            call["outcome"].as_str(),
            call["forge"].as_str(),
            call["op"].as_str(),
            call["status"].as_u64()
        ),
        (Some("error"), Some("GitLab"), Some("get"), Some(401))
    );
    let cause = call["error_kind"].as_str().unwrap();
    assert_eq!(
        cause,
        "forge.CredentialsInvalid/unavailable/provider_credentials_invalid"
    );
    let text = captured.text();
    for secret in ["TOKEN-SENTINEL", "ANSWER-SENTINEL", "gitlab.com"] {
        assert!(!text.contains(secret), "{secret} reached a record: {text}");
    }
}
