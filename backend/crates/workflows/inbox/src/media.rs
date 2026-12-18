use minicode_kernel::LogCause;
use minicode_kernel::lock;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use rusqlite::{Transaction, params};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::operations::Operations;
use super::urls::{REDIRECTS, climbs, names_user, within_url_bytes};
use minicode_forges::github::Github;
use minicode_forges::stopped;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::js_trim;
use minicode_kernel::{ClientId, Clock, LimitExceeded};
use minicode_platform::http::{HttpClient, HttpOutcome, HttpRequest, SchemePolicy, header};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::AppId;
use minicode_protocol::inbox::InboxMedia;
use minicode_runtime::blobs::{BlobId, BlobLimit, BlobOwner, BlobStore, NewBlob};

const MEDIA_BLOBS: usize = 8;
const HOLD: Duration = Duration::from_secs(2 * 60);
const MAX_MEDIA_BYTES: usize = 25 * 1024 * 1024;
const MAX_MEDIA_REQUESTS: u64 = 5;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MIME_CHARS: usize = 128;
const USER_AGENT: &str = "Minicode";
const ACCEPT: &str = "image/*,video/*,*/*;q=0.1";
const BLOB_NAME: &str = "media";
const REFUSED_TYPES: [&str; 4] = [
    "text/html",
    "text/javascript",
    "application/javascript",
    "application/xhtml+xml",
];

#[derive(Clone)]
pub(crate) struct Media {
    inner: Arc<Inner>,
}

struct Inner {
    http: Arc<dyn HttpClient>,
    github: Github,
    store: Store,
    clock: Clock,
    operations: Arc<Operations>,
    blobs: Arc<dyn BlobStore>,
    started: AtomicBool,
    ready: Mutex<Readiness>,
    slots: Mutex<Slots>,
    newly_held: Notify,
    stop: CancellationToken,
    expiry: Mutex<Option<JoinHandle<()>>>,
}

type Cleaning = Shared<BoxFuture<'static, Result<(), BackendError>>>;

enum Readiness {
    Idle,
    Cleaning(Cleaning),
    Ready,
}

#[derive(Default)]
struct Slots {
    reserved: usize,
    held: HashMap<String, Held>,
}

struct Held {
    client: Option<ClientId>,
    owner: String,
    due: Due,
}

#[derive(Clone, Copy)]
enum Due {
    Expires(Instant),
    Retry(Instant),
}

impl Due {
    fn at(self) -> Instant {
        match self {
            Due::Expires(at) | Due::Retry(at) => at,
        }
    }
}

struct Reservation {
    inner: Option<Arc<Inner>>,
}

impl Reservation {
    fn hold(mut self, id: &BlobId, held: Held) {
        if let Some(inner) = self.inner.take() {
            let mut slots = lock(&inner.slots);
            slots.reserved -= 1;
            slots.held.insert(id.as_str().to_owned(), held);
            drop(slots);
            inner.newly_held.notify_one();
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take() {
            lock(&inner.slots).reserved -= 1;
        }
    }
}

impl Media {
    pub(crate) fn new(
        http: Arc<dyn HttpClient>,
        github: Github,
        store: Store,
        clock: Clock,
        operations: Arc<Operations>,
        blobs: Arc<dyn BlobStore>,
        stop: CancellationToken,
    ) -> Media {
        Media {
            inner: Arc::new(Inner {
                http,
                github,
                store,
                clock,
                operations,
                blobs,
                started: AtomicBool::new(false),
                ready: Mutex::new(Readiness::Idle),
                slots: Mutex::new(Slots::default()),
                newly_held: Notify::new(),
                stop,
                expiry: Mutex::new(None),
            }),
        }
    }

    pub(crate) fn start(&self) {
        if self.inner.started.swap(true, Ordering::SeqCst) {
            return;
        }
        drop(self.inner.ready());
        let expiry = tokio::spawn(Arc::clone(&self.inner).expire());
        *lock(&self.inner.expiry) = Some(expiry);
    }

