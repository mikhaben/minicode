use minicode_forges::forge::ItemLinks;
use minicode_protocol::sessions::WorkItemKind;
use minicode_transcript::session_title::WorkItemHint;
use minicode_transcript::session_title::WorkItemHintKind;

use super::fixtures::{FakeGh, Repository};
use super::github::forge;

const LIST: &str = r#"[{"number":41,"title":"Review","url":"https://github.com/acme/app/pull/41","state":"OPEN","headRepositoryOwner":{"login":"acme"}}]"#;

#[tokio::test]
async fn the_hint_url_and_current_pull_request_resolve_through_gh() {
    let repository = Repository::new().await;
    repository.write("a.txt", "alpha\n");
    repository.commit_all("initial").await;
    let gh = FakeGh::new(
        repository.sandbox.root(),
        &[
            FakeGh::rule(&["repo", "view"], r#"{"nameWithOwner":"acme/app"}"#),
            FakeGh::rule(&["pr", "list"], LIST),
        ],
    );
    let github = forge(
        &repository,
        &gh.env(),
        &repository.sandbox.root().join("data"),
    );
    let root = &repository.root;

    let url = github
        .link("See https://github.com/o/r/issues/3", root, None)
        .await
        .unwrap();
    assert_eq!((url.repo.as_str(), url.number), ("o/r", 3));
    assert!(gh.calls().is_empty(), "a URL needs no gh");

    let hint = WorkItemHint {
        kind: WorkItemHintKind::Issue,
        number: 12,
    };
    let hinted = github
        .link("Fix the login bug", root, Some(hint))
        .await
        .unwrap();
    assert_eq!(
        (hinted.kind, hinted.url.as_str()),
        (WorkItemKind::Issue, "https://github.com/acme/app/issues/12")
    );
    assert_eq!(
        gh.calls()[0].args,
        ["repo", "view", "--json", "nameWithOwner"]
    );

    let current = github
        .link("Address the review on this PR", root, None)
        .await
        .unwrap();
    assert_eq!(
        (current.kind, current.number, current.url.as_str()),
        (WorkItemKind::Pr, 41, "https://github.com/acme/app/pull/41")
    );

    let failing = FakeGh::new(&repository.sandbox.root().join("failing"), &[]);
    let broken = forge(
        &repository,
        &failing.env(),
        &repository.sandbox.root().join("data"),
    );
    assert_eq!(
        broken.link("Fix the login bug", root, Some(hint)).await,
        None
    );
}
