use super::*;
use minicode_forges::forge::{ForgeDescriptor, ItemLinks};

#[derive(Default)]
struct LimitedSource(AtomicU64);

#[async_trait::async_trait]
impl WorkItemSource for LimitedSource {
    async fn status(&self) -> ForgeResult<ProviderStatus> {
        Ok(ProviderStatus {
            connected: true,
            ..Default::default()
        })
    }
    async fn repositories(&self, cwd: &str) -> ForgeResult<Vec<String>> {
        Ok(vec![format!("group{}", cwd)])
    }
    async fn items(&self, _: &ItemScope, _: &ItemQuery) -> ForgeResult<Vec<InboxItem>> {
        if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
            return Ok(Vec::new());
        }
        Err(ForgeError::RateLimited {
            retry_at: Some(100_000),
            error: BackendError::new(ErrorCode::Unavailable, "rate limit")
                .with_reason("rate_limited"),
        })
    }
    async fn details(&self, _: &ItemRef) -> ForgeResult<ItemDetails> {
        panic!("unexpected details")
    }
    async fn thread(&self, _: &ItemRef) -> ForgeResult<InboxThread> {
        panic!("unexpected thread")
    }
    async fn comment(&self, _: &ItemRef, _: &str, _: Option<&str>) -> ForgeResult<String> {
        panic!("unexpected comment")
    }
    fn check_comment(&self, _: &ItemRef, _: &str, _: Option<&str>) -> ForgeResult<()> {
        panic!("unexpected comment")
    }
}
fn gitlab() -> &'static ForgeDescriptor {
    static DESCRIPTOR: ForgeDescriptor = ForgeDescriptor {
        id: ForgeId::new("gitlab"),
        label: "GitLab",
        short_label: "GitLab",
        caps: ForgeCaps {
            configure: true,
            diff: true,
            item: false,
            cached_views: false,
            search_lists: false,
            notifications: false,
            poll_on_configure: false,
        },
        events: minicode_forges::forge::EventWords {
            trigger: minicode_protocol::automations::AutomationTriggerKind::Gitlab,
            issue: Some("issue_opened"),
            pr: Some("merge_request_opened"),
            draft_pr: None,
            review_requested: None,
            assigned_to_me: None,
            pr_noun: "merge request",
        },
    };
    &DESCRIPTOR
}

impl Forge for LimitedSource {
    fn descriptor(&self) -> &ForgeDescriptor {
        gitlab()
    }
    fn tracker(&self) -> Option<&dyn WorkItemSource> {
        Some(self)
    }
    fn code_host(&self) -> Option<&dyn CodeHost> {
        None
    }
    fn links(&self) -> Option<&dyn ItemLinks> {
        None
    }
}

struct AssignedSource {
    count: u64,
    asked: Mutex<Vec<(bool, ItemQuery)>>,
}

#[async_trait::async_trait]
impl WorkItemSource for AssignedSource {
    async fn status(&self) -> ForgeResult<ProviderStatus> {
        Ok(ProviderStatus {
            connected: true,
            ..Default::default()
        })
    }
    async fn repositories(&self, _: &str) -> ForgeResult<Vec<String>> {
        Ok(vec!["group/project".to_owned()])
    }
    async fn items(&self, scope: &ItemScope, query: &ItemQuery) -> ForgeResult<Vec<InboxItem>> {
        let repository = matches!(scope, ItemScope::Repository { .. });
        self.asked.lock().unwrap().push((repository, query.clone()));
        Ok((1..=self.count)
            .map(|number| {
                serde_json::from_value(serde_json::json!({
                    "provider": "gitlab", "kind": query.kind.unwrap().as_str(),
                    "number": number, "title": "T", "url": "", "state": "open",
                    "updatedAt": "", "labels": [], "assignees": [], "draft": false,
                    "repo": "group/project", "projectPath": "",
                }))
                .unwrap()
            })
            .collect())
    }
    async fn details(&self, _: &ItemRef) -> ForgeResult<ItemDetails> {
        panic!("unexpected details")
    }
    async fn thread(&self, _: &ItemRef) -> ForgeResult<InboxThread> {
        panic!("unexpected thread")
    }
    async fn comment(&self, _: &ItemRef, _: &str, _: Option<&str>) -> ForgeResult<String> {
        panic!("unexpected comment")
    }
    fn check_comment(&self, _: &ItemRef, _: &str, _: Option<&str>) -> ForgeResult<()> {
        panic!("unexpected comment")
    }
}