    pub(crate) async fn fetch(
        &self,
        client: ClientId,
        raw: &str,
    ) -> Result<InboxMedia, BackendError> {
        let url = parse_media_url(raw)?;
        self.inner.ready().await?;
        let reservation = self.inner.reserve()?;
        let inner = Arc::clone(&self.inner);
        self.inner
            .operations
            .run(async move { inner.fetch(reservation, client, url).await })
            .await
    }

    pub(crate) async fn release(&self, client: ClientId, id: String) -> Result<(), BackendError> {
        let inner = Arc::clone(&self.inner);
        self.inner
            .operations
            .run(async move {
                let owner = lock(&inner.slots)
                    .held
                    .get(&id)
                    .filter(|held| held.client.as_ref() == Some(&client))
                    .map(|held| held.owner.clone());
                let Some(owner) = owner else {
                    return Ok(());
                };
                match inner.drop_owner(owner.clone()).await {
                    Ok(()) => {
                        inner.forget(&id, &owner);
                        Ok(())
                    }
                    Err(error) => {
                        failed("release_drop", &error);
                        Err(error)
                    }
                }
            })
            .await
    }

    pub(crate) async fn finish(&self) {
        let expiry = lock(&self.inner.expiry).take();
        if let Some(expiry) = expiry
            && let Err(error) = expiry.await
        {
            failed("expiry", &minicode_kernel::cause::joined(error.is_panic()));
        }
        for (id, owner) in self.inner.held(None) {
            match self.inner.drop_owner(owner.clone()).await {
                Ok(()) => self.inner.forget(&id, &owner),
                Err(error) => failed(
                    "a held media blob could not be dropped at stop; the next start drops it",
                    &error,
                ),
            }
        }
    }
}

impl Inner {
    fn ready(self: &Arc<Self>) -> BoxFuture<'static, Result<(), BackendError>> {
        let mut ready = lock(&self.ready);
        let running = match &*ready {
            Readiness::Ready => return async { Ok(()) }.boxed(),
            Readiness::Cleaning(cleaning) => Some(cleaning.clone()),
            Readiness::Idle => None,
        };
        if let Some(cleaning) = running {
            return cleaning.boxed();
        }
        let inner = Arc::clone(self);
        let attempt = async move {
            let outcome = Arc::clone(&inner).drop_saved().await;
            *lock(&inner.ready) = match outcome {
                Ok(()) => Readiness::Ready,
                Err(_) => Readiness::Idle,
            };
            outcome
        };
        match self.operations.spawn(attempt) {
            Ok(done) => {
                let cleaning = done.shared();
                *ready = Readiness::Cleaning(cleaning.clone());
                cleaning.boxed()
            }
            Err(error) => async move { Err(error) }.boxed(),
        }
    }

