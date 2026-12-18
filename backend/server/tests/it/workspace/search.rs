use std::path::Path;
use std::sync::{Arc, Mutex};

use futures::FutureExt;
use minicode_client::{RawRequest, Step};
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::Method;
use minicode_protocol::search::{
    SearchMatch, SearchOptions, SearchParams, SearchProject, SearchRef, SearchState, SearchStatus,
    SearchTopic,
};
use minicode_protocol::workspace::{FilesStat, StatParams};
use minicode_workspace::files::FilesService;
use minicode_workspace::search::Progress;
use minicode_workspace::search::SearchResult;
use minicode_workspace::search::SearchService;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::fixtures::Repository;
use crate::support::daemon::{Daemon, DaemonOptions, TestSubscription, wait_for_file};

const SCAN_HELD: &str = "search.scan.after_progress";

fn s(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn service(repository: &Repository) -> SearchService {
    let files = FilesService::new(
        repository.runner.clone(),
        repository.sandbox.home().to_owned(),
    );
    SearchService::new(repository.runner.clone(), files)
}

fn quiet() -> Progress {
    Arc::new(|_: &SearchResult| {})
}

fn found(root: &Path, relative: &str, line: u64, column: u64, preview: &str) -> SearchMatch {
    SearchMatch {
        path: s(&root.join(relative)),
        relative: relative.to_owned(),
        line,
        column,
        preview: preview.to_owned(),
    }
}

async fn commit(repository: &Repository, files: &[(&str, &[u8])]) {
    for (name, content) in files {
        std::fs::write(repository.root.join(name), content).unwrap();
    }
    repository.git(&["add", "-A"]).await;
    repository.git(&["commit", "-m", "fixture"]).await;
}

async fn grep(
    repository: &Repository,
    query: &str,
    options: &SearchOptions,
    max_bytes: usize,
) -> Option<SearchResult> {
    service(repository)
        .grep(
            &repository.root,
            query,
            options,
            &CancellationToken::new(),
            max_bytes,
            quiet(),
        )
        .await
        .unwrap()
}

const GREP_BYTES: usize = 4 * 1024 * 1024;

fn cancelled(error: impl Into<BackendError>) -> bool {
    error.into().code == ErrorCode::Cancelled
}

#[tokio::test]
async fn git_grep_stops_reading_at_the_output_cap() {
    let repository = Repository::new().await;
    commit(
        &repository,
        &[("many.txt", "find me\n".repeat(2000).as_bytes())],
    )
    .await;
    let result = grep(&repository, "find me", &SearchOptions::default(), 256)
        .await
        .unwrap();
    assert!(result.truncated);
    assert!(!result.matches.is_empty());
    assert!(result.matches.len() < 2000);
    assert!(
        result
            .matches
            .iter()
            .all(|found| found.preview == "find me" && found.line > 0)
    );
}

#[tokio::test]
async fn git_grep_no_match_is_an_empty_success_and_cancel_is_not_a_fallback() {
    let repository = Repository::new().await;
    commit(
        &repository,
        &[("empty.txt", b"nothing here\n"), ("many.txt", b"find me\n")],
    )
    .await;
    assert_eq!(
        grep(&repository, "absent", &SearchOptions::default(), 256).await,
        Some(SearchResult::default())
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let error = service(&repository)
        .grep(
            &repository.root,
            "find me",
            &SearchOptions::default(),
            &cancel,
            256,
            quiet(),
        )
        .await
        .unwrap_err();
    assert!(cancelled(error));
}

#[tokio::test]
async fn git_grep_treats_a_hyphen_prefixed_include_as_a_pathspec() {
    let repository = Repository::new().await;
    commit(
        &repository,
        &[("-l", b"find me\n"), ("other.txt", b"find me too\n")],
    )
    .await;
    let options = SearchOptions {
        include: Some("-l".to_owned()),
        ..SearchOptions::default()
    };
    let result = grep(&repository, "find me", &options, GREP_BYTES)
        .await
        .unwrap();
    assert_eq!(
        result.matches,
        [found(&repository.root, "-l", 1, 1, "find me")]
    );
}

#[tokio::test]
async fn git_grep_records_survive_binary_files_color_and_columns() {
    let repository = Repository::new().await;
    commit(
        &repository,
        &[
            ("a.bin", b"needle\0binary\n"),
            ("b.txt", b"a needle here\n"),
        ],
    )
    .await;
    let expected = [found(&repository.root, "b.txt", 1, 3, "a needle here")];
    repository.git(&["config", "color.ui", "always"]).await;
    let result = grep(&repository, "needle", &SearchOptions::default(), GREP_BYTES).await;
    assert_eq!(result.unwrap().matches, expected);
    repository.git(&["config", "grep.column", "true"]).await;
    let result = grep(&repository, "needle", &SearchOptions::default(), GREP_BYTES).await;
    assert_eq!(result.unwrap().matches, expected);
}

#[tokio::test]
async fn git_grep_finds_untracked_files_and_skips_ignored_ones() {
    let repository = Repository::new().await;
    commit(
        &repository,
        &[
            (".gitignore", b"ignored.txt\n"),
            ("tracked.txt", b"needle\n"),
        ],
    )
    .await;
    std::fs::write(repository.root.join("new.txt"), "needle\n").unwrap();
    std::fs::write(repository.root.join("ignored.txt"), "needle\n").unwrap();
    let result = grep(&repository, "needle", &SearchOptions::default(), GREP_BYTES)
        .await
        .unwrap();
    let mut relatives: Vec<&str> = result
        .matches
        .iter()
        .map(|found| found.relative.as_str())
        .collect();
    relatives.sort();
    assert_eq!(relatives, ["new.txt", "tracked.txt"]);
}

#[tokio::test]
async fn a_search_streams_cumulative_states_and_a_later_subscriber_gets_the_last() {
    let repository = Repository::new().await;
    commit(&repository, &[("a.txt", "é needle\nneedle\n".as_bytes())]).await;
    let search = service(&repository);
    let seen: Arc<Mutex<Vec<SearchResult>>> = Arc::default();
    let progress: Progress = {
        let seen = Arc::clone(&seen);
        Arc::new(move |result: &SearchResult| seen.lock().unwrap().push(result.clone()))
    };
    let result = search
        .grep(
            &repository.root,
            "needle",
            &SearchOptions::default(),
            &CancellationToken::new(),
            GREP_BYTES,
            progress,
        )
        .await
        .unwrap()
        .unwrap();
    let columns: Vec<u64> = result.matches.iter().map(|found| found.column).collect();
    assert_eq!(columns, [4, 1]);
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.last(), Some(&result));
        for pair in seen.windows(2) {
            assert!(pair[1].matches.starts_with(&pair[0].matches));
        }
    }

    let (pending, _first) = search.open("job").unwrap();
    assert_eq!(pending.data.to_value()["status"], "pending");
    let last = search
        .run(
            SearchParams {
                search_id: "job".to_owned(),
                root: s(&repository.root),
                query: "needle".to_owned(),
                options: SearchOptions::default(),
            },
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(last.status, SearchStatus::Done);
    assert_eq!(last.matches, result.matches);
    let (again, _second) = search.open("job").unwrap();
    assert_eq!(again.data, serde_json::to_value(&last).unwrap());
}

#[tokio::test]
async fn the_fallback_honors_size_binary_filters_whole_words_and_byte_columns() {
    let repository = Repository::new().await;
    let root = repository.sandbox.root().join("plain");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("a.txt"), "é needle needles NEEDLE\n").unwrap();
    std::fs::write(root.join("b.txt"), "needle\0\n").unwrap();
    std::fs::write(root.join("big.txt"), "needle\n".repeat(100_000)).unwrap();
    let search = service(&repository);
    let run = |query: &str, options: SearchOptions| {
        let search = search.clone();
        let (root, query) = (s(&root), query.to_owned());
        async move {
            search
                .search(&root, &query, &options, &CancellationToken::new(), quiet())
                .await
                .unwrap()
                .matches
        }
    };
    let whole = SearchOptions {
        whole_word: true,
        exclude: Some("big.txt".to_owned()),
        ..SearchOptions::default()
    };
    assert_eq!(
        run("needle", whole).await,
        [found(&root, "a.txt", 1, 4, "é needle needles NEEDLE")]
    );
    let regex = SearchOptions {
        regex: true,
        ..SearchOptions::default()
    };
    let error = search
        .search(
            &s(&root),
            "needl.",
            &regex,
            &CancellationToken::new(),
            quiet(),
        )
        .await
        .unwrap_err();
    let error: BackendError = error.into();
    assert_eq!(error.reason.as_deref(), Some("search_backend_unavailable"));
    let big = SearchOptions {
        include: Some("big.txt".to_owned()),
        ..SearchOptions::default()
    };
    assert!(run("needle", big).await.is_empty());
}

