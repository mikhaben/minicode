use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::forge::{PrDraft, unsupported};
use minicode_protocol::git::GitPr;
use minicode_protocol::inbox::{GithubCheckDetails, GithubChecks, InboxItem, PrAction};

const ROOT: &str = "/synthetic/app";

#[derive(Default)]
struct CountingHost {
    repo_reads: AtomicUsize,
    lookups: AtomicUsize,
    answers: Mutex<VecDeque<ForgeResult<Vec<CommitAuthor>>>>,
    gate: Option<Arc<Notify>>,
    end_next_lookup_early: std::sync::atomic::AtomicBool,
}

impl CountingHost {
    fn answering(answers: Vec<ForgeResult<Vec<CommitAuthor>>>) -> Arc<CountingHost> {
        Arc::new(CountingHost {
            answers: Mutex::new(answers.into()),
            ..CountingHost::default()
        })
    }

    fn counts(&self) -> (usize, usize) {
        (
            self.repo_reads.load(Ordering::SeqCst),
            self.lookups.load(Ordering::SeqCst),
        )
    }
}

#[async_trait]
impl CodeHost for CountingHost {
    async fn repo(&self, _root: &Path) -> Result<String, BackendError> {
        self.repo_reads.fetch_add(1, Ordering::SeqCst);
        Ok("acme/app".to_owned())
    }

    async fn current_pr(
        &self,
        _root: &Path,
        _cancel: &CancellationToken,
    ) -> Result<Option<GitPr>, BackendError> {
        Err(unsupported("Counting", "pull requests").into_error())
    }

    async fn create_pr(&self, _root: &Path, _draft: PrDraft<'_>) -> Result<String, BackendError> {
        Err(unsupported("Counting", "pull requests").into_error())
    }

    async fn pr_action(
        &self,
        _cwd: &str,
        _repo: &str,
        _number: u64,
        _action: PrAction,
    ) -> ForgeResult<InboxItem> {
        Err(unsupported("Counting", "pull requests"))
    }

    async fn checks(&self, _cwd: &str, _repo: &str, _number: u64) -> ForgeResult<GithubChecks> {
        Err(unsupported("Counting", "checks"))
    }

    async fn check_details(
        &self,
        _cwd: &str,
        _repo: &str,
        _job_id: &str,
    ) -> ForgeResult<GithubCheckDetails> {
        Err(unsupported("Counting", "checks"))
    }

    async fn commit_authors(&self, repo: &str) -> ForgeResult<Vec<CommitAuthor>> {
        assert_eq!(repo, "acme/app");
        self.lookups.fetch_add(1, Ordering::SeqCst);
        assert!(
            !self.end_next_lookup_early.swap(false, Ordering::SeqCst),
            "the lookup task ends without settling"
        );
        if let Some(gate) = &self.gate {
            gate.notified().await;
        }
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .expect("a scripted answer for every lookup")
    }
}

fn author(name: &str) -> CommitAuthor {
    CommitAuthor {
        email: format!("{name}@example.com"),
        login: Some(name.to_owned()),
        avatar_url: format!("https://avatars.githubusercontent.com/{name}?s=64"),
    }
}

fn emails(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| format!("{name}@example.com"))
        .collect()
}

fn unavailable() -> ForgeError {
    BackendError::new(ErrorCode::Unavailable, "gh is signed out").into()
}

async fn ask(
    cache: &AuthorCache,
    host: &Arc<CountingHost>,
    names: &[&str],
) -> ForgeResult<Vec<CommitAuthor>> {
    let host = host.clone();
    cache
        .authors(Path::new(ROOT), &emails(names), move |repo| {
            async move { fetch_authors(host.as_ref(), Path::new(ROOT), repo).await }.boxed()
        })
        .await
}

