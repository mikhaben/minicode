use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use tokio::time::Instant;

use super::forge::{CodeHost, CommitAuthor, ForgeError, ForgeResult};
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};

pub(crate) const ATTEMPT_FLOOR: Duration = Duration::from_secs(10 * 60);
pub(crate) const FRESH_FOR: Duration = Duration::from_secs(24 * 60 * 60);
pub(crate) const MAX_EMAILS: usize = 500;

#[derive(Clone)]
pub(crate) struct Fetched {
    repo: String,
    authors: Vec<CommitAuthor>,
}

type Fetch = Shared<BoxFuture<'static, ForgeResult<Fetched>>>;

#[derive(Default)]
struct Entry {
    repo: Option<String>,
    attempted_at: Option<Instant>,
    retry_at: Option<Instant>,
    fetched_at: Option<Instant>,
    authors: HashMap<String, CommitAuthor>,
    error: Option<ForgeError>,
    fetching: Option<Fetch>,
}

impl Entry {
    fn paced(&self, now: Instant) -> bool {
        self.attempted_at.is_some_and(|at| now < at + ATTEMPT_FLOOR)
            || self.retry_at.is_some_and(|at| now < at)
    }

    fn stale(&self, now: Instant, wanted: &[String]) -> bool {
        self.fetched_at.is_none_or(|at| now >= at + FRESH_FOR)
            || wanted.iter().any(|email| !self.authors.contains_key(email))
    }

    fn known(&self, wanted: &[String]) -> Vec<CommitAuthor> {
        wanted
            .iter()
            .filter_map(|email| self.authors.get(email).cloned())
            .collect()
    }

    fn settle(&mut self, result: &ForgeResult<Fetched>) {
        self.fetching = None;
        match result {
            Ok(fetched) => {
                self.repo = Some(fetched.repo.clone());
                self.authors = fetched
                    .authors
                    .iter()
                    .map(|author| (author.email.clone(), author.clone()))
                    .collect();
                self.fetched_at = Some(Instant::now());
                self.retry_at = None;
                self.error = None;
            }
            Err(error) => {
                self.retry_at = retry_instant(error);
                self.error = Some(error.clone());
            }
        }
    }
}

fn retry_instant(error: &ForgeError) -> Option<Instant> {
    let ForgeError::RateLimited {
        retry_at: Some(retry_at),
        ..
    } = error
    else {
        return None;
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        });
    let wait = u64::try_from(retry_at.saturating_sub(now_ms)).unwrap_or(0);
    Some(Instant::now() + Duration::from_millis(wait))
}

#[derive(Clone, Default)]
pub(crate) struct AuthorCache {
    entries: Arc<Mutex<HashMap<PathBuf, Entry>>>,
}

pub(crate) fn check_emails(emails: &[String]) -> Result<(), BackendError> {
    if emails.len() <= MAX_EMAILS {
        return Ok(());
    }
    Err(BackendError::limit(
        LimitExceeded {
            name: "emails",
            limit: MAX_EMAILS as u64,
            actual: emails.len() as u64,
        },
        "Too many emails asked for.",
    ))
}

pub(crate) async fn fetch_authors(
    host: &dyn CodeHost,
    root: &Path,
    repo: Option<String>,
) -> ForgeResult<Fetched> {
    let repo = match repo {
        Some(repo) => repo,
        None => host.repo(root).await?,
    };
    let authors = host.commit_authors(&repo).await?;
    Ok(Fetched { repo, authors })
}

fn wanted(emails: &[String]) -> Vec<String> {
    let mut wanted: Vec<String> = Vec::new();
    for email in emails.iter().map(|email| email.trim().to_lowercase()) {
        if !email.is_empty() && !wanted.contains(&email) {
            wanted.push(email);
        }
    }
    wanted
}

impl AuthorCache {
    fn entries(&self) -> MutexGuard<'_, HashMap<PathBuf, Entry>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) async fn authors<F>(
        &self,
        root: &Path,
        emails: &[String],
        fetch: F,
    ) -> ForgeResult<Vec<CommitAuthor>>
    where
        F: FnOnce(Option<String>) -> BoxFuture<'static, ForgeResult<Fetched>>,
    {
        let wanted = wanted(emails);
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let fetching = self.start(root, &wanted, fetch);
        let Some(fetching) = fetching else {
            let entries = self.entries();
            let entry = &entries[root];
            return match (&entry.fetched_at, &entry.error) {
                (None, Some(error)) => Err(error.clone()),
                _ => Ok(entry.known(&wanted)),
            };
        };
        let result = fetching.await;
        let known = self.entries()[root].known(&wanted);
        match result {
            Err(error) if known.is_empty() => Err(error),
            _ => Ok(known),
        }
    }

    fn settle(&self, root: &Path, result: &ForgeResult<Fetched>) {
        if let Some(entry) = self.entries().get_mut(root) {
            entry.settle(result);
        }
    }

    fn start<F>(&self, root: &Path, wanted: &[String], fetch: F) -> Option<Fetch>
    where
        F: FnOnce(Option<String>) -> BoxFuture<'static, ForgeResult<Fetched>>,
    {
        let mut entries = self.entries();
        let entry = entries.entry(root.to_owned()).or_default();
        if let Some(fetching) = &entry.fetching {
            return Some(fetching.clone());
        }
        let now = Instant::now();
        if entry.paced(now) || !entry.stale(now, wanted) {
            return None;
        }
        entry.attempted_at = Some(now);
        let lookup = fetch(entry.repo.clone());
        let task = tokio::spawn({
            let cache = self.clone();
            let key = root.to_owned();
            async move {
                let result = lookup.await;
                cache.settle(&key, &result);
                result
            }
        });
        let cache = self.clone();
        let key = root.to_owned();
        let fetching = async move {
            task.await.unwrap_or_else(|error| {
                let ended: ForgeResult<Fetched> = Err(BackendError::new(
                    ErrorCode::Internal,
                    format!("the commit author lookup ended early: {error}"),
                )
                .into());
                cache.settle(&key, &ended);
                ended
            })
        }
        .boxed()
        .shared();
        entry.fetching = Some(fetching.clone());
        Some(fetching)
    }
}

#[cfg(test)]
mod tests;
