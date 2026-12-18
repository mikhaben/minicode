use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::forge::{ForgeDescriptor, ForgeError, ForgeResult, WorkItemSource};
use super::helpers::normalize_project_path;
use super::rate_limit::Limited;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::lock;
use minicode_kernel::{Clock, LogCause};
use minicode_protocol::ForgeId;

const SLOTS: usize = 4;
const LIMITED_MS: i64 = 60_000;
const FAILED_MS: i64 = 30_000;
const BACKOFF_MAX_MS: i64 = 15 * 60_000;

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Ok,
    Failed(BackendError),
    Limited(Limited, BackendError),
    CredentialsInvalid(BackendError),
}

impl Outcome {
    pub fn of<T>(result: &ForgeResult<T>) -> Outcome {
        match result {
            Ok(_) => Outcome::Ok,
            Err(failure) => Outcome::of_error(failure),
        }
    }

    pub fn of_error(failure: &ForgeError) -> Outcome {
        match failure {
            ForgeError::RateLimited { retry_at, error } => Outcome::Limited(
                Limited {
                    retry_at: *retry_at,
                },
                error.clone(),
            ),
            ForgeError::CredentialsInvalid(error) => Outcome::CredentialsInvalid(error.clone()),
            _ => Outcome::Failed(failure.error().clone()),
        }
    }
}

pub struct Lease {
    _slot: OwnedSemaphorePermit,
    generation: u64,
}

impl Lease {
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

pub struct Paced {
    clock: Clock,
    lanes: Mutex<HashMap<ForgeId, Arc<Lane>>>,
}

struct Lane {
    slots: Arc<Semaphore>,
    gate: Mutex<Gate>,
    repositories: Mutex<Repositories>,
}

#[derive(Default)]
struct Repositories {
    generation: u64,
    entries: HashMap<String, Vec<String>>,
}

#[derive(Default)]
struct Gate {
    generation: u64,
    strikes: u32,
    until: i64,
    reason: Option<Held>,
    failure: Option<String>,
    credentials: Option<BackendError>,
}

#[derive(Clone, Copy)]
enum Held {
    Limited,
    Failed,
}

impl Paced {
    pub fn new(clock: Clock) -> Paced {
        Paced {
            clock,
            lanes: Mutex::new(HashMap::new()),
        }
    }

    fn lane(&self, forge: ForgeId) -> Arc<Lane> {
        let mut lanes = lock(&self.lanes);
        Arc::clone(lanes.entry(forge).or_insert_with(|| {
            Arc::new(Lane {
                slots: Arc::new(Semaphore::new(SLOTS)),
                gate: Mutex::new(Gate::default()),
                repositories: Mutex::default(),
            })
        }))
    }

    pub fn generation(&self, forge: ForgeId) -> u64 {
        lock(&self.lane(forge).gate).generation
    }

    pub fn waiting(&self, forge: &ForgeDescriptor) -> Option<ForgeError> {
        let lane = self.lane(forge.id);
        let gate = lock(&lane.gate);
        if let Some(error) = &gate.credentials {
            return Some(ForgeError::CredentialsInvalid(error.clone()));
        }
        let left = gate.until - self.clock.now_ms();
        if left <= 0 {
            return None;
        }
        let seconds = (left + 999) / 1000;
        let message = match gate.reason {
            Some(Held::Limited) => match &gate.failure {
                Some(failure) => format!(
                    "{} rate limit reached: {failure} The Inbox asks again in {seconds} s.",
                    forge.label,
                    failure = sentence(failure),
                ),
                None => format!(
                    "{} rate limit reached. The Inbox asks again in {seconds} s.",
                    forge.label
                ),
            },
            Some(Held::Failed) | None => match &gate.failure {
                Some(failure) => format!(
                    "{} could not be read: {failure} The Inbox asks again in {seconds} s.",
                    forge.label,
                    failure = sentence(failure),
                ),
                None => format!(
                    "{} could not be read. The Inbox asks again in {seconds} s.",
                    forge.label
                ),
            },
        };
        let error = BackendError::new(ErrorCode::Unavailable, message).retryable();
        Some(match gate.reason {
            Some(Held::Limited) => ForgeError::RateLimited {
                retry_at: Some(gate.until),
                error: error.with_reason("rate_limited"),
            },
            Some(Held::Failed) | None => ForgeError::Refused(error.with_reason("backing_off")),
        })
    }

    pub async fn lease(&self, forge: &ForgeDescriptor) -> ForgeResult<Lease> {
        let slots = Arc::clone(&self.lane(forge.id).slots);
        let Ok(slot) = slots.acquire_owned().await else {
            return Err(BackendError::new(ErrorCode::Internal, "a forge's slots closed").into());
        };
        if let Some(waiting) = self.waiting(forge) {
            return Err(waiting);
        }
        Ok(Lease {
            _slot: slot,
            generation: self.generation(forge.id),
        })
    }

