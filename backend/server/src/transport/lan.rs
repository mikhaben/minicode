mod identity;
mod network;

use std::io;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::{CancellationToken, DropGuard};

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
pub(super) struct Published {
    settings: OnceLock<watch::Receiver<TopicItem>>,
    route: Mutex<Option<LanRoute>>,
}

impl Published {
    pub(super) fn follow(&self, settings: watch::Receiver<TopicItem>) {
        let _ = self.settings.set(settings);
    }

    pub(super) fn allowed(&self) -> bool {
        self.settings
            .get()
            .is_some_and(|settings| allows(&settings.borrow()))
    }

    pub(super) fn route(&self) -> Option<LanRoute> {
        let route = self.held().clone();
        route.filter(|_| self.allowed())
    }

    fn set(&self, route: Option<LanRoute>) {
        *self.held() = route;
    }

    fn held(&self) -> MutexGuard<'_, Option<LanRoute>> {
        self.route.lock().unwrap_or_else(PoisonError::into_inner)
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

#[derive(PartialEq, Eq)]
struct Failure {
    stage: &'static str,
    interface: Option<String>,
    kind: String,
}

struct Scope {
    interface: LanInterface,
    port: u16,
    stop: CancellationToken,
    released: CancellationToken,
}

#[derive(Default)]
struct Listening {
    identity: Option<Identity>,
    host_name: Option<String>,
    scopes: Vec<Scope>,
    serving: JoinSet<()>,
    failure: Option<Failure>,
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
                Some(_) = listening.serving.join_next(), if !listening.serving.is_empty() => {}
                () = tokio::time::sleep(self.config.recheck), if allowed => {}
            }
        }
        self.close(&mut listening, |_| true, "stopped").await;
        while listening.serving.join_next().await.is_some() {}
    }

    async fn reconcile(&self, listening: &mut Listening) {
        let read = tokio::select! {
            biased;
            () = self.withdrawn() => return,
            read = self.read_network() => read,
        };
        let wanted = match read {
            Ok((wanted, host_name)) => {
                listening.host_name = host_name;
                wanted
            }
            Err(error) => {
                self.close(listening, |_| true, "interfaces_unknown").await;
                return listening.failed("interfaces", None, format!("{:?}", error.kind()));
            }
        };
        self.close(
            listening,
            |scope| scope.released.is_cancelled() || !wanted.contains(&scope.interface),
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
                    Err(kind) => return listening.failed("identity", None, kind.to_owned()),
                }
            }
        };
        listening.identity = Some(identity.clone());
        let mut failure = None;
        for interface in &wanted {
            let served = |scope: &Scope| scope.interface == *interface;
            if listening.scopes.iter().any(served) {
                continue;
            }
            let bound = tokio::select! {
                biased;
                () = self.withdrawn() => return,
                bound = self.config.network.bind(interface, self.port) => bound,
            };
            match bound.and_then(|listener| {
                self.open(listener, interface, &identity, &mut listening.serving)
            }) {
                Ok(scope) => listening.scopes.push(scope),
                Err(error) => {
                    failure = Some((interface.name.clone(), format!("{:?}", error.kind())));
                }
            }
        }
        match failure {
            Some((interface, kind)) => listening.failed("bind", Some(interface), kind),
            None => listening.failure = None,
        }
        self.publish(listening);
    }

    async fn withdrawn(&self) {
        let mut settings = self.config.settings.clone();
        tokio::select! {
            () = self.shutdown.cancelled() => {}
            _ = settings.wait_for(|settings| !allows(settings)) => {}
        }
    }

    async fn read_network(&self) -> io::Result<(Vec<LanInterface>, Option<String>)> {
        let network = Arc::clone(&self.config.network);
        tokio::task::spawn_blocking(move || Ok((network.interfaces()?, network.host_name())))
            .await
            .map_err(io::Error::other)?
    }

    async fn load_identity(&self, now: i64) -> Result<Identity, &'static str> {
        let path = self.config.identity.clone();
        tokio::task::spawn_blocking(move || identity::load_or_create(&path, now))
            .await
            .map_err(|_| "identity_task")?
            .map_err(|error| error.kind())
    }

    fn open(
        &self,
        listener: Box<dyn LanListener>,
        interface: &LanInterface,
        identity: &Identity,
        serving: &mut JoinSet<()>,
    ) -> io::Result<Scope> {
        let port = listener.port()?;
        let stop = self.shutdown.child_token();
        let released = CancellationToken::new();
        let mut peers = Peers {
            listener,
            interface: interface.clone(),
            warned: None,
            _open: released.clone().drop_guard(),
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
        tracing::info!(
            event = "lan.listening",
            outcome = "ok",
            interface = interface.name.as_str(),
            port,
        );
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
            scope.released.cancelled().await;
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
                host: listening
                    .host_name
                    .clone()
                    .unwrap_or_else(|| scope.interface.address.to_string()),
                port: scope.port,
                cert_sha256: identity.sha256.clone(),
            });
        self.published.set(route);
    }
}

impl Listening {
    fn failed(&mut self, stage: &'static str, interface: Option<String>, kind: String) {
        let failure = Failure {
            stage,
            interface,
            kind,
        };
        if self.failure.as_ref() != Some(&failure) {
            tracing::warn!(
                event = "lan.failed",
                outcome = "error",
                stage,
                interface = failure.interface.as_deref(),
                error_kind = failure.kind.as_str(),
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
    _open: DropGuard,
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