    fn reserve(self: &Arc<Self>) -> Result<Reservation, BackendError> {
        let mut slots = lock(&self.slots);
        let taken = slots.reserved + slots.held.len();
        if taken >= MEDIA_BLOBS {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "inbox_media_blobs",
                    limit: MEDIA_BLOBS as u64,
                    actual: taken as u64 + 1,
                },
                "Too much inbox media is being fetched or held:",
            ));
        }
        slots.reserved += 1;
        Ok(Reservation {
            inner: Some(Arc::clone(self)),
        })
    }

    async fn fetch(
        self: Arc<Self>,
        reservation: Reservation,
        client: ClientId,
        url: Url,
    ) -> Result<InboxMedia, BackendError> {
        let (bytes, mime_type) = self.download(url).await?;
        let blobs = Arc::clone(&self.blobs);
        if self.stop.is_cancelled() {
            return Err(stopped());
        }
        let owner = format!("{client}:{}", uuid::Uuid::new_v4());
        let (recorded, created_at) = (owner.clone(), self.clock.now_ms());
        write(&self.store, move |tx| {
            tx.execute(
                "INSERT INTO media_intents (owner, created_at) VALUES (?1, ?2)",
                params![recorded, created_at],
            )
            .map_err(sqlite_failed)?;
            Ok(())
        })
        .await?;
        let id = BlobId::new();
        let new = NewBlob {
            id: id.clone(),
            name: BLOB_NAME.to_owned(),
            mime_type,
            size: bytes.len() as u64,
            limit: BlobLimit {
                name: "max_media_bytes",
                max: MAX_MEDIA_BYTES as u64,
            },
            app: Some(AppId::MINICODE),
        };
        let meta = match blobs
            .put(new, bytes, Some(BlobOwner::InboxItem(owner.clone())))
            .await
        {
            Ok(meta) => meta,
            Err(error) => {
                if let Err(cleanup) = self.drop_owner(owner.clone()).await {
                    let retry = Instant::now() + HOLD;
                    retrying("put_owner", &cleanup);
                    reservation.hold(
                        &id,
                        Held {
                            client: None,
                            owner,
                            due: Due::Retry(retry),
                        },
                    );
                }
                return Err(error);
            }
        };
        reservation.hold(
            &meta.id,
            Held {
                client: Some(client),
                owner,
                due: Due::Expires(Instant::now() + HOLD),
            },
        );
        Ok(InboxMedia {
            blob_id: meta.id.as_str().to_owned(),
            name: meta.name,
            mime_type: meta.mime_type,
            size: meta.size,
        })
    }

    async fn download(&self, mut url: Url) -> Result<(bytes::Bytes, String), BackendError> {
        let token = if github_auth_host(&url) {
            self.github.auth_token().await?
        } else {
            None
        };
        for attempt in 0..MAX_MEDIA_REQUESTS {
            let mut headers = vec![
                ("Accept".to_owned(), ACCEPT.to_owned()),
                ("User-Agent".to_owned(), USER_AGENT.to_owned()),
            ];
            if attempt == 0
                && let Some(token) = &token
            {
                headers.push(("Authorization".to_owned(), token.authorization()));
            }
            let request = HttpRequest {
                method: hyper::http::Method::GET,
                url: url.as_str().to_owned(),
                headers,
                body: None,
                timeout: REQUEST_TIMEOUT,
                max_bytes: Some(MAX_MEDIA_BYTES),
                truncate: false,
                connect_to: None,
                scheme: SchemePolicy::HttpsOnly,
                accept_head: Some(media_head),
            };
            let outcome = tokio::select! {
                biased;
                () = self.stop.cancelled() => return Err(stopped()),
                outcome = self.http.send(request) => outcome,
            };
            let (status, body, headers) = match outcome {
                Ok(HttpOutcome::Response {
                    status,
                    body,
                    headers,
                }) => (status, body, headers),
                Ok(HttpOutcome::Declined(_) | HttpOutcome::Ambiguous(_)) => {
                    return Err(unavailable("Could not fetch media"));
                }
                Err(read) => return Err(too_long(read.actual as u64)),
            };
            if REDIRECTS.contains(&status) {
                let Some(location) = header(&headers, "location") else {
                    return Err(unavailable("Media redirect is missing a Location header"));
                };
                if climbs(location) {
                    return Err(invalid());
                }
                let next = url.join(location).map_err(|_| invalid())?;
                url = parse_media_url(next.as_str())?;
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(unavailable(&format!("Media request failed ({status})")));
            }
            let mime_type = media_type(&headers);
            if REFUSED_TYPES.contains(&mime_type.as_str()) {
                return Err(unavailable("That URL is not image or video media"));
            }
            if let Some(announced) = announced_length(&headers)
                && announced > MAX_MEDIA_BYTES as u64
            {
                return Err(too_long(announced));
            }
            if body.is_empty() {
                return Err(unavailable("Media response was empty"));
            }
            let chars = mime_type.chars().count();
            if chars > MIME_CHARS {
                return Err(BackendError::limit(
                    LimitExceeded {
                        name: "blob_mime_chars",
                        limit: MIME_CHARS as u64,
                        actual: chars as u64,
                    },
                    "The media's type is too long:",
                ));
            }
            return Ok((body, mime_type));
        }
        Err(BackendError::limit(
            LimitExceeded {
                name: "max_media_requests",
                limit: MAX_MEDIA_REQUESTS,
                actual: MAX_MEDIA_REQUESTS + 1,
            },
            "The media redirects too often:",
        ))
    }

    async fn drop_owner(&self, owner: String) -> Result<(), BackendError> {
        let blobs = Arc::clone(&self.blobs);
        let unbinding = Arc::clone(&blobs);
        let orphans = write(&self.store, move |tx| {
            let orphans = unbind(tx, unbinding.as_ref(), owner.clone())?;
            tx.execute("DELETE FROM media_intents WHERE owner = ?1", [&owner])
                .map_err(sqlite_failed)?;
            Ok(orphans)
        })
        .await?;
        blobs.collect(orphans).await;
        Ok(())
    }

    async fn drop_saved(self: Arc<Self>) -> Result<(), BackendError> {
        let blobs = Arc::clone(&self.blobs);
        let unbinding = Arc::clone(&blobs);
        let orphans = write(&self.store, move |tx| {
            let owners = {
                let mut statement = tx
                    .prepare("SELECT owner FROM media_intents")
                    .map_err(sqlite_failed)?;
                let rows = statement
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(sqlite_failed)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_failed)?
            };
            let mut orphans = Vec::new();
            for owner in owners {
                orphans.extend(unbind(tx, unbinding.as_ref(), owner)?);
            }
            tx.execute("DELETE FROM media_intents", [])
                .map_err(sqlite_failed)?;
            Ok(orphans)
        })
        .await;
        let orphans = orphans.inspect_err(|error| {
            failed("crash_leftover", error);
        })?;
        blobs.collect(orphans).await;
        Ok(())
    }

    fn held(&self, by: Option<Instant>) -> Vec<(String, String)> {
        lock(&self.slots)
            .held
            .iter()
            .filter(|(_, held)| by.is_none_or(|by| held.due.at() <= by))
            .map(|(id, held)| (id.clone(), held.owner.clone()))
            .collect()
    }

    fn forget(&self, id: &str, owner: &str) {
        let mut slots = lock(&self.slots);
        if slots.held.get(id).is_some_and(|held| held.owner == owner) {
            slots.held.remove(id);
        }
    }

    fn retry_later(&self, id: &str, owner: &str) {
        let mut slots = lock(&self.slots);
        if let Some(held) = slots.held.get_mut(id)
            && held.owner == owner
        {
            held.due = Due::Retry(Instant::now() + HOLD);
        }
    }

    async fn expire(self: Arc<Self>) {
        loop {
            for (id, owner) in self.held(Some(Instant::now())) {
                match self.drop_owner(owner.clone()).await {
                    Ok(()) => self.forget(&id, &owner),
                    Err(error) => {
                        self.retry_later(&id, &owner);
                        retrying("expired_blob", &error);
                    }
                }
            }
            let next = lock(&self.slots)
                .held
                .values()
                .map(|held| held.due.at())
                .min();
            let wake = async {
                match next {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                () = self.stop.cancelled() => return,
                () = self.newly_held.notified() => {}
                () = wake => {}
            }
        }
    }
}