    pub fn record(&self, forge: ForgeId, since: u64, outcome: Outcome) {
        let now = self.clock.now_ms();
        let lane = self.lane(forge);
        let mut gate = lock(&lane.gate);
        let stale = since != gate.generation;
        match outcome {
            Outcome::Ok => {
                if !stale {
                    gate.strikes = 0;
                    gate.until = 0;
                    gate.reason = None;
                }
            }
            Outcome::CredentialsInvalid(_) if stale => {}
            Outcome::CredentialsInvalid(error) => {
                gate.credentials = Some(error);
                gate.generation += 1;
            }
            Outcome::Failed(_) | Outcome::Limited(..) if stale && gate.until > now => {}
            Outcome::Failed(error) => {
                hold(&mut gate, now, FAILED_MS, 0, Held::Failed);
                tracing::warn!(
                    event = "forge.backoff",
                    subsystem = "forges",
                    outcome = "error",
                    error_kind = %error.cause(),
                    forge = %forge,
                    strikes = gate.strikes,
                    retry_in_ms = gate.until - now,
                );
                gate.failure = Some(error.message);
            }
            Outcome::Limited(limited, error) => {
                let asked = limited.retry_at.map_or(0, |at| at.saturating_sub(now));
                hold(&mut gate, now, LIMITED_MS, asked, Held::Limited);
                tracing::warn!(
                    event = "forge.backoff",
                    subsystem = "forges",
                    outcome = "rate_limited",
                    error_kind = %error.cause(),
                    forge = %forge,
                    strikes = gate.strikes,
                    retry_in_ms = gate.until - now,
                );
                gate.failure = Some(error.message);
            }
        }
    }

    pub fn release(&self, forge: Option<ForgeId>) {
        let lanes: Vec<Arc<Lane>> = lock(&self.lanes)
            .iter()
            .filter(|(id, _)| forge.is_none_or(|forge| forge == **id))
            .map(|(_, lane)| Arc::clone(lane))
            .collect();
        for lane in lanes {
            let mut gate = lock(&lane.gate);
            gate.credentials = None;
            gate.generation += 1;
        }
    }

    pub async fn repositories(
        &self,
        forge: &ForgeDescriptor,
        source: &dyn WorkItemSource,
        cwd: &str,
    ) -> ForgeResult<Vec<String>> {
        let lane = self.lane(forge.id);
        let key = normalize_project_path(cwd);
        let generation = {
            let cache = lock(&lane.repositories);
            if let Some(cached) = cache.entries.get(&key) {
                return Ok(cached.clone());
            }
            cache.generation
        };
        let _lease = self.lease(forge).await?;
        let repositories = source.repositories(cwd).await?;
        let mut cache = lock(&lane.repositories);
        if cache.generation == generation {
            cache.entries.insert(key, repositories.clone());
        }
        Ok(repositories)
    }

    pub fn forget_repositories(&self) {
        let lanes: Vec<Arc<Lane>> = lock(&self.lanes).values().cloned().collect();
        for lane in lanes {
            let mut cache = lock(&lane.repositories);
            cache.generation += 1;
            cache.entries.clear();
        }
    }
}

fn hold(gate: &mut Gate, now: i64, base: i64, asked: i64, reason: Held) {
    gate.strikes = gate.strikes.saturating_add(1);
    let doubled = base.saturating_mul(1_i64 << (gate.strikes - 1).min(32));
    let wait = doubled.min(BACKOFF_MAX_MS).max(asked);
    gate.until = now.saturating_add(wait);
    gate.reason = Some(reason);
    gate.failure = None;
    gate.generation += 1;
}

fn sentence(message: &str) -> String {
    let message = message.trim();
    if message.ends_with(['.', '!', '?']) {
        message.to_owned()
    } else {
        format!("{message}.")
    }
}

#[cfg(test)]
mod tests {
    use minicode_kernel::ManualClock;
    use minicode_protocol::automations::AutomationTriggerKind;

    use super::*;
    use crate::forge::{EventWords, ForgeCaps};

    const FORGE: ForgeDescriptor = ForgeDescriptor {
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
        events: EventWords {
            trigger: AutomationTriggerKind::Gitlab,
            issue: Some("issue_opened"),
            pr: Some("merge_request_opened"),
            draft_pr: None,
            review_requested: None,
            assigned_to_me: None,
            pr_noun: "merge request",
        },
    };

    fn refused() -> Outcome {
        Outcome::CredentialsInvalid(BackendError::new(
            ErrorCode::Forbidden,
            "the token was refused",
        ))
    }

    struct RepositoriesSource {
        calls: std::sync::atomic::AtomicUsize,
        release: tokio::sync::Notify,
    }

