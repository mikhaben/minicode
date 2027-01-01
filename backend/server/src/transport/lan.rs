mod identity;
mod network;

use std::io;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;

use identity::Identity;
pub use network::{LanListener, LanNetwork, MachineLan, SYNTHETIC_LAN_FILE, SyntheticLan};

use super::listen::{self, Incoming};
use minicode_kernel::Clock;
use minicode_platform::lan::LanInterface;
use minicode_protocol::LanRoute;
use minicode_protocol::settings::SettingKey;
use minicode_runtime::TopicItem;

pub const RECHECK: Duration = super::connection::PING_AFTER;

const PEER_WARNING_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct LanConfig {
    pub settings: watch::Receiver<TopicItem>,
    pub network: Arc<dyn LanNetwork>,
    pub identity: PathBuf,
    pub recheck: Duration,
}

#[derive(Default)]
pub(super) struct Published(Mutex<Option<LanRoute>>);

impl Published {
    pub(super) fn route(&self) -> Option<LanRoute> {
        self.held().clone()
    }

    fn set(&self, route: Option<LanRoute>) {
        *self.held() = route;
    }

    fn held(&self) -> MutexGuard<'_, Option<LanRoute>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(super) struct Lan<R> {
    pub config: LanConfig,
    pub port: u16,
    pub clock: Clock,
    pub published: Arc<Published>,
    pub router: R,
    pub connections: usize,
    pub shutdown: CancellationToken,
}

struct Scope {
    interface: LanInterface,
    port: u16,
    stop: CancellationToken,
    released: oneshot::Receiver<()>,
}

#[derive(Default)]
struct Listening {
    identity: Option<Identity>,
    scopes: Vec<Scope>,
    serving: JoinSet<()>,
    failure: Option<(&'static str, String)>,
}

impl<R: Fn(CancellationToken) -> axum::Router> Lan<R> {
    pub(super) async fn run(mut self) {
        let mut listening = Listening::default();
        loop {
            let allowed = allows(&self.config.settings.borrow_and_update());
            if allowed {
                self.reconcile(&mut listening).await;
            } else {
                self.close(&mut listening, |_| true, "off").await;
                listening.failure = None;
            }
            tokio::select! {
                biased;
                () = self.shutdown.cancelled() => break,
                changed = self.config.settings.changed() => if changed.is_err() { break },
                () = tokio::time::sleep(self.config.recheck), if allowed => {}
            }
            while listening.serving.try_join_next().is_some() {}
        }
        self.close(&mut listening, |_| true, "stopped").await;
        while listening.serving.join_next().await.is_some() {}
    }

    async fn reconcile(&self, listening: &mut Listening) {
        let wanted = match self.config.network.interfaces() {
            Ok(wanted) => wanted,
            Err(error) => return listening.failed("interfaces", format!("{:?}", error.kind())),
        };
        self.close(
            listening,
            |scope| !wanted.contains(&scope.interface),
            "interface_gone",
        )
        .await;
        if wanted.is_empty() {
            listening.failure = None;
            return;
        }
        let now = self.clock.now_ms();
        let current = listening.identity.take();
        let identity = match current.filter(|identity| !identity.expired(now)) {
            Some(identity) => identity,
            None => {
                self.close(listening, |_| true, "identity_expired").await;
                match self.load_identity(now).await {
                    Ok(identity) => identity,
                    Err(kind) => return listening.failed("identity", kind.to_owned()),
                }
            }
        };
        listening.identity = Some(identity.clone());
        if !allows(&self.config.settings.borrow()) {
            return;
        }
        let mut failure = None;
        for interface in &wanted {
            if listening
                .scopes
                .iter()
                .any(|scope| scope.interface == *interface)
            {
                continue;
            }
            match self
                .open(interface, &identity, &mut listening.serving)
                .await
            {
                Ok(scope) => {
                    tracing::info!(
                        event = "lan.listening",
                        outcome = "ok",
                        interface = interface.name.as_str(),
                        port = scope.port,
                    );
                    listening.scopes.push(scope);
                }
                Err(error) => {
                    failure = Some(format!("{}: {:?}", interface.name, error.kind()));
                }
            }
        }
        match failure {
            Some(failure) => listening.failed("bind", failure),
            None => listening.failure = None,
        }
        self.publish(listening);
    }