#[tokio::test]
async fn the_fallback_limits_and_globs_follow_mc() {
    let repository = Repository::new().await;
    let root = repository.sandbox.root().join("plain");
    for dir in ["src/gen", "lib"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    let limit = 512 * 1024;
    let mut exact = b"needle\n".to_vec();
    exact.resize(limit, b'x');
    std::fs::write(root.join("exact.txt"), &exact).unwrap();
    exact.push(b'x');
    std::fs::write(root.join("over.txt"), &exact).unwrap();
    std::fs::write(root.join("latin1.txt"), b"needle \xe9\n").unwrap();
    std::fs::write(root.join("crlf.txt"), "x needle\r\nneedle\r\n").unwrap();
    std::fs::write(root.join("src/a.ts"), "needle").unwrap();
    std::fs::write(root.join("src/gen/b.ts"), "needle\n").unwrap();
    std::fs::write(root.join("lib/c.ts"), "needle\n").unwrap();
    let options = SearchOptions {
        include: Some("src/*, *.txt".to_owned()),
        exclude: Some("src/gen".to_owned()),
        ..SearchOptions::default()
    };
    let result = service(&repository)
        .search(
            &s(&root),
            "needle",
            &options,
            &CancellationToken::new(),
            quiet(),
        )
        .await
        .unwrap();
    let mut matches = result.matches;
    matches.sort_by(|a, b| (&a.relative, a.line).cmp(&(&b.relative, b.line)));
    assert_eq!(
        matches,
        [
            found(&root, "crlf.txt", 1, 3, "x needle"),
            found(&root, "crlf.txt", 2, 1, "needle"),
            found(&root, "exact.txt", 1, 1, "needle"),
            found(&root, "src/a.ts", 1, 1, "needle"),
        ]
    );
    assert!(!result.truncated);
}

#[tokio::test]
async fn the_fallback_stops_on_cancel_and_at_500_matches() {
    let repository = Repository::new().await;
    let root = repository.sandbox.root().join("plain");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("app.ts"), "const needle = 1;\n").unwrap();
    let search = service(&repository);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let error = search
        .scan(&root, "needle", &SearchOptions::default(), &cancel, quiet())
        .await
        .unwrap_err();
    assert!(cancelled(error));
    let result = search
        .scan(
            &root,
            "needle",
            &SearchOptions::default(),
            &CancellationToken::new(),
            quiet(),
        )
        .await
        .unwrap();
    assert_eq!(
        result.matches,
        [found(&root, "app.ts", 1, 7, "const needle = 1;")]
    );

    std::fs::write(root.join("many.txt"), "needle\n".repeat(501)).unwrap();
    let result = search
        .scan(
            &root,
            "needle",
            &SearchOptions::default(),
            &CancellationToken::new(),
            quiet(),
        )
        .await
        .unwrap();
    assert_eq!(result.matches.len(), 500);
    assert!(result.truncated);
}