pub(crate) fn parse_media_url(raw: &str) -> Result<Url, BackendError> {
    let raw = js_trim(raw);
    within_url_bytes(raw)?;
    if raw.is_empty() || climbs(after_https_host(raw)) {
        return Err(invalid());
    }
    let credentials_free = || {
        BackendError::new(
            ErrorCode::BadRequest,
            "Only credential-free HTTPS media URLs are allowed",
        )
    };
    if names_user(raw) {
        return Err(credentials_free());
    }
    let mut url = Url::parse(raw).map_err(|_| invalid())?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || raw.contains('\\')
    {
        return Err(credentials_free());
    }
    url.set_fragment(None);
    if !allowed_media_target(&url) {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "That media host is not allowed",
        ));
    }
    Ok(url)
}

fn after_https_host(raw: &str) -> &str {
    let Some(after) = raw.strip_prefix("https://") else {
        return raw;
    };
    match after.find('/').unwrap_or(after.len()) {
        0 => raw,
        host => &after[host..],
    }
}

fn host_of(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    host.strip_suffix('.').unwrap_or(host).to_lowercase()
}

fn github_auth_host(url: &Url) -> bool {
    matches!(host_of(url).as_str(), "github.com" | "www.github.com")
}

fn allowed_media_target(url: &Url) -> bool {
    let host = host_of(url);
    let path = url.path().to_lowercase();
    if github_auth_host(url) {
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        return path.starts_with("/user-attachments/")
            || (parts.len() >= 4
                && parts[2] == "assets"
                && parts[3].bytes().all(|byte| byte.is_ascii_digit()));
    }
    let s3 = host.ends_with(".s3.amazonaws.com")
        || (host.contains(".s3.") && host.ends_with(".amazonaws.com"));
    host == "githubusercontent.com"
        || host.ends_with(".githubusercontent.com")
        || (s3
            && (host.starts_with("github-production-user-asset-")
                || host.starts_with("github-production-media.")
                || host.starts_with("github-production-media-")))
}

