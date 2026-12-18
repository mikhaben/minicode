use minicode_forges::git_remote::ForgeGit;
use minicode_forges::github::{Github, GithubForge};
use minicode_forges::{CodeHost, CommitAuthor, ForgeError};
use minicode_protocol::git::{
    GitCommitAuthor, GitCommitAuthorsMethod, GitCommitAuthorsParams, GitHistoryMethod,
    GitHistoryParams,
};
use minicode_testkit::gh::GhRule;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::support::daemon::{Daemon, DaemonOptions};
use crate::workspace::fixtures::{FakeGh, Repository};

const PAGE_ONE: &str = "repos/acme/app/commits?per_page=100&page=1";
const PAGE_TWO: &str = "repos/acme/app/commits?per_page=100&page=2";

fn page_rule(path: &str, commits: &Value) -> GhRule {
    FakeGh::rule(
        &["api", "--hostname", "github.com", path],
        &commits.to_string(),
    )
}

fn listed(email: &str, login: Option<&str>) -> Value {
    json!({
        "commit": {"author": {"email": email}},
        "author": login.map(|login| json!({
            "login": login,
            "avatar_url": format!("https://avatars.githubusercontent.com/u/{login}?v=4"),
        })),
    })
}

fn forge(repository: &Repository, gh: &FakeGh) -> GithubForge {
    let git = ForgeGit::new(
        repository.runner_with(&gh.env()),
        repository.sandbox.home().to_owned(),
        &repository.env,
        CancellationToken::new(),
    );
    GithubForge(Github::new(git, &repository.sandbox.root().join("data")))
}

#[tokio::test]
async fn commit_authors_read_a_second_page_only_after_a_full_first_one() {
    let mut full = vec![listed("Maya@Example.com", Some("maya"))];
    full.extend((1..100).map(|_| listed("jonas@example.com", Some("jonas"))));
    let rules = [
        page_rule(PAGE_ONE, &Value::Array(full)),
        page_rule(
            PAGE_TWO,
            &json!([
                listed("riley@example.com", Some("riley")),
                listed("ghost@example.com", None)
            ]),
        ),
    ];
    let repository = Repository::new().await;
    let gh = FakeGh::new(repository.sandbox.root(), &rules);
    let authors = forge(&repository, &gh)
        .commit_authors("acme/app")
        .await
        .unwrap();
    let found: Vec<(&str, Option<&str>)> = authors
        .iter()
        .map(|author| (author.email.as_str(), author.login.as_deref()))
        .collect();
    assert_eq!(
        found,
        [
            ("maya@example.com", Some("maya")),
            ("jonas@example.com", Some("jonas")),
            ("riley@example.com", Some("riley")),
        ]
    );
    let calls: Vec<Vec<String>> = gh.calls().into_iter().map(|call| call.args).collect();
    assert_eq!(
        calls,
        [
            ["api", "--hostname", "github.com", PAGE_ONE],
            ["api", "--hostname", "github.com", PAGE_TWO],
        ]
    );

    let repository = Repository::new().await;
    let short = [page_rule(
        PAGE_ONE,
        &json!([listed("maya@example.com", Some("maya"))]),
    )];
    let gh = FakeGh::new(repository.sandbox.root(), &short);
    let authors = forge(&repository, &gh)
        .commit_authors("acme/app")
        .await
        .unwrap();
    assert_eq!(
        authors,
        [CommitAuthor {
            email: "maya@example.com".into(),
            login: Some("maya".into()),
            avatar_url: "https://avatars.githubusercontent.com/maya?s=64".into(),
        }]
    );
    assert_eq!(gh.calls().len(), 1);
}

#[tokio::test]
async fn commit_authors_turn_a_rate_limited_gh_into_the_typed_rate_limit() {
    let repository = Repository::new().await;
    let gh = FakeGh::new(
        repository.sandbox.root(),
        &[GhRule {
            args: vec!["api".into()],
            stdout: String::new(),
            stderr: "gh: API rate limit exceeded for user ID 1. (HTTP 403)".into(),
            exit: 1,
        }],
    );
    let error = forge(&repository, &gh)
        .commit_authors("acme/app")
        .await
        .unwrap_err();
    assert!(matches!(error, ForgeError::RateLimited { .. }), "{error:?}");
    assert_eq!(error.error().reason.as_deref(), Some("rate_limited"));
}

#[tokio::test(flavor = "multi_thread")]
async fn commit_authors_over_the_daemon_resolve_one_author_and_a_warm_call_runs_no_gh() {
    let repository = Repository::new().await;
    repository.write("a.txt", "alpha\n");
    repository.git(&["add", "-A"]).await;
    repository
        .git(&[
            "commit",
            "-qm",
            "first",
            "--author",
            "Ada <Ada@Example.com>",
        ])
        .await;
    repository.write("a.txt", "beta\n");
    repository.git(&["add", "-A"]).await;
    repository
        .git(&["commit", "-qm", "second", "--author", "Bo <bo@example.com>"])
        .await;
    let mut daemon = Daemon::new(DaemonOptions {
        env: repository.daemon_env(),
    });
    let gh = FakeGh::new(
        daemon.sandbox().root(),
        &[
            FakeGh::rule(&["repo", "view"], r#"{"nameWithOwner":"acme/app"}"#),
            page_rule(
                PAGE_ONE,
                &json!([
                    listed("bo@example.com", None),
                    listed("ada@example.com", Some("ada"))
                ]),
            ),
        ],
    );
    daemon.add_env(gh.env());
    daemon.launch();
    let client = daemon.connect().await;
    let cwd = repository.root.display().to_string();
    let history = client
        .call::<GitHistoryMethod>(GitHistoryParams {
            cwd: cwd.clone(),
            limit: None,
            after: None,
        })
        .await
        .unwrap();
    let emails: Vec<String> = history
        .commits
        .iter()
        .map(|commit| commit.author_email.clone())
        .collect();
    assert_eq!(emails, ["bo@example.com", "Ada@Example.com"]);
    let ask = || {
        client.call::<GitCommitAuthorsMethod>(GitCommitAuthorsParams {
            cwd: cwd.clone(),
            emails: emails.clone(),
        })
    };
    let resolved = [GitCommitAuthor {
        email: "ada@example.com".into(),
        login: Some("ada".into()),
        avatar_url: "https://avatars.githubusercontent.com/ada?s=64".into(),
    }];
    assert_eq!(ask().await.unwrap().authors, resolved);
    let cold = gh.calls().len();
    assert_eq!(cold, 2, "{:?}", gh.calls());
    assert_eq!(ask().await.unwrap().authors, resolved);
    assert_eq!(gh.calls().len(), cold);
}