impl Forge for AssignedSource {
    fn descriptor(&self) -> &ForgeDescriptor {
        gitlab()
    }
    fn tracker(&self) -> Option<&dyn WorkItemSource> {
        Some(self)
    }
    fn code_host(&self) -> Option<&dyn CodeHost> {
        None
    }
    fn links(&self) -> Option<&dyn ItemLinks> {
        None
    }
}

async fn watch_list(count: u64, query: serde_json::Value) -> (Listing, Arc<AssignedSource>) {
    let source = Arc::new(AssignedSource {
        count,
        asked: Mutex::new(Vec::new()),
    });
    let forges = Forges::new(
        vec![source.clone()],
        tokio_util::sync::CancellationToken::new(),
    );
    let items = WorkItems::new(forges, minicode_kernel::ManualClock::new(1_000).clock());
    let query = serde_json::from_value(query).unwrap();
    let listing = items.list_all(&["/project".to_owned()], &query).await;
    (listing, source)
}

#[tokio::test]
async fn a_repository_forges_watch_list_reads_assigned_items_and_not_todos() {
    let (listing, source) = watch_list(
        1,
        serde_json::json!({"assignedToMe":true,"state":"open","search":""}),
    )
    .await;
    let asked = source.asked.lock().unwrap();
    assert_eq!(asked.len(), 2, "{asked:?}");
    for (repository, query) in asked.iter() {
        assert!(*repository, "{query:?}");
        assert!(query.assigned_to_me);
        assert_eq!(query.limit, Some(WATCH_PAGE));
    }
    assert!(listing.complete.contains(&gitlab().id));
    assert!(listing.list.capped.is_empty());
    assert_eq!(listing.list.items.len(), 2);
}

#[tokio::test]
async fn a_full_watch_page_is_capped_naming_its_limit() {
    let (listing, _) = watch_list(
        u64::from(WATCH_PAGE),
        serde_json::json!({"assignedToMe":true,"state":"open","search":""}),
    )
    .await;
    let cap = &listing.list.capped["gitlab"];
    assert!(
        cap.ends_with("max_inbox_watch_page=100, asked for 100"),
        "{cap}"
    );
}

#[tokio::test]
async fn a_repository_forge_lists_nothing_for_review_requests_without_asking() {
    let (listing, source) = watch_list(
        1,
        serde_json::json!({"assignedToMe":false,"state":"open","search":"","reviewRequested":true}),
    )
    .await;
    assert!(source.asked.lock().unwrap().is_empty());
    assert!(listing.list.items.is_empty());
    assert!(listing.complete.contains(&gitlab().id));
}

#[tokio::test]
async fn a_failed_batch_stops_unsent_jobs_and_remains_visible_beside_success() {
    let source = Arc::new(LimitedSource::default());
    let forges = Forges::new(
        vec![source.clone()],
        tokio_util::sync::CancellationToken::new(),
    );
    let items = WorkItems::new(forges, minicode_kernel::ManualClock::new(1_000).clock());
    let paths = (0..8).map(|n| format!("/project{n}")).collect::<Vec<_>>();
    let query: InboxQuery =
        serde_json::from_value(serde_json::json!({"assignedToMe":false,"state":"all","search":""}))
            .unwrap();
    let collected = items
        .fetch_repositories(&*source, &*source, &paths, &query, false)
        .await;
    assert_eq!(
        source.0.load(Ordering::SeqCst),
        2,
        "unsent requests must stay unsent"
    );
    assert!(!collected.complete);
    assert!(collected.error.as_deref().unwrap().contains("rate limit"));
    assert!(matches!(collected.outcome, Some(Outcome::Limited(..))));
}