fn media_head(status: u16, headers: &[(String, String)]) -> bool {
    (200..300).contains(&status)
        && !REFUSED_TYPES.contains(&media_type(headers).as_str())
        && announced_length(headers).is_none_or(|length| length <= MAX_MEDIA_BYTES as u64)
}

fn media_type(headers: &[(String, String)]) -> String {
    let essence = header(headers, "content-type")
        .map(|value| js_trim(value.split(';').next().unwrap_or_default()).to_lowercase())
        .unwrap_or_default();
    if essence.is_empty() {
        "application/octet-stream".to_owned()
    } else {
        essence
    }
}

fn announced_length(headers: &[(String, String)]) -> Option<u64> {
    header(headers, "content-length").and_then(|value| js_trim(value).parse().ok())
}

fn unbind(
    tx: &Transaction<'_>,
    blobs: &dyn BlobStore,
    owner: String,
) -> Result<Vec<BlobId>, BackendError> {
    blobs.unbind(tx, &BlobOwner::InboxItem(owner), None)
}

fn too_long(actual: u64) -> BackendError {
    BackendError::limit(
        LimitExceeded {
            name: "max_media_bytes",
            limit: MAX_MEDIA_BYTES as u64,
            actual,
        },
        "The media is too large:",
    )
}

fn invalid() -> BackendError {
    BackendError::new(ErrorCode::BadRequest, "Media URL is invalid")
}

fn unavailable(message: &str) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message)
}

fn failed(op: &'static str, error: &dyn LogCause) {
    tracing::warn!(
        error_kind = %error.cause(),
        event = "inbox.media",
        subsystem = "inbox",
        outcome = "error",
        op,
    );
}

fn retrying(op: &'static str, error: &dyn LogCause) {
    tracing::warn!(
        error_kind = %error.cause(),
        event = "inbox.media",
        subsystem = "inbox",
        outcome = "retrying",
        op,
        retry_in_ms = HOLD.as_millis() as u64,
    );
}

async fn write<T, F>(store: &Store, job: F) -> Result<T, BackendError>
where
    F: FnOnce(&Transaction<'_>) -> Result<T, BackendError> + Send + 'static,
    T: Send + 'static,
{
    store.write_job(job).await.map_err(store_failed)?
}

fn sqlite_failed(error: rusqlite::Error) -> BackendError {
    store_failed(StoreError::from(error))
}

fn store_failed(error: StoreError) -> BackendError {
    error.internal("cannot read or write inbox media")
}
