use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use minicode_client::{CallError, Step};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::ForgeId;
use minicode_protocol::inbox::{
    InboxKind, InboxList, InboxListGet, InboxListParams, InboxMarkRead, InboxMarkReadParams,
    InboxProject, InboxQuery, InboxSeenEntry, InboxSeenMark, InboxSeenMarkParams, InboxSnapshot,
    InboxTopic, InboxTopicParams, StateFilter,
};
use minicode_protocol::sessions::{ProjectsAdd, ProjectsOpen, ProjectsOpenParams};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use minicode_testkit::gh::GhRule;

use crate::support::daemon::{Daemon, DaemonOptions, TestClient, TestSubscription};
use crate::workspace::fixtures::FakeGh;

const SEARCH: [&str; 6] = [
    "api",
    "--hostname",
    "github.com",
    "--method",
    "GET",
    "search/issues",
];
const NOTIFICATIONS: [&str; 10] = [
    "api",
    "--hostname",
    "github.com",
    "--method",
    "GET",
    "notifications",
    "-f",
    "per_page=50",
    "-f",
    "page=1",
];
const MARK_READ: [&str; 5] = ["api", "--hostname", "github.com", "--method", "PATCH"];
const REPO_VIEW: [&str; 4] = ["repo", "view", "--json", "nameWithOwner,parent"];
const PAGE: [&str; 6] = [
    "-f",
    "per_page=100",
    "-f",
    "sort=updated",
    "-f",
    "order=desc",
];

fn daemon(rules: &[GhRule]) -> (Daemon, FakeGh) {
    let mut daemon = Daemon::new(DaemonOptions::default());
    let mut rules = rules.to_vec();
    rules.push(rule(
        REPO_VIEW.map(str::to_owned).to_vec(),
        r#"{"nameWithOwner":"acme/app"}"#,
    ));
    let gh = FakeGh::new(daemon.sandbox().root(), &rules);
    daemon.add_env(gh.env());
    daemon.launch();
    (daemon, gh)
}

fn search(q: &str) -> Vec<String> {
    SEARCH
        .iter()
        .map(|arg| (*arg).to_owned())
        .chain(["-f".to_owned(), format!("q={q}")])
        .collect()
}

fn search_page(q: &str, page: u64) -> Vec<String> {
    search(q)
        .into_iter()
        .chain(["-f".to_owned(), format!("page={page}")])
        .collect()
}

fn full(args: Vec<String>) -> Vec<String> {
    args.into_iter().chain(PAGE.map(str::to_owned)).collect()
}

fn rule(args: Vec<String>, stdout: &str) -> GhRule {
    GhRule {
        args,
        stdout: stdout.to_owned(),
        stderr: String::new(),
        exit: 0,
    }
}

fn git(daemon: &Daemon, cwd: &Path, args: &[&str]) {
    let status = daemon
        .sandbox()
        .command("/usr/bin/git")
        .envs(daemon.sandbox().isolated_git())
        .current_dir(cwd)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn app(daemon: &Daemon) -> PathBuf {
    let app = daemon.sandbox().root().join("app");
    std::fs::create_dir(&app).unwrap();
    git(daemon, &app, &["init"]);
    git(
        daemon,
        &app,
        &["remote", "add", "origin", "git@github.com:acme/app.git"],
    );
    app
}

async fn scope(client: &TestClient, projects: &[&Path]) {
    let projects: Vec<String> = projects
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::InboxScope,
            value: serde_json::json!({
                "projects": projects, "project": "",
                "filters": {"assignedToMe": false, "hiddenProjects": [], "hiddenKinds": [],
                    "time": "all",
                    "status": {"open": false, "draft": false, "closed": false, "merged": false}},
            }),
        })
        .await
        .unwrap();
}

async fn list(client: &TestClient, projects: &[&Path], state: StateFilter) -> InboxList {
    page(client, projects, state, &[]).await
}

