use minicode_protocol::git::GitRefKind;
use tokio_util::sync::CancellationToken;

use super::fixtures::Repository;

#[tokio::test]
async fn history_carries_each_commits_author_email() {
    let repository = Repository::new().await;
    repository.write("a.txt", "alpha\n");
    repository.git(&["add", "-A"]).await;
    repository
        .git(&[
            "commit",
            "-qm",
            "Read the author email",
            "--author",
            "Ada Lovelace <a@example.com>",
        ])
        .await;
    repository.git(&["tag", "v1"]).await;
    repository.write("a.txt", "beta\n");
    repository.commit_all("second").await;
    let history = repository
        .service()
        .history(&repository.root, None, None, &CancellationToken::new())
        .await
        .unwrap();
    let fields: Vec<(&str, &str, &str)> = history
        .commits
        .iter()
        .map(|commit| {
            (
                commit.author.as_str(),
                commit.author_email.as_str(),
                commit.subject.as_str(),
            )
        })
        .collect();
    assert_eq!(
        fields,
        [
            ("Runner fixture", "runner@example.invalid", "second"),
            ("Ada Lovelace", "a@example.com", "Read the author email"),
        ]
    );
    let first = &history.commits[1];
    assert!(first.timestamp > 1_600_000_000, "{}", first.timestamp);
    assert_eq!(
        first
            .refs
            .iter()
            .map(|reference| (reference.name.as_str(), reference.kind))
            .collect::<Vec<_>>(),
        [("v1", GitRefKind::Tag)]
    );
}
