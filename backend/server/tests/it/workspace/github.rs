use std::ffi::OsString;
use std::path::{Path, PathBuf};

use minicode_client::CallError;
use minicode_forges::CodeHost;
use minicode_forges::forge::PrDraft;
use minicode_forges::git_remote::ForgeGit;
use minicode_forges::github::{Github, GithubForge};
use minicode_kernel::EnvMap;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::git::{GitCwdParams, GitPrStatusMethod};
use minicode_testkit::gh::GhRule;
use tokio_util::sync::CancellationToken;

use super::fixtures::{FakeGh, Repository};
use crate::support::daemon::{Daemon, DaemonOptions};

#[tokio::test(flavor = "multi_thread")]
async fn pr_status_refuses_a_relative_cwd() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let error = client
        .call::<GitPrStatusMethod>(GitCwdParams {
            cwd: "relative/repository".to_owned(),
        })
        .await
        .unwrap_err();
    let CallError::Server(error) = error else {
        panic!("expected a path refusal, got {error:?}");
    };
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::BadRequest, Some("path_not_absolute"))
    );
    assert_eq!(error.message, "relative/repository is not an absolute path");
}

pub fn forge(repository: &Repository, extra: &[(&str, OsString)], data: &Path) -> GithubForge {
    let git = ForgeGit::new(
        repository.runner_with(extra),
        repository.sandbox.home().to_owned(),
        &EnvMap::default(),
        CancellationToken::new(),
    );
    GithubForge(Github::new(git, data))
}

async fn github(rules: &[GhRule]) -> (Repository, FakeGh, GithubForge, PathBuf) {
    let repository = Repository::new().await;
    repository.write("a.txt", "alpha\n");
    repository.commit_all("initial").await;
    let gh = FakeGh::new(repository.sandbox.root(), rules);
    let data = repository.sandbox.root().join("data");
    let service = forge(&repository, &gh.env(), &data);
    (repository, gh, service, data)
}

fn draft<'a>(title: &'a str, body: &'a str, base: &'a str, head: &'a str) -> PrDraft<'a> {
    PrDraft {
        title,
        body,
        base,
        head,
    }
}

const REPO_VIEW: &str = r#"{"nameWithOwner":"acme/app"}"#;

#[tokio::test]
async fn pr_status_prefers_the_open_pull_request_and_failures_are_none() {
    let list = r#"[{"number":4,"title":"Old","url":"https://github.com/acme/app/pull/4","state":"CLOSED","headRepositoryOwner":{"login":"acme"}},
        {"number":6,"title":"Fork","url":"https://github.com/acme/app/pull/6","state":"OPEN","headRepositoryOwner":{"login":"someone"}},
        {"number":5,"title":"New","url":"https://github.com/acme/app/pull/5","state":"OPEN","headRepositoryOwner":{"login":"acme"}}]"#;
    let rules = [
        FakeGh::rule(&["repo", "view"], REPO_VIEW),
        FakeGh::rule(&["pr", "list", "--head", "main"], list),
    ];
    let (repository, gh, service, _) = github(&rules).await;
    let pr = service
        .current_pr(&repository.root, &CancellationToken::new())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((pr.number, pr.state.as_str()), (5, "open"));
    let calls = gh.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[1].args,
        [
            "pr",
            "list",
            "--head",
            "main",
            "--json",
            "number,title,url,state,headRepositoryOwner",
            "--limit",
            "20",
            "--state",
            "all"
        ]
    );

    let failing = [GhRule {
        args: Vec::new(),
        stdout: String::new(),
        stderr: "HTTP 401".to_owned(),
        exit: 1,
    }];
    let (repository, _, service, _) = github(&failing).await;
    assert_eq!(
        service
            .current_pr(&repository.root, &CancellationToken::new())
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn pr_create_passes_the_body_through_a_private_file_and_removes_it() {
    let rules = [FakeGh::rule(
        &["pr", "create"],
        "Creating pull request for feature into main\nhttps://github.com/acme/app/pull/9\n",
    )];
    let (repository, gh, service, data) = github(&rules).await;
    let url = service
        .create_pr(
            &repository.root,
            draft("  Add login  ", "\n Body text \n", " main ", "feature"),
        )
        .await
        .unwrap();
    assert_eq!(url, "https://github.com/acme/app/pull/9");
    let calls = gh.calls();
    let [call] = &calls[..] else {
        panic!("one gh call: {calls:#?}");
    };
    assert_eq!(call.body.as_deref(), Some("Body text"));
    assert_eq!(call.body_mode, Some(0o600));
    let at = call
        .args
        .iter()
        .position(|arg| arg == "--body-file")
        .unwrap();
    let body = PathBuf::from(&call.args[at + 1]);
    assert_eq!(body.parent(), Some(data.join("run").as_path()));
    assert!(!body.exists(), "the body file was removed");
    assert!(!call.args.iter().any(|arg| arg.contains("Body text")));
    assert_eq!(&call.args[..4], ["pr", "create", "--title", "Add login"]);
    assert_eq!(&call.args[6..], ["--base", "main", "--head", "feature"]);

    let error = service
        .create_pr(&repository.root, draft(" ", "body", "main", "feature"))
        .await
        .unwrap_err();
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::BadRequest, Some("title_empty"))
    );
    assert_eq!(gh.calls().len(), 1, "no gh call for an empty title");
}

#[tokio::test]
async fn a_missing_gh_is_unavailable() {
    let repository = Repository::new().await;
    let missing = repository.sandbox.root().join("no-gh/gh");
    let data = repository.sandbox.root().join("data");
    let service = forge(
        &repository,
        &[("MINICODE_GH_BINARY", missing.into_os_string())],
        &data,
    );
    let error = service
        .create_pr(&repository.root, draft("Title", "body", "main", "feature"))
        .await
        .unwrap_err();
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Unavailable, Some("gh_not_installed"))
    );
    assert_eq!(
        std::fs::read_dir(data.join("run")).unwrap().count(),
        0,
        "the body file was removed"
    );
    assert_eq!(
        service
            .current_pr(&repository.root, &CancellationToken::new())
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn repositories_skip_folders_without_a_github_remote_before_asking_gh() {
    use minicode_forges::WorkItemSource;

    let rules = [FakeGh::rule(&["repo", "view"], REPO_VIEW)];
    let (repository, gh, service, _) = github(&rules).await;
    let root = repository.root.to_string_lossy().into_owned();

    assert_eq!(
        service.repositories(&root).await.unwrap(),
        Vec::<String>::new()
    );
    let plain = repository.sandbox.root().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert_eq!(
        service
            .repositories(&plain.to_string_lossy())
            .await
            .unwrap(),
        Vec::<String>::new()
    );
    assert!(gh.calls().is_empty(), "gh was not asked");

    repository
        .git(&["remote", "set-url", "origin", "git@github.com:acme/app.git"])
        .await;
    assert_eq!(service.repositories(&root).await.unwrap(), ["acme/app"]);
    assert_eq!(gh.calls().len(), 1);
}