#[derive(Default)]
struct FlakySource {
    failing: std::sync::atomic::AtomicBool,
    calls: AtomicU64,
}

#[async_trait::async_trait]
impl WorkItemSource for FlakySource {
    async fn status(&self) -> ForgeResult<ProviderStatus> {
        Ok(ProviderStatus {
            connected: true,
            ..Default::default()
        })
    }
    async fn repositories(&self, cwd: &str) -> ForgeResult<Vec<String>> {
        Ok(if cwd == "/plain" {
            Vec::new()
        } else {
            vec!["fixture/demo".to_owned()]
        })
    }
    async fn items(&self, _: &ItemScope, query: &ItemQuery) -> ForgeResult<Vec<InboxItem>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.failing.load(Ordering::SeqCst) {
            return Err(ForgeError::Refused(BackendError::new(
                ErrorCode::Unavailable,
                "fixture refused the list",
            )));
        }
        if query.kind != Some(WorkItemKind::Pr) {
            return Ok(Vec::new());
        }
        Ok(vec![
            serde_json::from_value(serde_json::json!({
                "provider": "gitlab", "kind": "pr", "number": 12, "title": "Add subtract helper",
                "url": "https://example.com/fixture/demo/pull/12", "state": "open",
                "updatedAt": "2026-10-09T11:00:00Z", "labels": [], "assignees": [],
                "draft": false, "repo": "fixture/demo", "projectPath": "/project",
            }))
            .unwrap(),
        ])
    }
    async fn details(&self, _: &ItemRef) -> ForgeResult<ItemDetails> {
        panic!("unexpected details")
    }
    async fn thread(&self, _: &ItemRef) -> ForgeResult<InboxThread> {
        panic!("unexpected thread")
    }
    async fn comment(&self, _: &ItemRef, _: &str, _: Option<&str>) -> ForgeResult<String> {
        panic!("unexpected comment")
    }
    fn check_comment(&self, _: &ItemRef, _: &str, _: Option<&str>) -> ForgeResult<()> {
        panic!("unexpected comment")
    }
}
impl Forge for FlakySource {
    fn descriptor(&self) -> &ForgeDescriptor {
        gitlab()
    }
    fn tracker(&self) -> Option<&dyn WorkItemSource> {
        Some(self)
    }
    fn code_host(&self) -> Option<&dyn CodeHost> {
        None
    }
    fn links(&self) -> Option<&dyn ItemLinks> {
        None
    }
}

#[tokio::test]
async fn a_failing_or_held_back_forge_keeps_its_last_listed_items() {
    let source = Arc::new(FlakySource::default());
    let forges = Forges::new(
        vec![source.clone()],
        tokio_util::sync::CancellationToken::new(),
    );
    let items = WorkItems::new(forges, minicode_kernel::ManualClock::new(1_000).clock());
    let projects = vec!["/project".to_owned()];
    let query: InboxQuery = serde_json::from_value(
        serde_json::json!({"assignedToMe":false,"state":"open","search":""}),
    )
    .unwrap();
    let numbers = |listing: &Listing| {
        listing
            .list
            .items
            .iter()
            .map(|item| item.number)
            .collect::<Vec<_>>()
    };

    let good = items.list(&projects, &query, true).await;
    assert_eq!(numbers(&good), [12]);
    assert!(good.list.errors.is_empty());

    source.failing.store(true, Ordering::SeqCst);
    let failed = items.list(&projects, &query, true).await;
    assert_eq!(numbers(&failed), [12]);
    assert!(failed.list.errors["gitlab"].contains("fixture refused the list"));
    assert!(failed.complete.is_empty());

    let held = items.list(&projects, &query, true).await;
    assert_eq!(numbers(&held), [12]);
    let message = &held.list.errors["gitlab"];
    assert!(message.contains("fixture refused the list"), "{message}");
    assert!(message.contains("asks again in"), "{message}");
    assert!(held.complete.is_empty());
}