async fn page(
    client: &TestClient,
    projects: &[&Path],
    state: StateFilter,
    cursor: &[&str],
) -> InboxList {
    client
        .call::<InboxListGet>(InboxListParams {
            projects: projects
                .iter()
                .map(|path| InboxProject {
                    path: path.to_string_lossy().into_owned(),
                })
                .collect(),
            query: InboxQuery {
                assigned_to_me: false,
                state,
                search: String::new(),
                review_requested: false,
            },
            force: Some(true),
            cursors: cursor
                .iter()
                .map(|cursor| ("github".to_owned(), (*cursor).to_owned()))
                .collect::<BTreeMap<_, _>>(),
        })
        .await
        .unwrap()
}

const PULLS: &str = r#"{"total_count":240,"incomplete_results":false,"items":[
  {"number":7,"title":"Add parser","html_url":"https://github.com/acme/app/pull/7","state":"open",
   "created_at":"2026-10-01T09:00:00Z","updated_at":"2026-10-12T09:00:00Z",
   "labels":[{"name":"bug","color":"d73a4a"}],"assignees":[],"user":{"login":"octo"},"draft":true,
   "repository_url":"https://api.github.com/repos/acme/app","pull_request":{"merged_at":null}},
  {"number":5,"title":"Ship it","html_url":"https://github.com/acme/app/pull/5","state":"closed",
   "created_at":"2026-10-02T09:00:00Z","updated_at":"2026-10-11T09:00:00Z","labels":[],
   "assignees":null,"user":{"login":"Mona"},"draft":false,
   "repository_url":"https://api.github.com/repos/acme/app",
   "pull_request":{"merged_at":"2026-10-11T09:00:00Z"}}]}"#;

const ONE_PULL: &str = r#"{"total_count":1,"incomplete_results":false,"items":[
  {"number":7,"title":"Add parser","html_url":"https://github.com/acme/app/pull/7","state":"open",
   "created_at":"2026-10-01T09:00:00Z","updated_at":"2026-10-12T09:00:00Z","labels":[],
   "assignees":[],"user":{"login":"octo"},"draft":false,
   "repository_url":"https://api.github.com/repos/acme/app","pull_request":{"merged_at":null}}]}"#;

const ISSUES: &str = r#"{"total_count":1,"incomplete_results":false,"items":[
  {"number":3,"title":"Crash","html_url":"https://github.com/acme/app/issues/3","state":"closed",
   "state_reason":"not_planned","created_at":"2026-10-03T09:00:00Z",
   "updated_at":"2026-10-10T09:00:00Z","labels":[],"assignees":[{"login":"mona"}],
   "user":{"login":"octo"},"repository_url":"https://api.github.com/repos/acme/app"}]}"#;

const NO_ISSUES: &str = r#"{"total_count":0,"incomplete_results":false,"items":[]}"#;

const UNREAD: &str = r#"[
  {"id":"301","unread":true,"reason":"review_requested","updated_at":"2026-10-12T09:00:00Z",
   "last_read_at":null,"subject":{"title":"Add parser","type":"PullRequest",
   "url":"https://api.github.com/repos/Acme/App/pulls/7","latest_comment_url":null}},
  {"id":"302","unread":true,"reason":"assign","updated_at":"2026-10-10T09:00:00Z",
   "last_read_at":null,"subject":{"title":"Crash","type":"Issue",
   "url":"https://api.github.com/repos/acme/app/issues/3","latest_comment_url":null}},
  {"id":"303","unread":true,"reason":"subscribed","updated_at":"2026-10-09T09:00:00Z",
   "last_read_at":null,"subject":{"title":"v1","type":"Release",
   "url":"https://api.github.com/repos/acme/app/releases/1","latest_comment_url":null}},
  {"id":"304","unread":true,"reason":"mention","updated_at":"2026-10-09T09:00:00Z",
   "last_read_at":null,"subject":{"title":"Elsewhere","type":"PullRequest",
   "url":"https://api.github.com/repos/acme/web/pulls/5","latest_comment_url":null}},
  {"id":"305","unread":false,"reason":"author","updated_at":"2026-10-11T09:00:00Z",
   "last_read_at":"2026-10-11T10:00:00Z","subject":{"title":"Ship it","type":"PullRequest",
   "url":"https://api.github.com/repos/acme/app/pulls/5","latest_comment_url":null}}]"#;

