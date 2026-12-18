use std::collections::BTreeMap;
use std::future::Future;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::reserved::refuse_reserved;

const HTTP_DEADLINE: Duration = Duration::from_secs(12);

const TOKEN_REFUSALS: [&str; 2] = ["invalid_device_token", "device_expired"];
type Tokens = BTreeMap<String, String>;

#[derive(Debug, Serialize)]
pub struct PeerError {
    pub reason: String,
    pub message: String,
}
impl PeerError {
    pub fn new(reason: &str, message: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            message: message.into(),
        }
    }
}
fn storage_error(error: impl std::fmt::Display) -> PeerError {
    PeerError::new("unavailable", format!("Peer store: {error}"))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PeerState {
    #[default]
    Paired,

    Disconnecting,

    Disconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PeerEventKind {
    Paired,
    Disconnected,
    AccessEnded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PeerActor {
    This,
    Machine,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerEvent {
    event: PeerEventKind,
    actor: Option<PeerActor>,
    at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DisconnectCause {
    This,
    Machine,
    AccessEnded,
}

const HISTORY_EVENTS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerSummary {
    device_id: String,
    environment_id: String,
    name: String,
    base_url: String,
    #[serde(default)]
    state: PeerState,
    #[serde(default)]
    paired_at: Option<i64>,

    #[serde(default)]
    history: Vec<PeerEvent>,
}

impl PeerSummary {
    fn record(&mut self, event: PeerEventKind, actor: Option<PeerActor>, at: i64) {
        self.history.insert(0, PeerEvent { event, actor, at });
        self.history.truncate(HISTORY_EVENTS);
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PeerFile {
    version: u32,
    peers: Vec<PeerSummary>,
}

pub trait SecretStore: Send + Sync {
    fn load(&self) -> Result<Tokens, PeerError>;
    fn save(&self, tokens: &Tokens) -> Result<(), PeerError>;
}

mod native {
    use super::*;
    struct KeychainStore(keyring::Entry);
    pub(super) fn keyring_error(error: keyring::Error) -> PeerError {
        #[cfg(target_os = "linux")]
        if let keyring::Error::PlatformFailure(cause) | keyring::Error::NoStorageAccess(cause) =
            &error
        {
            let cause = cause.downcast_ref::<dbus_secret_service::Error>();
            let locked = match cause {
                Some(dbus_secret_service::Error::Locked) => true,
                Some(dbus_secret_service::Error::Dbus(error)) => {
                    error.name() == Some("org.freedesktop.Secret.Error.IsLocked")
                }
                _ => false,
            };
            if locked {
                return PeerError::new(
                    "unsupported",
                    "peer credentials keyring is locked; unlock it by logging in to your desktop session or using your keyring app and try again",
                );
            }
            if matches!(cause, Some(dbus_secret_service::Error::Prompt)) {
                return PeerError::new(
                    "unsupported",
                    "peer credentials keyring unlock prompt was dismissed; unlock it in your keyring app and try again",
                );
            }
            return PeerError::new(
                "unsupported",
                format!(
                    "peer credentials need a Secret Service keyring such as GNOME Keyring or KWallet: {error}"
                ),
            );
        }
        storage_error(error)
    }

    impl SecretStore for KeychainStore {
        fn load(&self) -> Result<Tokens, PeerError> {
            match self.0.get_password() {
                Ok(secret) => serde_json::from_str(&secret).map_err(storage_error),
                Err(keyring::Error::NoEntry) => Ok(Tokens::new()),
                Err(error) => Err(keyring_error(error)),
            }
        }
        fn save(&self, tokens: &Tokens) -> Result<(), PeerError> {
            self.0
                .set_password(&serde_json::to_string(tokens).map_err(storage_error)?)
                .map_err(keyring_error)
        }
    }

    pub fn secrets(service: &str) -> Result<Box<dyn SecretStore>, PeerError> {
        Ok(Box::new(KeychainStore(
            keyring::Entry::new(service, "tokens").map_err(keyring_error)?,
        )))
    }
}
pub use native::secrets as native_secrets;

pub struct PeerStore {
    path: PathBuf,
    secrets: Box<dyn SecretStore>,
    lock: Mutex<()>,
}
impl PeerStore {
    pub fn new(path: PathBuf, secrets: Box<dyn SecretStore>) -> Arc<Self> {
        Arc::new(Self {
            path,
            secrets,
            lock: Mutex::new(()),
        })
    }
    pub fn validate_credential(&self, peer: &PeerSummary, token: &str) -> Result<(), PeerError> {
        let (current, credential) = self.credential(&peer.device_id)?;
        if current != *peer || credential != token {
            return Err(PeerError::new(
                "pairing_changed",
                "Peer pairing changed during the ticket request",
            ));
        }
        Ok(())
    }
    fn read(&self) -> Result<Vec<PeerSummary>, PeerError> {
        let error = |reason| storage_error(format!("{}: {reason}", self.path.display()));
        match std::fs::read(&self.path) {
            Ok(bytes) => {
                let value: Value =
                    serde_json::from_slice(&bytes).map_err(|reason| error(reason.to_string()))?;
                if value.get("version") != Some(&json!(1)) {
                    let found = value
                        .get("version")
                        .map_or_else(|| "none".into(), Value::to_string);
                    return Err(error(format!("version {found}; expected 1")));
                }
                let file: PeerFile =
                    serde_json::from_value(value).map_err(|reason| error(reason.to_string()))?;
                debug_assert_eq!(file.version, 1);
                Ok(file.peers)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(reason) => Err(error(reason.to_string())),
        }
    }
    pub fn list(&self) -> Result<Vec<PeerSummary>, PeerError> {
        let _guard = self.lock.lock().map_err(storage_error)?;
        self.read()
    }
    fn write(&self, records: &[PeerSummary]) -> Result<(), PeerError> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| storage_error("Missing parent"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)
                .map_err(storage_error)?;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
                .map_err(storage_error)?;
        }
        let temporary = parent.join(format!(".peers-{}.tmp", uuid::Uuid::new_v4()));
        let result = (|| {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary).map_err(storage_error)?;
            file.write_all(
                &serde_json::to_vec(&json!({ "version": 1, "peers": records }))
                    .map_err(storage_error)?,
            )
            .map_err(storage_error)?;
            file.sync_all().map_err(storage_error)?;
            std::fs::rename(&temporary, &self.path).map_err(storage_error)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }

    pub fn paired(
        &self,
        mut summary: PeerSummary,
        token: String,
        now: i64,
    ) -> Result<PeerSummary, PeerError> {
        refuse_reserved(&summary.environment_id)?;
        let _guard = self.lock.lock().map_err(storage_error)?;
        let mut records = self.read()?;
        if let Some(existing) = records.iter().find(|peer| {
            peer.environment_id == summary.environment_id
                && peer.base_url != summary.base_url
                && peer.state == PeerState::Paired
        }) {
            return Err(PeerError::new(
                "environment_conflict",
                format!(
                    "Environment {} is already paired at {} ({})",
                    summary.environment_id, existing.base_url, existing.name
                ),
            ));
        }
        let old = self.secrets.load()?;
        let mut tokens = old.clone();
        let mut history = Vec::new();
        records.retain(|peer| {
            if peer.environment_id == summary.environment_id {
                tokens.remove(&peer.device_id);
                history = peer.history.clone();
                false
            } else {
                true
            }
        });
        summary.state = PeerState::Paired;
        summary.paired_at = Some(now);
        summary.history = history;
        summary.record(PeerEventKind::Paired, None, now);
        tokens.insert(summary.device_id.clone(), token);
        records.push(summary.clone());
        self.secrets.save(&tokens)?;
        if let Err(error) = self.write(&records) {
            self.secrets.save(&old)?;
            return Err(error);
        }
        Ok(summary)
    }

    pub fn disconnect(
        &self,
        device_id: &str,
        cause: DisconnectCause,
        now: i64,
    ) -> Result<PeerSummary, PeerError> {
        let _guard = self.lock.lock().map_err(storage_error)?;
        let mut records = self.read()?;
        let index = records
            .iter()
            .position(|peer| peer.device_id == device_id)
            .ok_or_else(|| PeerError::new("unpaired", "This machine isn't saved"))?;
        let peer = &records[index];
        let (event, actor) = match (peer.state, cause) {
            (PeerState::Disconnected, _) => return Ok(peer.clone()),
            (PeerState::Paired, DisconnectCause::This) => {
                records[index].state = PeerState::Disconnecting;
                self.write(&records)?;
                return Ok(records[index].clone());
            }
            (PeerState::Disconnecting, _) => (PeerEventKind::Disconnected, Some(PeerActor::This)),
            (PeerState::Paired, DisconnectCause::Machine) => {
                (PeerEventKind::Disconnected, Some(PeerActor::Machine))
            }
            (PeerState::Paired, DisconnectCause::AccessEnded) => (PeerEventKind::AccessEnded, None),
        };
        self.finish(&mut records, index, event, actor, now)?;
        Ok(records[index].clone())
    }

    fn finish(
        &self,
        records: &mut [PeerSummary],
        index: usize,
        event: PeerEventKind,
        actor: Option<PeerActor>,
        now: i64,
    ) -> Result<(), PeerError> {
        let mut tokens = self.secrets.load()?;
        if tokens.remove(&records[index].device_id).is_some() {
            self.secrets.save(&tokens)?;
        }
        records[index].state = PeerState::Disconnected;
        records[index].record(event, actor, now);
        self.write(records)
    }

    pub fn recover(&self, now: i64) -> Result<(), PeerError> {
        let _guard = self.lock.lock().map_err(storage_error)?;
        let mut records = self.read()?;
        let tokens = self.secrets.load()?;
        for index in 0..records.len() {
            match records[index].state {
                PeerState::Disconnecting => self.finish(
                    &mut records,
                    index,
                    PeerEventKind::Disconnected,
                    Some(PeerActor::This),
                    now,
                )?,
                PeerState::Paired if !tokens.contains_key(&records[index].device_id) => {
                    self.finish(&mut records, index, PeerEventKind::AccessEnded, None, now)?
                }
                _ => {}
            }
        }
        Ok(())
    }
    pub fn credential(&self, device_id: &str) -> Result<(PeerSummary, String), PeerError> {
        let _guard = self.lock.lock().map_err(storage_error)?;
        let peer = self
            .read()?
            .into_iter()
            .find(|peer| peer.device_id == device_id)
            .ok_or_else(|| PeerError::new("unpaired", "This peer was removed"))?;
        if peer.state != PeerState::Paired {
            return Err(PeerError::new(
                "unpaired",
                "This machine is disconnected. Connect it to pair again.",
            ));
        }
        let token = self.secrets.load()?.remove(device_id).ok_or_else(|| {
            PeerError::new("unpaired", "This peer has no credential. Re-pair it.")
        })?;
        Ok((peer, token))
    }
}

fn origin(base_url: &str) -> Result<url::Url, PeerError> {
    let invalid = || {
        PeerError::new(
            "invalid_link",
            "Use an HTTPS origin, or HTTP on 127.0.0.1/[::1], without a path, credentials, query or fragment",
        )
    };
    let parsed = url::Url::parse(base_url).map_err(|_| invalid())?;
    let loopback = matches!(parsed.host(), Some(url::Host::Ipv4(ip)) if ip == std::net::Ipv4Addr::LOCALHOST)
        || matches!(parsed.host(), Some(url::Host::Ipv6(ip)) if ip == std::net::Ipv6Addr::LOCALHOST);
    if !(parsed.scheme() == "https" || parsed.scheme() == "http" && loopback)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || base_url != parsed.origin().ascii_serialization()
    {
        return Err(invalid());
    }
    Ok(parsed)
}

pub struct HttpResponse {
    status: u16,
    data: Value,
}
pub trait PeerHttp {
    fn post(
        &self,
        url: String,
        body: Option<Value>,
        token: Option<String>,
    ) -> impl Future<Output = Result<HttpResponse, PeerError>> + Send;
}
pub struct NativeHttp(reqwest::Client);
impl NativeHttp {
    pub fn new() -> Result<Self, PeerError> {
        Ok(Self(
            reqwest::Client::builder()
                .timeout(HTTP_DEADLINE)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| PeerError::new("unavailable", "Could not initialize peer HTTP"))?,
        ))
    }
}
impl PeerHttp for NativeHttp {
    async fn post(
        &self,
        url: String,
        body: Option<Value>,
        token: Option<String>,
    ) -> Result<HttpResponse, PeerError> {
        let mut request = self.0.post(url);
        if let Some(body) = body {
            request = request.json(&body);
        }
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.map_err(|error| {
            if error.is_timeout() {
                PeerError::new("timeout", "Peer request timeout: 12000 ms")
            } else {
                PeerError::new("unavailable", "Could not reach the host")
            }
        })?;
        let status = response.status().as_u16();
        let data = response.json().await.map_err(|error| {
            if error.is_timeout() {
                PeerError::new("timeout", "Peer request timeout: 12000 ms")
            } else {
                PeerError::new("unavailable", "Host returned an invalid response")
            }
        })?;
        Ok(HttpResponse { status, data })
    }
}
fn response(response: HttpResponse, token: Option<&str>) -> Result<Value, PeerError> {
    if response.status == 200 {
        return Ok(response.data);
    }
    let reason = response.data["reason"].as_str().unwrap_or("request_failed");
    let message = response.data["message"]
        .as_str()
        .unwrap_or("Host rejected the request");
    let message = if let Some(token) = token {
        message.replace(token, "[redacted]")
    } else {
        message.to_string()
    };
    let message = if let Some(secret) = response.data["deviceToken"]
        .as_str()
        .filter(|secret| !secret.is_empty())
    {
        message.replace(secret, "[redacted]")
    } else {
        message
    };

    if response.status == 401 && token.is_some() {
        if TOKEN_REFUSALS.contains(&reason) {
            return Err(PeerError::new("unpaired", format!("{reason}: {message}")));
        }
        return Err(PeerError::new(
            "unavailable",
            "Host request failed (HTTP 401)",
        ));
    }
    Err(PeerError::new(
        reason,
        format!("{message} (HTTP {})", response.status),
    ))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppIdentity {
    name: String,
    #[serde(default)]
    icon: Option<String>,
    updated_at: i64,
}

pub async fn request_pair(
    http: &impl PeerHttp,
    base_url: String,
    code: String,
    device: AppIdentity,
    device_key: String,
    app: &str,
) -> Result<(PeerSummary, String), PeerError> {
    let parsed = origin(&base_url)?;
    let mut body = json!({"code": code, "device": {"name": device.name, "kind": "desktop", "app": app, "key": device_key, "updatedAt": device.updated_at}});
    if let Some(icon) = device.icon {
        body["device"]["icon"] = icon.into();
    }
    let data = response(
        http.post(format!("{base_url}/auth/pair"), Some(body), None)
            .await?,
        None,
    )?;
    let field = |key: &str| {
        data[key]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .ok_or_else(|| {
                PeerError::new("unavailable", "Host returned an invalid pairing response")
            })
    };

    let environment_id = field("environmentId")?;
    refuse_reserved(&environment_id)?;
    let name = ["name", "hostName"]
        .iter()
        .find_map(|key| data[key].as_str().filter(|value| !value.is_empty()))
        .map_or_else(|| parsed.authority().to_string(), str::to_string);
    Ok((
        PeerSummary {
            device_id: field("deviceId")?,
            environment_id,
            name,
            base_url,
            state: PeerState::Paired,
            paired_at: None,
            history: Vec::new(),
        },
        field("deviceToken")?,
    ))
}
#[derive(Serialize)]
pub struct PeerTicket {
    pub url: String,
    pub ticket: String,
}
pub async fn request_ticket(
    http: &impl PeerHttp,
    peer: &PeerSummary,
    token: &str,
) -> Result<PeerTicket, PeerError> {
    let url = socket_url(peer)?;
    let data = response(
        http.post(
            format!("{}/auth/ticket", peer.base_url),
            None,
            Some(token.to_string()),
        )
        .await?,
        Some(token),
    )?;
    let ticket = data["ticket"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| PeerError::new("unavailable", "Host returned an invalid ticket response"))?;
    Ok(PeerTicket {
        url,
        ticket: ticket.to_string(),
    })
}

pub fn socket_url(peer: &PeerSummary) -> Result<String, PeerError> {
    let mut url = origin(&peer.base_url)?;
    url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
        .map_err(|_| PeerError::new("invalid_link", "Invalid peer scheme"))?;
    url.set_path("/ws");
    Ok(url.into())
}

#[cfg(test)]
#[path = "peers_tests.rs"]
mod tests;