#[tokio::test]
async fn the_uncached_list_leaves_the_displays_answer_alone() {
    let source = Arc::new(FlakySource::default());
    let forges = Forges::new(
        vec![source.clone()],
        tokio_util::sync::CancellationToken::new(),
    );
    let items = WorkItems::new(forges, minicode_kernel::ManualClock::new(1_000).clock());
    let shown = vec!["/project".to_owned()];
    let all: InboxQuery =
        serde_json::from_value(serde_json::json!({"assignedToMe":false,"state":"all","search":""}))
            .unwrap();
    let open: InboxQuery =
        serde_json::from_value(serde_json::json!({"assignedToMe":true,"state":"open","search":""}))
            .unwrap();
    let numbers = |listing: &Listing| {
        listing
            .list
            .items
            .iter()
            .map(|item| item.number)
            .collect::<Vec<_>>()
    };

    assert_eq!(numbers(&items.list(&shown, &open, true).await), [12]);
    let calls = source.calls.load(Ordering::SeqCst);
    items.list_uncached(&["/trigger".to_owned()], &all).await;
    assert!(source.calls.load(Ordering::SeqCst) > calls);

    let calls = source.calls.load(Ordering::SeqCst);
    assert_eq!(numbers(&items.list(&shown, &open, false).await), [12]);
    assert_eq!(
        source.calls.load(Ordering::SeqCst),
        calls,
        "the display's answer is still reused"
    );

    source.failing.store(true, Ordering::SeqCst);
    let failed = items.list(&shown, &open, true).await;
    assert_eq!(numbers(&failed), [12], "its items stay beside the error");
    assert!(failed.list.errors.contains_key("gitlab"));
}

struct SearchSource {
    limited: std::sync::atomic::AtomicBool,
    calls: AtomicU64,
    searched: Mutex<Vec<Vec<String>>>,
    notification_reads: AtomicU64,
    marked: Mutex<Vec<String>>,
    threads: Mutex<Vec<minicode_forges::forge::UnreadThread>>,
    refusals: Mutex<HashMap<String, ForgeError>>,
}

impl Default for SearchSource {
    fn default() -> SearchSource {
        SearchSource {
            limited: std::sync::atomic::AtomicBool::default(),
            calls: AtomicU64::default(),
            searched: Mutex::default(),
            notification_reads: AtomicU64::default(),
            marked: Mutex::default(),
            threads: Mutex::new(vec![thread_11("2026-10-05T11:00:00Z")]),
            refusals: Mutex::default(),
        }
    }
}

fn thread_11(updated_at: &str) -> minicode_forges::forge::UnreadThread {
    minicode_forges::forge::UnreadThread {
        repo: "Acme/App".to_owned(),
        kind: WorkItemKind::Pr,
        number: 5,
        id: "11".to_owned(),
        updated_at: updated_at.to_owned(),
    }
}

fn search_forge() -> &'static ForgeDescriptor {
    static DESCRIPTOR: ForgeDescriptor = ForgeDescriptor {
        id: ForgeId::new("github"),
        label: "GitHub",
        short_label: "GitHub",
        caps: ForgeCaps {
            configure: false,
            diff: true,
            item: true,
            cached_views: true,
            search_lists: true,
            notifications: true,
            poll_on_configure: false,
        },
        events: minicode_forges::forge::EventWords {
            trigger: minicode_protocol::automations::AutomationTriggerKind::Github,
            issue: Some("issue_opened"),
            pr: Some("pull_request_opened"),
            draft_pr: Some("draft_opened"),
            review_requested: None,
            assigned_to_me: None,
            pr_noun: "pull request",
        },
    };
    &DESCRIPTOR
}