    #[async_trait::async_trait]
    impl WorkItemSource for RepositoriesSource {
        async fn repositories(&self, _: &str) -> ForgeResult<Vec<String>> {
            let call = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if call == 0 {
                self.release.notified().await;
            }
            Ok(vec![if call == 0 { "old/repo" } else { "new/repo" }.into()])
        }
        async fn status(&self) -> ForgeResult<minicode_protocol::inbox::ProviderStatus> {
            panic!("unexpected status")
        }
        async fn items(
            &self,
            _: &minicode_protocol::inbox::ItemScope,
            _: &minicode_protocol::inbox::ItemQuery,
        ) -> ForgeResult<Vec<minicode_protocol::inbox::InboxItem>> {
            panic!("unexpected items")
        }
        async fn details(
            &self,
            _: &minicode_protocol::inbox::ItemRef,
        ) -> ForgeResult<minicode_protocol::inbox::ItemDetails> {
            panic!("unexpected details")
        }
        async fn thread(
            &self,
            _: &minicode_protocol::inbox::ItemRef,
        ) -> ForgeResult<minicode_protocol::inbox::InboxThread> {
            panic!("unexpected thread")
        }
        async fn comment(
            &self,
            _: &minicode_protocol::inbox::ItemRef,
            _: &str,
            _: Option<&str>,
        ) -> ForgeResult<String> {
            panic!("unexpected comment")
        }
        fn check_comment(
            &self,
            _: &minicode_protocol::inbox::ItemRef,
            _: &str,
            _: Option<&str>,
        ) -> ForgeResult<()> {
            panic!("unexpected comment")
        }
    }

    #[tokio::test]
    async fn an_invalidated_repository_lookup_cannot_poison_the_next_lookup() {
        use futures::FutureExt;
        let paced = Paced::new(ManualClock::new(1_000_000).clock());
        let source = RepositoriesSource {
            calls: Default::default(),
            release: Default::default(),
        };
        let first = paced.repositories(&FORGE, &source, "/project");
        tokio::pin!(first);
        assert!(first.as_mut().now_or_never().is_none());
        assert_eq!(source.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        paced.forget_repositories();
        source.release.notify_one();
        assert_eq!(first.await.unwrap(), ["old/repo"]);
        assert_eq!(
            paced
                .repositories(&FORGE, &source, "/project")
                .await
                .unwrap(),
            ["new/repo"]
        );
        assert_eq!(
            paced
                .repositories(&FORGE, &source, "/project")
                .await
                .unwrap(),
            ["new/repo"]
        );
        assert_eq!(source.calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn a_refusal_from_before_a_configure_holds_nothing() {
        let clock = ManualClock::new(1_000_000);
        let paced = Paced::new(clock.clock());

        let before = paced.generation(FORGE.id);
        paced.release(Some(FORGE.id));
        paced.record(FORGE.id, before, refused());
        assert!(paced.waiting(&FORGE).is_none());

        let current = paced.generation(FORGE.id);
        paced.record(FORGE.id, current, refused());
        assert!(matches!(
            paced.waiting(&FORGE),
            Some(ForgeError::CredentialsInvalid(_))
        ));
        let held = paced.generation(FORGE.id);
        paced.release(Some(FORGE.id));
        paced.record(FORGE.id, held, refused());
        assert!(paced.waiting(&FORGE).is_none());

        let after = paced.generation(FORGE.id);
        paced.record(FORGE.id, after, refused());
        assert!(matches!(
            paced.waiting(&FORGE),
            Some(ForgeError::CredentialsInvalid(_))
        ));
    }

    #[test]
    fn a_failure_backoff_carries_the_failures_message_until_it_ends() {
        let clock = ManualClock::new(1_000_000);
        let paced = Paced::new(clock.clock());
        let since = paced.generation(FORGE.id);
        paced.record(
            FORGE.id,
            since,
            Outcome::Failed(BackendError::new(
                ErrorCode::Unavailable,
                "gh: not a git repository",
            )),
        );
        let waiting = paced.waiting(&FORGE).expect("held back");
        let message = &waiting.error().message;
        assert!(message.contains("gh: not a git repository."), "{message}");
        assert!(message.contains("asks again in 30 s"), "{message}");
    }

    #[test]
    fn a_rate_limit_backoff_carries_the_answers_message() {
        let clock = ManualClock::new(1_000_000);
        let paced = Paced::new(clock.clock());
        let since = paced.generation(FORGE.id);
        paced.record(
            FORGE.id,
            since,
            Outcome::Limited(
                Limited::default(),
                BackendError::new(
                    ErrorCode::Unavailable,
                    "API rate limit exceeded for user ID 1",
                ),
            ),
        );
        let waiting = paced.waiting(&FORGE).expect("held back");
        assert!(matches!(waiting, ForgeError::RateLimited { .. }));
        assert_eq!(
            waiting.error().message,
            "GitLab rate limit reached: API rate limit exceeded for user ID 1. The Inbox asks again in 60 s."
        );
    }
}