fn held_daemon() -> (Daemon, std::path::PathBuf, std::path::PathBuf) {
    let daemon = Daemon::start(DaemonOptions {
        env: vec![("MINICODE_TEST_PAUSE".to_owned(), SCAN_HELD.to_owned())],
    });
    let pause = daemon.sandbox().root().join("pause");
    let project = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join("a.txt"), "needle\n").unwrap();
    std::fs::write(project.join("b.txt"), "x needle\n").unwrap();
    (daemon, pause, project)
}

fn project(root: &Path) -> RawRequest {
    RawRequest {
        method: SearchProject::NAME.to_owned(),
        params: json!({
            "searchId": "job",
            "root": s(root),
            "query": "needle",
            "options": {},
        }),
        command_id: None,
        env: None,
    }
}

async fn next_state(topic: &mut TestSubscription<SearchTopic>) -> SearchState {
    match topic.next().await {
        Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
        other => panic!("expected a search state, got {other:?}"),
    }
}

async fn until(
    topic: &mut TestSubscription<SearchTopic>,
    done: impl Fn(&SearchState) -> bool,
) -> SearchState {
    loop {
        let state = next_state(topic).await;
        if done(&state) {
            return state;
        }
    }
}

fn relatives(state: &SearchState) -> Vec<&str> {
    let mut relatives: Vec<&str> = state
        .matches
        .iter()
        .map(|found| found.relative.as_str())
        .collect();
    relatives.sort();
    relatives
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_frame_ends_a_streaming_search_cancelled() {
    let (daemon, pause, root) = held_daemon();
    let client = daemon.connect().await;
    let mut topic = client
        .subscribe::<SearchTopic>(SearchRef {
            search_id: "job".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(next_state(&mut topic).await.status, SearchStatus::Pending);

    let mut searching = client.request(project(&root)).boxed();
    assert!(futures::poll!(&mut searching).is_pending());
    let running = until(&mut topic, |state| !state.matches.is_empty()).await;
    assert_eq!(running.status, SearchStatus::Running);
    wait_for_file(&pause.join(format!("{SCAN_HELD}.reached")));
    drop(searching);
    client
        .call::<FilesStat>(StatParams { paths: Vec::new() })
        .await
        .unwrap();
    std::fs::write(pause.join(format!("{SCAN_HELD}.release")), b"").unwrap();
    let last = until(&mut topic, |state| state.status != SearchStatus::Running).await;
    assert_eq!(last.status, SearchStatus::Cancelled);
    assert!(last.matches.is_empty());

    let done = client
        .call::<SearchProject>(SearchParams {
            search_id: "job".to_owned(),
            root: s(&root),
            query: "needle".to_owned(),
            options: SearchOptions::default(),
        })
        .await
        .unwrap();
    assert_eq!(done.status, SearchStatus::Done);
    assert_eq!(relatives(&done), ["a.txt", "b.txt"]);
    let seen = until(&mut topic, |state| state.status != SearchStatus::Running).await;
    assert_eq!(seen, done);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_search_replaces_the_running_one_under_the_same_subscription() {
    let (daemon, pause, root) = held_daemon();
    let client = daemon.connect().await;
    let mut topic = client
        .subscribe::<SearchTopic>(SearchRef {
            search_id: "job".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(next_state(&mut topic).await.status, SearchStatus::Pending);

    let mut first = client.request(project(&root)).boxed();
    assert!(futures::poll!(&mut first).is_pending());
    until(&mut topic, |state| !state.matches.is_empty()).await;
    wait_for_file(&pause.join(format!("{SCAN_HELD}.reached")));
    let mut second = client.request(project(&root)).boxed();
    assert!(futures::poll!(&mut second).is_pending());
    assert_eq!(next_state(&mut topic).await.status, SearchStatus::Running);
    std::fs::write(pause.join(format!("{SCAN_HELD}.release")), b"").unwrap();

    let first: SearchState = serde_json::from_value(first.await.unwrap()).unwrap();
    assert_eq!(first.status, SearchStatus::Cancelled);
    assert!(first.matches.is_empty());
    let second: SearchState = serde_json::from_value(second.await.unwrap()).unwrap();
    assert_eq!(second.status, SearchStatus::Done);
    assert_eq!(relatives(&second), ["a.txt", "b.txt"]);
    let seen = until(&mut topic, |state| state.status != SearchStatus::Running).await;
    assert_eq!(seen, second);
    let mut later = client
        .subscribe::<SearchTopic>(SearchRef {
            search_id: "job".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(next_state(&mut later).await, second);
}