#[async_trait::async_trait]
impl WorkItemSource for SearchSource {
    async fn status(&self) -> ForgeResult<ProviderStatus> {
        panic!("a searched list needs no status")
    }
    async fn repositories(&self, cwd: &str) -> ForgeResult<Vec<String>> {
        match cwd {
            "/app" => Ok(vec!["Acme/App".to_owned()]),
            "/lib" => Ok(vec!["other/lib".to_owned()]),
            "/plain" => Ok(Vec::new()),
            _ => Err(ForgeError::Refused(BackendError::new(
                ErrorCode::Unavailable,
                "gh: not a git repository",
            ))),
        }
    }
    async fn unread_threads(&self) -> ForgeResult<Vec<minicode_forges::forge::UnreadThread>> {
        self.notification_reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.threads.lock().unwrap().clone())
    }
    async fn mark_thread_read(&self, id: &str) -> ForgeResult<()> {
        if id == "99" {
            std::future::pending::<()>().await;
        }
        if let Some(error) = self.refusals.lock().unwrap().get(id) {
            return Err(error.clone());
        }
        self.marked.lock().unwrap().push(id.to_owned());
        Ok(())
    }
    async fn search_items(
        &self,
        repos: &[String],
        _: &InboxQuery,
        _: Option<&str>,
    ) -> ForgeResult<minicode_forges::forge::ItemPage> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.searched.lock().unwrap().push(repos.to_vec());
        if self.limited.load(Ordering::SeqCst) {
            return Err(ForgeError::RateLimited {
                retry_at: None,
                error: BackendError::new(
                    ErrorCode::Unavailable,
                    "API rate limit exceeded for user ID 1",
                )
                .with_reason("rate_limited"),
            });
        }
        let item = |repo: &str, number: u64| -> InboxItem {
            serde_json::from_value(serde_json::json!({
                "provider": "github", "kind": "pr", "number": number, "title": "Fix",
                "url": format!("https://github.com/{repo}/pull/{number}"), "state": "open",
                "updatedAt": format!("2026-10-0{number}T11:00:00Z"), "labels": [],
                "assignees": [], "draft": false, "repo": repo, "projectPath": "",
            }))
            .unwrap()
        };
        let asked = |repo: &str| repos.iter().any(|asked| asked.eq_ignore_ascii_case(repo));
        Ok(minicode_forges::forge::ItemPage {
            items: [item("acme/app", 5), item("other/lib", 7)]
                .into_iter()
                .filter(|item| asked(&item.repo))
                .collect(),
            capped: Vec::new(),
            next: None,
        })
    }
    async fn details(&self, _: &ItemRef) -> ForgeResult<ItemDetails> {
        panic!("unexpected details")
    }
    async fn thread(&self, _: &ItemRef) -> ForgeResult<InboxThread> {
        panic!("unexpected thread")
    }
    async fn comment(&self, _: &ItemRef, _: &str, _: Option<&str>) -> ForgeResult<String> {
        panic!("unexpected comment")
    }
    fn check_comment(&self, _: &ItemRef, _: &str, _: Option<&str>) -> ForgeResult<()> {
        panic!("unexpected comment")
    }
}

impl Forge for SearchSource {
    fn descriptor(&self) -> &ForgeDescriptor {
        search_forge()
    }
    fn tracker(&self) -> Option<&dyn WorkItemSource> {
        Some(self)
    }
    fn code_host(&self) -> Option<&dyn CodeHost> {
        None
    }
    fn links(&self) -> Option<&dyn ItemLinks> {
        None
    }
}

