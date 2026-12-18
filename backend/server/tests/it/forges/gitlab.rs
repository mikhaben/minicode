use std::sync::Arc;

use hyper::http::Method;
use minicode_forges::WorkItemSource;
use minicode_forges::config::ForgeConfig;
use minicode_forges::gitlab::GitlabSource;
use minicode_forges::http::ProviderHttp;
use minicode_kernel::Clock;
use minicode_kernel::error::ErrorCode;
use minicode_platform::http::HttpOutcome;
use minicode_protocol::ForgeId;
use minicode_protocol::inbox::{DiffFile, InboxConfigureParams, ItemRef, WorkItemKind};
use minicode_testkit::http::FakeHttp;
use tokio_util::sync::CancellationToken;

use super::limits::git;
use crate::support::sandbox::Sandbox;

const MR: &str = "https://gitlab.com/api/v4/projects/group%2Frepo/merge_requests/7";

fn answer(status: u16, body: &'static str) -> minicode_testkit::http::Answer {
    Ok(HttpOutcome::Response {
        status,
        body: bytes::Bytes::from_static(body.as_bytes()),
        headers: Vec::new(),
    })
}

async fn source(sandbox: &Sandbox, http: &Arc<FakeHttp>) -> GitlabSource {
    let data = sandbox.root().join("data");
    minicode_platform::fs::ensure_private_dir(&data).unwrap();
    http.script(
        Method::GET,
        "https://gitlab.com/api/v4/user",
        answer(200, r#"{"id":1}"#),
    );
    let source = GitlabSource::new(
        ForgeConfig::new(&data),
        ProviderHttp::new(http.clone(), Clock::system(), CancellationToken::new()),
        git(sandbox),
    );
    source
        .configure(&InboxConfigureParams {
            provider: ForgeId::new("gitlab"),
            url: Some("https://gitlab.com".into()),
            token: "test".into(),
        })
        .await
        .unwrap();
    source
}

fn merge_request() -> ItemRef {
    ItemRef {
        repo: Some("group/repo".into()),
        kind: Some(WorkItemKind::Pr),
        number: Some(7),
        ..ItemRef::default()
    }
}

#[tokio::test]
async fn an_older_gitlab_reads_merge_request_changes() {
    let sandbox = Sandbox::new();
    let http = Arc::new(FakeHttp::default());
    let source = source(&sandbox, &http).await;
    http.script(
        Method::GET,
        &format!("{MR}/diffs?per_page=100"),
        answer(404, r#"{"error":"404 Not Found"}"#),
    );
    http.script(
        Method::GET,
        &format!("{MR}/changes"),
        answer(
            200,
            r#"{"changes":[{"old_path":"a.rs","new_path":"a.rs","diff":"@@ -1 +1 @@\n-x\n+y\n"}],"overflow":true}"#,
        ),
    );
    let diff = source.diff(&merge_request(), false).await.unwrap();
    assert_eq!(
        diff.files,
        [DiffFile {
            path: "a.rs".into(),
            additions: 1,
            deletions: 1,
        }]
    );
    assert!(diff.truncated);
}

#[tokio::test]
async fn a_refused_diff_is_not_retried_as_changes() {
    let sandbox = Sandbox::new();
    let http = Arc::new(FakeHttp::default());
    let source = source(&sandbox, &http).await;
    http.script(
        Method::GET,
        &format!("{MR}/diffs?per_page=100"),
        answer(403, r#"{"message":"403 Forbidden"}"#),
    );
    let failure = source.diff(&merge_request(), false).await.unwrap_err();
    assert_eq!(failure.error().code, ErrorCode::Forbidden);
}