fn logins(authors: &[CommitAuthor]) -> Vec<&str> {
    authors
        .iter()
        .filter_map(|author| author.login.as_deref())
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_warm_request_inside_a_day_asks_the_host_nothing() {
    let host = CountingHost::answering(vec![Ok(vec![author("maya"), author("jonas")])]);
    let cache = AuthorCache::default();
    let cold = ask(&cache, &host, &["maya", "MAYA", "riley"])
        .await
        .unwrap();
    assert_eq!(logins(&cold), ["maya"]);
    assert_eq!(host.counts(), (1, 1));
    tokio::time::advance(ATTEMPT_FLOOR + Duration::from_secs(60)).await;
    let warm = ask(&cache, &host, &["jonas", "maya"]).await.unwrap();
    assert_eq!(logins(&warm), ["jonas", "maya"]);
    assert_eq!(host.counts(), (1, 1));
}

#[tokio::test(start_paused = true)]
async fn an_unknown_email_refetches_once_the_ten_minute_floor_passes() {
    let host = CountingHost::answering(vec![
        Ok(vec![author("maya")]),
        Ok(vec![author("maya"), author("riley")]),
    ]);
    let cache = AuthorCache::default();
    ask(&cache, &host, &["maya"]).await.unwrap();
    tokio::time::advance(Duration::from_secs(9 * 60)).await;
    let early = ask(&cache, &host, &["maya", "riley"]).await.unwrap();
    assert_eq!(logins(&early), ["maya"]);
    assert_eq!(host.counts(), (1, 1));
    tokio::time::advance(Duration::from_secs(60)).await;
    let later = ask(&cache, &host, &["maya", "riley"]).await.unwrap();
    assert_eq!(logins(&later), ["maya", "riley"]);
    assert_eq!(host.counts(), (1, 2));
}

#[tokio::test(start_paused = true)]
async fn a_failed_lookup_is_not_retried_inside_ten_minutes() {
    let host = CountingHost::answering(vec![Err(unavailable()), Ok(vec![author("maya")])]);
    let cache = AuthorCache::default();
    let error = ask(&cache, &host, &["maya"]).await.unwrap_err();
    assert_eq!(error.error().code, ErrorCode::Unavailable);
    tokio::time::advance(ATTEMPT_FLOOR - Duration::from_secs(1)).await;
    let paced = ask(&cache, &host, &["maya"]).await.unwrap_err();
    assert_eq!(paced.error().code, ErrorCode::Unavailable);
    assert_eq!(host.counts().1, 1);
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(
        logins(&ask(&cache, &host, &["maya"]).await.unwrap()),
        ["maya"]
    );
    assert_eq!(host.counts().1, 2);
}

#[tokio::test(start_paused = true)]
async fn a_rate_limit_waits_until_its_retry_time() {
    let now_ms = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let limited = ForgeError::RateLimited {
        retry_at: Some(now_ms + 30 * 60 * 1000),
        error: BackendError::new(ErrorCode::Unavailable, "API rate limit exceeded")
            .with_reason("rate_limited")
            .retryable(),
    };
    let host = CountingHost::answering(vec![Err(limited), Ok(vec![author("maya")])]);
    let cache = AuthorCache::default();
    let error = ask(&cache, &host, &["maya"]).await.unwrap_err();
    assert!(matches!(error, ForgeError::RateLimited { .. }), "{error:?}");
    tokio::time::advance(Duration::from_secs(20 * 60)).await;
    assert!(ask(&cache, &host, &["maya"]).await.is_err());
    assert_eq!(host.counts().1, 1);
    tokio::time::advance(Duration::from_secs(11 * 60)).await;
    assert_eq!(
        logins(&ask(&cache, &host, &["maya"]).await.unwrap()),
        ["maya"]
    );
    assert_eq!(host.counts().1, 2);
}

#[tokio::test(start_paused = true)]
async fn concurrent_cold_requests_share_one_lookup_and_a_cancel_ends_only_its_own_wait() {
    let gate = Arc::new(Notify::new());
    let host = Arc::new(CountingHost {
        answers: Mutex::new(vec![Ok(vec![author("maya")])].into()),
        gate: Some(gate.clone()),
        ..CountingHost::default()
    });
    let cache = AuthorCache::default();
    let first = tokio::spawn({
        let (cache, host) = (cache.clone(), host.clone());
        async move { ask(&cache, &host, &["maya"]).await }
    });
    let second = tokio::spawn({
        let (cache, host) = (cache.clone(), host.clone());
        async move { ask(&cache, &host, &["maya"]).await }
    });
    while host.counts().1 == 0 {
        tokio::task::yield_now().await;
    }
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    gate.notify_one();
    assert_eq!(logins(&second.await.unwrap().unwrap()), ["maya"]);
    assert_eq!(host.counts(), (1, 1));
}

#[tokio::test(start_paused = true)]
async fn a_lookup_that_ended_without_settling_is_retried_past_the_ten_minute_floor() {
    let host = CountingHost::answering(vec![Ok(vec![author("maya")])]);
    host.end_next_lookup_early.store(true, Ordering::SeqCst);
    let cache = AuthorCache::default();
    let ended = ask(&cache, &host, &["maya"]).await.unwrap_err();
    assert_eq!(ended.error().code, ErrorCode::Internal);
    tokio::time::advance(ATTEMPT_FLOOR).await;
    let retried = ask(&cache, &host, &["maya"]).await.unwrap();
    assert_eq!(logins(&retried), ["maya"]);
    assert_eq!(host.counts().1, 2);
}

#[tokio::test(start_paused = true)]
async fn a_failed_refresh_answers_from_the_warm_map() {
    let host = CountingHost::answering(vec![Ok(vec![author("maya")]), Err(unavailable())]);
    let cache = AuthorCache::default();
    ask(&cache, &host, &["maya"]).await.unwrap();
    tokio::time::advance(FRESH_FOR).await;
    let answer = ask(&cache, &host, &["maya", "riley"]).await.unwrap();
    assert_eq!(logins(&answer), ["maya"]);
    assert_eq!(host.counts(), (1, 2));
}

#[test]
fn more_than_five_hundred_emails_fail_with_the_named_limit() {
    let emails: Vec<String> = (0..=MAX_EMAILS)
        .map(|index| format!("a{index}@example.com"))
        .collect();
    assert!(check_emails(&emails[..MAX_EMAILS]).is_ok());
    let error = check_emails(&emails).unwrap_err();
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(
        error.message.ends_with("emails=500, asked for 501"),
        "{}",
        error.message
    );
}