#[tokio::test]
async fn a_searched_list_holds_the_projects_repositories_and_tags_their_items() {
    let source = Arc::new(SearchSource::default());
    let clock = minicode_kernel::ManualClock::new(1_000);
    let items = account(&source, &clock);
    let query = open_query();
    let listed = items
        .list(
            &[
                "/broken".to_owned(),
                "/plain".to_owned(),
                "/app".to_owned(),
                "/lib".to_owned(),
            ],
            &query,
            true,
        )
        .await;
    assert_eq!(
        *source.searched.lock().unwrap(),
        [["Acme/App".to_owned(), "other/lib".to_owned()]]
    );
    let tagged: Vec<(&str, &str)> = listed
        .list
        .items
        .iter()
        .map(|item| (item.repo.as_str(), item.project_path.as_str()))
        .collect();
    assert_eq!(tagged, [("other/lib", "/lib"), ("acme/app", "/app")]);
    assert!(listed.list.errors.is_empty(), "{:?}", listed.list.errors);
    assert!(
        listed.complete.is_empty(),
        "a folder failed, so the list isn't whole"
    );
    assert!(items.inner.paced.waiting(source.descriptor()).is_none());

    let only_app = items.list(&["/app".to_owned()], &query, true).await;
    assert_eq!(only_app.list.items.len(), 1);
    assert_eq!(only_app.complete, [ForgeId::new("github")]);

    for projects in [Vec::new(), vec!["/plain".to_owned()]] {
        let empty = items.list(&projects, &query, true).await;
        assert!(empty.list.items.is_empty());
        assert!(empty.list.errors.is_empty(), "{:?}", empty.list.errors);
    }
    assert_eq!(source.calls.load(Ordering::SeqCst), 2, "nothing to search");
    assert!(items.inner.paced.waiting(source.descriptor()).is_none());
}

#[tokio::test]
async fn a_rate_limited_search_holds_the_forge_with_its_message() {
    let source = Arc::new(SearchSource::default());
    source.limited.store(true, Ordering::SeqCst);
    let forges = Forges::new(
        vec![source.clone()],
        tokio_util::sync::CancellationToken::new(),
    );
    let clock = minicode_kernel::ManualClock::new(1_000);
    let items = WorkItems::new(forges, clock.clock());
    let query: InboxQuery = serde_json::from_value(
        serde_json::json!({"assignedToMe":false,"state":"open","search":""}),
    )
    .unwrap();

    let limited = items.list(&projects(), &query, true).await;
    assert_eq!(
        limited.list.errors["github"],
        "API rate limit exceeded for user ID 1"
    );
    assert_eq!(source.calls.load(Ordering::SeqCst), 1);

    clock.set_ms(60_999);
    let held = items.list(&projects(), &query, true).await;
    assert_eq!(
        held.list.errors["github"],
        "GitHub rate limit reached: API rate limit exceeded for user ID 1. The Inbox asks \
             again in 1 s."
    );
    assert_eq!(
        source.calls.load(Ordering::SeqCst),
        1,
        "a held forge isn't asked"
    );

    clock.set_ms(61_000);
    source.limited.store(false, Ordering::SeqCst);
    let again = items.list(&projects(), &query, true).await;
    assert_eq!(source.calls.load(Ordering::SeqCst), 2);
    assert!(again.list.errors.is_empty(), "{:?}", again.list.errors);
    assert_eq!(again.list.items.len(), 2);
}

fn dots(items: &WorkItems, listing: &Listing) -> Vec<(u64, Option<bool>, Option<String>)> {
    let mut shown = listing.list.items.clone();
    items.settle(&mut shown);
    shown
        .iter()
        .map(|item| (item.number, item.unread, item.notification_id.clone()))
        .collect()
}

fn projects() -> Vec<String> {
    vec!["/app".to_owned(), "/lib".to_owned()]
}

fn open_query() -> InboxQuery {
    serde_json::from_value(serde_json::json!({"assignedToMe":false,"state":"open","search":""}))
        .unwrap()
}

fn account(source: &Arc<SearchSource>, clock: &minicode_kernel::ManualClock) -> WorkItems {
    let forges = Forges::new(
        vec![source.clone()],
        tokio_util::sync::CancellationToken::new(),
    );
    WorkItems::new(forges, clock.clock())
}

const GITHUB: ForgeId = ForgeId::new("github");