#[tokio::test(flavor = "multi_thread")]
async fn the_list_searches_the_projects_repositories_and_dots_their_unread_threads() {
    let (daemon, gh) = daemon(&[
        rule(search("is:pr repo:acme/app"), PULLS),
        rule(search("is:issue repo:acme/app"), ISSUES),
        rule(NOTIFICATIONS.map(str::to_owned).to_vec(), UNREAD),
    ]);
    let app = app(&daemon);
    let plain = daemon.sandbox().root().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let client = daemon.connect().await;

    let listed = list(&client, &[&plain, &app], StateFilter::All).await;

    let app_path = app.to_string_lossy().into_owned();
    let seen: Vec<_> = listed
        .items
        .iter()
        .map(|item| {
            (
                item.repo.as_str(),
                item.kind,
                item.number,
                item.state.as_str(),
                item.project_path.as_str(),
                item.unread,
                item.notification_id.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (
                "acme/app",
                InboxKind::Pr,
                7,
                "open",
                app_path.as_str(),
                Some(true),
                Some("301")
            ),
            (
                "acme/app",
                InboxKind::Pr,
                5,
                "merged",
                app_path.as_str(),
                Some(false),
                None
            ),
            (
                "acme/app",
                InboxKind::Issue,
                3,
                "closed",
                app_path.as_str(),
                Some(true),
                Some("302")
            ),
        ]
    );
    assert!(listed.items[0].draft);
    assert_eq!(listed.items[2].state_reason.as_deref(), Some("not_planned"));
    assert!(listed.errors.is_empty(), "{:?}", listed.errors);
    assert!(listed.capped.is_empty(), "{:?}", listed.capped);
    assert_eq!(
        listed.next["github"], "2:0",
        "only the pull requests have more"
    );

    let mut expected: Vec<Vec<String>> = vec![
        full(search("is:pr repo:acme/app")),
        full(search("is:issue repo:acme/app")),
        NOTIFICATIONS.map(str::to_owned).to_vec(),
        REPO_VIEW.map(str::to_owned).to_vec(),
    ];
    expected.sort();
    let mut calls: Vec<Vec<String>> = gh.calls().into_iter().map(|call| call.args).collect();
    calls.sort();
    assert_eq!(calls, expected, "the plain folder is never put to gh");
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_project_nothing_is_searched() {
    let (daemon, gh) = daemon(&[rule(SEARCH.map(str::to_owned).to_vec(), ONE_PULL)]);
    let plain = daemon.sandbox().root().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let desktop = daemon.connect_desktop(None).await;

    for projects in [Vec::new(), vec![plain.as_path()]] {
        let listed = list(&desktop, &projects, StateFilter::Open).await;
        assert!(listed.items.is_empty(), "{:?}", listed.items);
        assert!(listed.errors.is_empty(), "{:?}", listed.errors);
        assert!(listed.next.is_empty(), "{:?}", listed.next);
    }
    let mut inbox = desktop
        .subscribe::<InboxTopic>(InboxTopicParams {})
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = inbox.next().await else {
        panic!("the inbox topic opened with something else than a snapshot");
    };
    assert!(data.items.is_empty(), "{:?}", data.items);
    assert!(gh.calls().is_empty(), "{:?}", gh.calls());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rate_limited_search_reports_githubs_message() {
    let (daemon, gh) = daemon(&[GhRule {
        args: SEARCH.map(str::to_owned).to_vec(),
        stdout: String::new(),
        stderr: "gh: API rate limit exceeded for user ID 1. (HTTP 403)\n".to_owned(),
        exit: 1,
    }]);
    let app = app(&daemon);
    let client = daemon.connect().await;

    let limited = list(&client, &[&app], StateFilter::Open).await;
    assert_eq!(
        limited.errors["github"],
        "gh: API rate limit exceeded for user ID 1. (HTTP 403)"
    );
    assert!(limited.items.is_empty());
    assert_eq!(
        gh.calls().len(),
        4,
        "the repository, two searches and the notifications"
    );
}

fn rows(total: u64, items: &[(u64, bool)]) -> String {
    let rows: Vec<String> = items
        .iter()
        .map(|(number, pull)| {
            let (path, pull) = if *pull {
                ("pull", r#","pull_request":{"merged_at":null}"#)
            } else {
                ("issues", "")
            };
            format!(
                r#"{{"number":{number},"title":"Item {number}","html_url":"https://github.com/acme/app/{path}/{number}",
                "state":"open","created_at":"2026-10-01T09:00:00Z","updated_at":"2026-09-{:02}T09:00:00Z",
                "labels":[],"assignees":[],"user":{{"login":"octo"}},"draft":false,
                "repository_url":"https://api.github.com/repos/acme/app"{pull}}}"#,
                number % 28 + 1
            )
        })
        .collect();
    format!(
        r#"{{"total_count":{total},"incomplete_results":false,"items":[{}]}}"#,
        rows.join(",")
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn later_pages_run_the_searches_with_more_until_githubs_1000_results() {
    const PULLS_Q: &str = "is:pr is:open repo:acme/app";
    const ISSUES_Q: &str = "is:issue is:open repo:acme/app";
    let (daemon, gh) = daemon(&[
        rule(NOTIFICATIONS.map(str::to_owned).to_vec(), UNREAD),
        rule(
            search_page(PULLS_Q, 2),
            &rows(1841, &[(9, true), (7, true)]),
        ),
        rule(search_page(ISSUES_Q, 2), &rows(866, &[(8, false)])),
        rule(search_page(PULLS_Q, 9), &rows(1841, &[(2, true)])),
        rule(search_page(ISSUES_Q, 9), &rows(866, &[(1, false)])),
        rule(search_page(PULLS_Q, 10), &rows(1841, &[(4, true)])),
    ]);
    let app = app(&daemon);
    let client = daemon.connect().await;

    let second = page(&client, &[&app], StateFilter::Open, &["2:0,1"]).await;
    assert!(second.errors.is_empty(), "{:?}", second.errors);
    let app_path = app.to_string_lossy().into_owned();
    let listed: Vec<_> = second
        .items
        .iter()
        .map(|item| {
            (
                item.number,
                item.kind,
                item.unread,
                item.project_path.as_str(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            (9, InboxKind::Pr, Some(false), app_path.as_str()),
            (8, InboxKind::Issue, Some(false), app_path.as_str()),
            (7, InboxKind::Pr, Some(true), app_path.as_str()),
        ]
    );
    assert_eq!(second.next["github"], "3:0,1");
    let cap = "GitHub search lists at most the 1000 most recently updated pull requests: \
               max_inbox_search_results=1000, asked for 1841";
    assert_eq!(second.capped["github"], cap);

    let ninth = page(&client, &[&app], StateFilter::Open, &["9:0,1"]).await;
    assert_eq!(ninth.items.len(), 2);
    assert_eq!(ninth.next["github"], "10:0", "the issue search ends at 866");

    let tenth = page(&client, &[&app], StateFilter::Open, &["10:0"]).await;
    assert_eq!(tenth.items.len(), 1);
    assert!(tenth.next.is_empty(), "GitHub serves no 11th page");
    assert_eq!(tenth.capped["github"], cap);

    let mut searched: Vec<Vec<String>> = gh
        .calls()
        .into_iter()
        .map(|call| call.args)
        .filter(|args| args.starts_with(&SEARCH.map(str::to_owned)))
        .collect();
    let mut expected: Vec<Vec<String>> = [
        search_page(PULLS_Q, 2),
        search_page(ISSUES_Q, 2),
        search_page(PULLS_Q, 9),
        search_page(ISSUES_Q, 9),
        search_page(PULLS_Q, 10),
    ]
    .into_iter()
    .map(full)
    .collect();
    searched.sort();
    expected.sort();
    assert_eq!(searched, expected);

    let refused = page(&client, &[&app], StateFilter::Open, &["11:0"]).await;
    assert_eq!(refused.errors["github"], "Invalid inbox cursor: 11:0");
    let after = page(&client, &[&app], StateFilter::Open, &["10:0"]).await;
    assert!(after.errors.is_empty(), "{:?}", after.errors);
}

async fn topic_until(
    inbox: &mut TestSubscription<InboxTopic>,
    done: impl Fn(&InboxSnapshot) -> bool,
) -> InboxSnapshot {
    loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = inbox.next().await else {
            panic!("the inbox topic went on with something else than its value");
        };
        if done(&data) {
            return data;
        }
    }
}

async fn polled(
    rules: &[GhRule],
) -> (
    Daemon,
    FakeGh,
    PathBuf,
    TestClient,
    TestSubscription<InboxTopic>,
    InboxSnapshot,
) {
    let mut all = rules.to_vec();
    all.extend([
        rule(NOTIFICATIONS.map(str::to_owned).to_vec(), UNREAD),
        rule(MARK_READ.map(str::to_owned).to_vec(), ""),
        rule(search("is:pr repo:acme/app"), ONE_PULL),
        rule(search("is:issue repo:acme/app"), NO_ISSUES),
    ]);
    let (daemon, gh) = daemon(&all);
    let app = app(&daemon);
    let desktop = daemon.connect_desktop(None).await;
    scope(&desktop, &[&app]).await;
    let mut inbox = desktop
        .subscribe::<InboxTopic>(InboxTopicParams {})
        .await
        .unwrap();
    let listed = topic_until(&mut inbox, |data| !data.items.is_empty()).await;
    (daemon, gh, app, desktop, inbox, listed)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_unscoped_poll_skips_folders_the_user_never_added() {
    let (daemon, _gh) = daemon(&[
        rule(NOTIFICATIONS.map(str::to_owned).to_vec(), UNREAD),
        rule(search("is:pr repo:acme/app"), ONE_PULL),
        rule(search("is:issue repo:acme/app"), NO_ISSUES),
    ]);
    let app = app(&daemon);
    let desktop = daemon.connect_desktop(None).await;
    let cwd = || ProjectsOpenParams {
        app: None,
        cwd: app.to_string_lossy().into_owned(),
    };
    let worked = desktop.call::<ProjectsOpen>(cwd()).await.unwrap();
    assert!(worked.unlisted, "{worked:?}");
    let mut inbox = desktop
        .subscribe::<InboxTopic>(InboxTopicParams {})
        .await
        .unwrap();

    scope(&desktop, &[&app]).await;
    topic_until(&mut inbox, |data| !data.items.is_empty()).await;
    desktop
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::InboxScope,
            value: serde_json::Value::Null,
        })
        .await
        .unwrap();
    topic_until(&mut inbox, |data| data.items.is_empty()).await;

    let added = desktop.call::<ProjectsAdd>(cwd()).await.unwrap();
    assert_eq!(
        (added.id.as_str(), added.unlisted),
        (worked.id.as_str(), false)
    );
    let listed = topic_until(&mut inbox, |data| !data.items.is_empty()).await;
    assert_eq!(listed.items[0].item.number, 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_dot_is_the_threads_unread_and_mark_read_patches_the_thread() {
    let (_daemon, gh, _app, desktop, mut inbox, listed) = polled(&[]).await;
    let [item] = listed.items.as_slice() else {
        panic!("one item: {:?}", listed.items);
    };
    assert_eq!(item.item.number, 7);
    assert!(item.unseen, "an unread thread shows the dot");

    let key = "github:acme/app:pr:7";
    desktop
        .call::<InboxSeenMark>(InboxSeenMarkParams {
            entries: vec![InboxSeenEntry {
                key: key.to_owned(),
                updated_at: "2026-10-12T09:00:00Z".to_owned(),
            }],
        })
        .await
        .unwrap();
    let seen = topic_until(&mut inbox, |data| data.seen.items.contains_key(key)).await;
    assert!(seen.items[0].unseen, "a seen mark doesn't read the thread");

    let refused = desktop
        .call::<InboxMarkRead>(InboxMarkReadParams {
            provider: ForgeId::new("github"),
            notification_ids: vec!["301/../../user".to_owned()],
        })
        .await;
    let Err(CallError::Server(refused)) = refused else {
        panic!("a path in a thread id is refused: {refused:?}");
    };
    assert_eq!(refused.code, ErrorCode::BadRequest);

    desktop
        .call::<InboxMarkRead>(InboxMarkReadParams {
            provider: ForgeId::new("github"),
            notification_ids: vec!["301".to_owned()],
        })
        .await
        .unwrap();
    let read = topic_until(&mut inbox, |data| !data.items[0].unseen).await;
    assert_eq!(read.items[0].item.unread, Some(false));
    assert_eq!(read.items[0].item.notification_id, None);

    let patched: Vec<Vec<String>> = gh
        .calls()
        .into_iter()
        .map(|call| call.args)
        .filter(|args| args.contains(&"PATCH".to_owned()))
        .collect();
    assert_eq!(
        patched,
        [[
            "api",
            "--hostname",
            "github.com",
            "--method",
            "PATCH",
            "notifications/threads/301"
        ]
        .map(str::to_owned)
        .to_vec()]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mark_that_fails_for_some_threads_names_them_and_keeps_the_rest_read() {
    let mut refused_patch = MARK_READ.map(str::to_owned).to_vec();
    refused_patch.push("notifications/threads/302".to_owned());
    let (_daemon, _gh, app, desktop, mut inbox, listed) = polled(&[GhRule {
        args: refused_patch,
        stdout: String::new(),
        stderr: "gh: Not Found (HTTP 404)".to_owned(),
        exit: 1,
    }])
    .await;
    assert!(listed.items[0].unseen);

    let none = desktop
        .call::<InboxMarkRead>(InboxMarkReadParams {
            provider: ForgeId::new("github"),
            notification_ids: vec!["302".to_owned()],
        })
        .await;
    let Err(CallError::Server(none)) = none else {
        panic!("a call that marked nothing fails: {none:?}");
    };
    assert!(none.message.contains("Not Found"), "{}", none.message);

    let some = desktop
        .call::<InboxMarkRead>(InboxMarkReadParams {
            provider: ForgeId::new("github"),
            notification_ids: vec!["301".to_owned(), "302".to_owned()],
        })
        .await
        .unwrap();
    let [failed] = some.failed.as_slice() else {
        panic!("one thread failed: {:?}", some.failed);
    };
    assert_eq!(failed.notification_id, "302");
    assert!(
        failed.error.message.contains("Not Found"),
        "{}",
        failed.error.message
    );

    let read = topic_until(&mut inbox, |data| !data.items[0].unseen).await;
    assert_eq!(read.items[0].item.unread, Some(false));
    let relisted = list(&desktop, &[&app], StateFilter::All).await;
    let shown: Vec<(u64, Option<bool>)> = relisted
        .items
        .iter()
        .map(|item| (item.number, item.unread))
        .collect();
    assert_eq!(
        shown,
        [(7, Some(false))],
        "a relist with GitHub's unchanged answer keeps the marked thread read"
    );
}