    async fn load_identity(&self, now: i64) -> Result<Identity, &'static str> {
        let path = self.config.identity.clone();
        tokio::task::spawn_blocking(move || identity::load_or_create(&path, now))
            .await
            .map_err(|_| "identity_task")?
            .map_err(|error| error.kind())
    }

    async fn open(
        &self,
        interface: &LanInterface,
        identity: &Identity,
        serving: &mut JoinSet<()>,
    ) -> io::Result<Scope> {
        let listener = self.config.network.bind(interface, self.port).await?;
        let port = listener.port()?;
        let stop = self.shutdown.child_token();
        let (open, released) = oneshot::channel();
        let mut peers = Peers {
            listener,
            interface: interface.clone(),
            warned: None,
            _open: open,
        };
        let router = (self.router)(stop.clone());
        let tls = TlsAcceptor::from(Arc::clone(&identity.tls));
        let connections = self.connections;
        let stopping = stop.clone();
        serving.spawn(async move {
            let secure = move |stream| tls.accept(stream);
            let accepted = listen::accept(&mut peers, router, connections, stopping, secure).await;
            drop(peers);
            listen::drain(accepted).await;
        });
        Ok(Scope {
            interface: interface.clone(),
            port,
            stop,
            released,
        })
    }

    async fn close(
        &self,
        listening: &mut Listening,
        ends: impl Fn(&Scope) -> bool,
        reason: &'static str,
    ) {
        let (ended, kept): (Vec<Scope>, Vec<Scope>) = std::mem::take(&mut listening.scopes)
            .into_iter()
            .partition(|scope| ends(scope));
        listening.scopes = kept;
        if ended.is_empty() {
            return;
        }
        self.publish(listening);
        for scope in &ended {
            scope.stop.cancel();
        }
        for scope in ended {
            let _ = scope.released.await;
            tracing::info!(
                event = "lan.closed",
                outcome = "ended",
                interface = scope.interface.name.as_str(),
                reason,
            );
        }
    }

    fn publish(&self, listening: &Listening) {
        let route = listening
            .scopes
            .first()
            .zip(listening.identity.as_ref())
            .map(|(scope, identity)| LanRoute {
                host: self
                    .config
                    .network
                    .host_name()
                    .unwrap_or_else(|| scope.interface.address.to_string()),
                port: scope.port,
                cert_sha256: identity.sha256.clone(),
            });
        self.published.set(route);
    }
}

impl Listening {
    fn failed(&mut self, stage: &'static str, error_kind: String) {
        let failure = (stage, error_kind);
        if self.failure.as_ref() != Some(&failure) {
            tracing::warn!(
                event = "lan.failed",
                outcome = "error",
                stage,
                error_kind = failure.1.as_str(),
            );
            self.failure = Some(failure);
        }
    }
}

fn allows(settings: &TopicItem) -> bool {
    settings
        .data
        .to_value()
        .get("settings")
        .and_then(|settings| settings.get(SettingKey::ConnectionsAllowLocal.as_str()))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

struct Peers {
    listener: Box<dyn LanListener>,
    interface: LanInterface,
    warned: Option<Instant>,
    _open: oneshot::Sender<()>,
}

impl Incoming for Peers {
    async fn next(&mut self) -> io::Result<TcpStream> {
        loop {
            let (stream, peer) = self.listener.accept().await?;
            if matches!(peer.ip(), IpAddr::V4(peer) if self.interface.reaches(peer)) {
                return Ok(stream);
            }
            let now = Instant::now();
            if self
                .warned
                .is_none_or(|last| now.saturating_duration_since(last) >= PEER_WARNING_EVERY)
            {
                self.warned = Some(now);
                tracing::warn!(
                    event = "listener.peer_refused",
                    outcome = "refused",
                    error_kind = "other_network",
                );
            }
        }
    }
}