#[tokio::test]
async fn a_memo_keeps_its_most_recently_used_entries() {
    let source = Arc::new(SearchSource::default());
    let clock = minicode_kernel::ManualClock::new(1_000);
    let items = account(&source, &clock);
    let reads = Arc::new(AtomicU64::new(0));
    let read = |key: usize| {
        let (items, reads) = (items.clone(), reads.clone());
        async move {
            let fetch = async move {
                reads.fetch_add(1, Ordering::SeqCst);
                Ok(InboxDiff::default())
            }
            .boxed();
            items
                .memo(diffs, format!("pr-{key}"), Reuse::Any, fetch)
                .await
                .unwrap();
        }
    };
    for key in 0..INBOX_MEMO_ENTRIES {
        read(key).await;
    }
    read(0).await;
    assert_eq!(
        reads.load(Ordering::SeqCst),
        16,
        "a cached diff was read again"
    );
    read(INBOX_MEMO_ENTRIES).await;
    assert_eq!(items.cache().diffs.values.len(), INBOX_MEMO_ENTRIES);
    read(0).await;
    read(INBOX_MEMO_ENTRIES).await;
    assert_eq!(
        reads.load(Ordering::SeqCst),
        17,
        "a recent diff was evicted"
    );
    read(1).await;
    assert_eq!(reads.load(Ordering::SeqCst), 18, "the oldest diff was kept");
}

#[tokio::test]
async fn unread_threads_follow_the_poll_interval_and_mark_read_clears_them() {
    let source = Arc::new(SearchSource::default());
    let clock = minicode_kernel::ManualClock::new(1_000);
    let items = account(&source, &clock);
    let query = open_query();

    let first = items.list(&projects(), &query, true).await;
    assert_eq!(
        dots(&items, &first),
        [
            (7, Some(false), None),
            (5, Some(true), Some("11".to_owned()))
        ]
    );
    assert_eq!(source.notification_reads.load(Ordering::SeqCst), 1);
    clock.set_ms(60_999);
    items.list(&projects(), &query, true).await;
    assert_eq!(source.notification_reads.load(Ordering::SeqCst), 1);
    clock.set_ms(61_000);
    items.list(&projects(), &query, true).await;
    assert_eq!(source.notification_reads.load(Ordering::SeqCst), 2);

    let ids = items
        .hold_reads(GITHUB, &["11".to_owned(), "11".to_owned()])
        .unwrap();
    assert_eq!(ids, ["11"]);
    assert!(items.mark_read(GITHUB, &ids).await.is_empty());
    assert_eq!(*source.marked.lock().unwrap(), ["11"]);
    let cached = items.list(&projects(), &query, false).await;
    assert_eq!(
        dots(&items, &cached),
        [(7, Some(false), None), (5, Some(false), None)]
    );

    let many: Vec<String> = (0..101).map(|n| n.to_string()).collect();
    let error = items.hold_reads(GITHUB, &many).unwrap_err().into_error();
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(
        error
            .message
            .ends_with("max_inbox_mark_read=100, asked for 101"),
        "{}",
        error.message
    );
    assert!(
        !items.held_read(GITHUB, "0"),
        "a refused call holds nothing"
    );
    assert_eq!(source.marked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_marked_thread_stays_read_until_github_agrees_or_shows_newer_activity() {
    let source = Arc::new(SearchSource::default());
    let clock = minicode_kernel::ManualClock::new(1_000);
    let items = account(&source, &clock);
    let query = open_query();
    let unread_5 = (5, Some(true), Some("11".to_owned()));
    let read_5 = (5, Some(false), None);
    let fifth = |listing: &Listing| dots(&items, listing)[1].clone();

    let first = items.list(&projects(), &query, true).await;
    assert_eq!(fifth(&first), unread_5);
    let ids = items.hold_reads(GITHUB, &["11".to_owned()]).unwrap();
    assert_eq!(fifth(&first), read_5, "read while its mark runs");
    assert!(items.mark_read(GITHUB, &ids).await.is_empty());

    clock.set_ms(61_000);
    let stale = items.list(&projects(), &query, true).await;
    assert_eq!(source.notification_reads.load(Ordering::SeqCst), 2);
    assert_eq!(
        fifth(&stale),
        read_5,
        "a stale answer doesn't bring the dot back"
    );

    clock.set_ms(70_000);
    *source.threads.lock().unwrap() = vec![thread_11("2026-10-05T12:00:00Z")];
    items.clear_cache();
    let newer = items.list(&projects(), &query, true).await;
    assert_eq!(fifth(&newer), unread_5, "newer activity is unread again");

    let ids = items.hold_reads(GITHUB, &["11".to_owned()]).unwrap();
    assert!(items.mark_read(GITHUB, &ids).await.is_empty());
    clock.set_ms(70_000 + READ_HOLD_MS - 1);
    items.clear_cache();
    let held = items.list(&projects(), &query, true).await;
    assert_eq!(fifth(&held), read_5);
    clock.set_ms(70_000 + READ_HOLD_MS);
    assert_eq!(
        fifth(&held),
        unread_5,
        "GitHub's answer wins once the hold ends"
    );

    clock.set_ms(300_000);
    let ids = items.hold_reads(GITHUB, &["11".to_owned()]).unwrap();
    assert!(items.mark_read(GITHUB, &ids).await.is_empty());
    source.threads.lock().unwrap().clear();
    items.clear_cache();
    let agreed = items.list(&projects(), &query, true).await;
    assert_eq!(fifth(&agreed), (5, Some(false), None));
    *source.threads.lock().unwrap() = vec![thread_11("2026-10-05T12:00:00Z")];
    items.clear_cache();
    let unread_again = items.list(&projects(), &query, true).await;
    assert_eq!(
        fifth(&unread_again),
        unread_5,
        "marked unread on github.com"
    );
}

#[tokio::test]
async fn a_failed_or_dropped_mark_reads_unread_again_and_only_a_rate_limit_holds_github() {
    let source = Arc::new(SearchSource::default());
    let clock = minicode_kernel::ManualClock::new(1_000);
    let items = account(&source, &clock);
    let query = open_query();
    let listed = items.list(&projects(), &query, true).await;

    source.refusals.lock().unwrap().insert(
        "11".to_owned(),
        ForgeError::Refused(BackendError::new(
            ErrorCode::NotFound,
            "Not Found (HTTP 404)",
        )),
    );
    let ids = items
        .hold_reads(GITHUB, &["11".to_owned(), "12".to_owned()])
        .unwrap();
    let failed = items.mark_read(GITHUB, &ids).await;
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].0, "11");
    assert_eq!(failed[0].1.error().code, ErrorCode::NotFound);
    assert_eq!(*source.marked.lock().unwrap(), ["12"]);
    assert_eq!(
        dots(&items, &listed)[1],
        (5, Some(true), Some("11".to_owned()))
    );
    assert!(items.held_read(GITHUB, "12"));
    assert!(items.inner.paced.waiting(source.descriptor()).is_none());

    let ids = items.hold_reads(GITHUB, &["99".to_owned()]).unwrap();
    assert!(items.held_read(GITHUB, "99"));
    assert!(items.mark_read(GITHUB, &ids).now_or_never().is_none());
    assert!(!items.held_read(GITHUB, "99"), "a dropped call lets go");

    source.refusals.lock().unwrap().insert(
        "11".to_owned(),
        ForgeError::RateLimited {
            retry_at: None,
            error: BackendError::new(ErrorCode::Unavailable, "API rate limit exceeded")
                .with_reason("rate_limited"),
        },
    );
    let ids = items.hold_reads(GITHUB, &["11".to_owned()]).unwrap();
    assert_eq!(items.mark_read(GITHUB, &ids).await.len(), 1);
    assert!(!items.held_read(GITHUB, "11"));
    assert!(items.inner.paced.waiting(source.descriptor()).is_some());
}

#[test]
fn a_failed_batch_beside_a_listed_one_leaves_the_list_incomplete_not_failed() {
    let refused = || ForgeError::Refused(BackendError::new(ErrorCode::Unavailable, "no such repo"));
    let partial = collect(vec![Ok(Vec::new()), Err(refused())], &[]);
    assert_eq!(partial.error, None);
    assert!(!partial.complete);
    assert!(matches!(partial.outcome, Some(Outcome::Ok)));

    let all_failed = collect(vec![Err(refused()), Err(refused())], &[]);
    assert_eq!(all_failed.error.as_deref(), Some("no such repo"));
    assert!(matches!(all_failed.outcome, Some(Outcome::Failed(_))));
}
