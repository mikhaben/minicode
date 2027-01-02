pub(crate) mod auth;
mod connection;
mod dispatch;
mod http;
mod io;
pub mod lan;
pub(crate) mod listen;
pub(crate) mod outbound;
pub(crate) mod subscription;

use std::collections::HashMap;
use std::io as std_io;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use tokio::net::{TcpListener, UnixListener};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tower_http::cors::{AllowOrigin, CorsLayer};

pub use listen::{BindError, bind_loopback, bind_socket, check_socket_path};

use self::io::{MeteredListener, Progress};
use crate::auth::{DeviceId, DeviceStore, PairingCodes};
use auth::{Credential, TicketBinding, Tickets, WEBVIEW_PROTOCOL};
use http::{HTTP_BODY_BYTES, device_ticket, pair, pairing_base, wrong_auth_method};
use listen::PeerChecked;
use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::fs::current_uid;
use minicode_protocol::auth::{
    AuthDevicesList, AuthDevicesRevoke, AuthDevicesUpdate, AuthPairingCreate, AuthTicket,
    DeviceActor, DevicesListed, PairingCreated,
};
use minicode_protocol::backend::NoParams;
use minicode_protocol::schema::MethodSpec;
use minicode_protocol::{
    BuildStamp, ClientKind, DEFLATE_TEXT, DEVICE_UPGRADE, GATEWAY_STREAM, Namespace,
    PROTOCOL_GENERATION, WS_PATH, Welcome,
};
use minicode_runtime::{
    Added, AlreadyAttached, ApiSpec, ClientInfo, Clients, Gateway, GrantVerifier, MethodEntry,
    Registry, Via,
};

const WS_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

pub fn api() -> ApiSpec {
    ApiSpec {
        methods: vec![
            MethodSpec::of::<AuthTicket>(),
            MethodSpec::of::<AuthPairingCreate>(),
            MethodSpec::of::<AuthDevicesList>(),
            MethodSpec::of::<AuthDevicesRevoke>(),
            MethodSpec::of::<AuthDevicesUpdate>(),
        ],
        capabilities: vec![GATEWAY_STREAM, DEFLATE_TEXT, DEVICE_UPGRADE],
        ..ApiSpec::default()
    }
}

pub struct TransportConfig {
    pub tcp_connections: usize,
    pub registry: Arc<Registry>,
    pub clients: Clients,
    pub namespace: Namespace,
    pub environment_id: String,
    pub boot_id: String,
    pub build: String,
    pub version: Option<String>,
    pub stamp: Option<BuildStamp>,
    pub clock: Clock,
    pub gateway: Option<Arc<dyn Gateway>>,
    pub devices: Option<DeviceStore>,
    pub grants: Option<Arc<dyn GrantVerifier>>,
}

pub struct Transport {
    shared: Arc<Shared>,
    port: Arc<AtomicU16>,
    tcp_connections: usize,
    lan: Option<lan::LanConfig>,
}

pub(crate) struct Shared {
    pub registry: Arc<Registry>,
    builtins: Registry,
    pub clients: Clients,
    pub namespace: Namespace,
    pub environment_id: String,
    pub boot_id: String,
    pub clock: Clock,
    pub gateway: Option<Arc<dyn Gateway>>,
    pub grants: Option<Arc<dyn GrantVerifier>>,
    tickets: Arc<Tickets>,
    codes: Arc<PairingCodes>,
    devices: Option<DeviceStore>,
    port: Arc<AtomicU16>,
    failures: auth::Failures,
    connection_ids: AtomicU64,
    connections: Mutex<HashMap<u64, (Option<DeviceId>, CancellationToken)>>,
    lan: Arc<lan::Published>,
    pub welcome: Welcome,
}

impl Shared {
    pub(crate) fn cancel_device(&self, device: &DeviceId) {
        for (owner, token) in self
            .connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
        {
            if owner.as_ref() == Some(device) {
                token.cancel();
            }
        }
    }

    fn attach(
        &self,
        client: &ClientInfo,
        token: CancellationToken,
    ) -> Result<Added, AlreadyAttached> {
        let added = {
            let mut connections = self
                .connections
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let added = self.clients.add(client.clone())?;
            connections.insert(added.incarnation, (client.device.clone(), token));
            if let Some(evicted) = added.evicted
                && let Some((_, token)) = connections.get(&evicted)
            {
                token.cancel();
            }
            added
        };
        self.clients.notify_added(client);
        Ok(added)
    }

    fn unregister(&self, incarnation: u64) {
        self.connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&incarnation);
    }

    fn welcome_for(&self, client: &ClientInfo) -> Welcome {
        let mut welcome = self.welcome.clone();
        let phone = client.device.is_some() && client.kind == ClientKind::Mobile;
        if phone && let Some(route) = self.lan.consented() {
            welcome.lan = route.map(Box::new);
            welcome.capabilities.push(LAN_ENABLED.to_owned());
            welcome.capabilities.sort_unstable();
        }
        welcome
    }

    fn connection_id(&self) -> String {
        format!(
            "c{}",
            self.connection_ids.fetch_add(1, Ordering::Relaxed) + 1
        )
    }

    pub(crate) fn method(&self, name: &str) -> Option<&MethodEntry> {
        self.builtins
            .method_entry(name)
            .or_else(|| self.registry.method_entry(name))
    }
}

impl Transport {
    pub fn new(config: TransportConfig) -> Transport {
        let tickets = Arc::new(Tickets::new(config.clock.clone()));
        let codes = Arc::new(PairingCodes::new(config.clock.clone()));
        let mut builtins = Registry::new();
        let minting = Arc::clone(&tickets);
        builtins.method::<AuthTicket, _, _>(move |_ctx, _params| {
            let started = tokio::time::Instant::now();
            let ticket = minting.mint();
            ticket_logged("socket", &ticket, None, started);
            async move { ticket }
        });
        let pairing = Arc::clone(&codes);
        let namespace = config.namespace;
        let port = Arc::new(AtomicU16::new(0));
        let pairing_port = Arc::clone(&port);
        builtins.method::<AuthPairingCreate, _, _>(move |_ctx, params| {
            let pairing = Arc::clone(&pairing);
            let port = pairing_port.load(Ordering::Relaxed);
            async move {
                let tailscale = params.tailscale == Some(true);
                let base = match (params.base.as_deref(), params.tailscale) {
                    (Some(base), None) => pairing_base(base, namespace)?,
                    (None, Some(true)) => crate::daemon::pair::tailscale_base(port).await?,
                    _ => {
                        return Err(BackendError::new(
                            ErrorCode::BadRequest,
                            "provide exactly one of base or tailscale: true",
                        )
                        .with_reason("pairing_base_required"));
                    }
                };
                let (code, expires_at) = pairing.mint()?;
                tracing::info!(event = "auth.pairing.created", outcome = "ok", tailscale);
                let link = format!("{base}/pair#code={code}");
                Ok(PairingCreated {
                    qr: crate::daemon::pair::pairing_qr(&link),
                    link,
                    code,
                    expires_at,
                })
            }
        });
        let devices = config.devices.clone();
        builtins.method::<AuthDevicesList, _, _>(move |_ctx, _params| {
            let devices = devices.clone();
            async move {
                let devices = devices.ok_or_else(storage_unavailable)?;
                Ok(DevicesListed {
                    devices: devices.list().await?,
                })
            }
        });
        let devices = config.devices.clone();
        let revoked_tickets = tickets.clone();
        builtins.method::<AuthDevicesRevoke, _, _>(move |ctx, params| {
            let devices = devices.clone();
            let tickets = revoked_tickets.clone();
            async move {
                let devices = devices.ok_or_else(storage_unavailable)?;
                let actor = if ctx.client.device.as_deref() == Some(params.device_id.as_str()) {
                    DeviceActor::Device
                } else {
                    DeviceActor::Machine
                };
                if !devices
                    .revoke(&params.device_id, &ctx.client.id.0, actor)
                    .await?
                {
                    return Err(BackendError::new(ErrorCode::NotFound, "unknown device")
                        .with_reason("unknown_device"));
                }
                tickets.drop_for(&params.device_id);
                Ok(NoParams {})
            }
        });
        let devices = config.devices.clone();
        builtins.method::<AuthDevicesUpdate, _, _>(move |ctx, params| {
            let devices = devices.clone();
            async move {
                if let Some(own) = &ctx.client.device
                    && *own != params.device_id
                {
                    return Err(BackendError::new(
                        ErrorCode::Forbidden,
                        "A paired device can change only its own name and icon.",
                    )
                    .with_reason("other_device"));
                }
                let devices = devices.ok_or_else(storage_unavailable)?;
                devices
                    .update(params, &ctx.client.id.0)
                    .await?
                    .ok_or_else(|| {
                        BackendError::new(ErrorCode::NotFound, "unknown device")
                            .with_reason("unknown_device")
                    })
            }
        });
        let mut methods = config.registry.methods();
        for name in builtins.methods() {
            assert!(
                config.registry.method_entry(name).is_none(),
                "method {name} is registered twice: transport serves it"
            );
            methods.push(name);
        }
        methods.sort_unstable();
        let welcome = Welcome {
            protocol: PROTOCOL_GENERATION,
            boot_id: config.boot_id.clone(),
            environment_id: config.environment_id.clone(),
            namespace: config.namespace,
            build: config.build,
            methods: methods.into_iter().map(str::to_owned).collect(),
            topics: names(config.registry.topics()),
            capabilities: names(config.registry.capabilities()),
            device: None,
            connection_id: None,
            version: config.version,
            stamp: config.stamp,
            lan: None,
        };
        Transport {
            lan: None,
            tcp_connections: config.tcp_connections,
            port: port.clone(),
            shared: Arc::new(Shared {
                registry: config.registry,
                builtins,
                clients: config.clients,
                namespace: config.namespace,
                environment_id: config.environment_id,
                boot_id: config.boot_id,
                clock: config.clock,
                gateway: config.gateway,
                grants: config.grants,
                tickets,
                codes,
                devices: config.devices,
                port,
                failures: auth::Failures::default(),
                connection_ids: AtomicU64::new(0),
                connections: Mutex::new(HashMap::new()),
                lan: Arc::default(),
                welcome,
            }),
        }
    }

    pub fn with_lan(mut self, config: lan::LanConfig) -> Transport {
        self.shared.lan.follow(config.settings.clone());
        self.lan = Some(config);
        self
    }

    pub async fn serve(
        &self,
        socket: UnixListener,
        tcp: TcpListener,
        shutdown: CancellationToken,
    ) -> std_io::Result<()> {
        let port = tcp.local_addr()?.port();
        self.port.store(port, Ordering::Relaxed);
        let audit_shared = self.shared.clone();
        let audit_stop = shutdown.clone();
        let audit = tokio::spawn(async move {
            let window = std::time::Duration::from_secs(60);
            let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + window, window);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    () = audit_stop.cancelled() => break,
                    _ = tick.tick() => audit_shared.failures.flush(),
                }
            }
        });
        let (live, mut all_closed) = mpsc::channel::<()>(1);
        let app = |via| {
            let mut router = Router::new().route(
                WS_PATH,
                match via {
                    Via::Socket => get(socket_upgrade),
                    Via::Webview => get(webview_upgrade),
                },
            );
            if via == Via::Webview {
                let namespace = self.shared.namespace;
                let cors = CorsLayer::new()
                    .allow_origin(AllowOrigin::predicate(move |origin, _| {
                        origin
                            .to_str()
                            .is_ok_and(|origin| auth::allowed_origin(origin, namespace))
                    }))
                    .allow_methods([Method::POST])
                    .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
                router = router.merge(
                    Router::new()
                        .route("/auth/pair", post(pair).fallback(wrong_auth_method))
                        .route(
                            "/auth/ticket",
                            post(device_ticket).fallback(wrong_auth_method),
                        )
                        .layer(DefaultBodyLimit::max(HTTP_BODY_BYTES))
                        .layer(cors)
                        .layer(tower_http::set_header::SetResponseHeaderLayer::overriding(
                            header::CACHE_CONTROL,
                            axum::http::HeaderValue::from_static("no-store"),
                        )),
                );
            }
            router.with_state(App {
                shared: Arc::clone(&self.shared),
                via,
                live: live.clone(),
                shutdown: shutdown.clone(),
            })
        };
        let socket = axum::serve(
            MeteredListener(PeerChecked::new(socket, current_uid())),
            app(Via::Socket).into_make_service_with_connect_info::<Progress>(),
        )
        .with_graceful_shutdown(shutdown.clone().cancelled_owned());
        let tcp = listen::serve_tcp(
            tcp,
            app(Via::Webview),
            self.tcp_connections,
            shutdown.clone(),
        );
        let lan = self.lan.clone().map(|config| {
            let shared = Arc::clone(&self.shared);
            tokio::spawn(
                lan::Lan {
                    config,
                    port,
                    clock: self.shared.clock.clone(),
                    published: Arc::clone(&self.shared.lan),
                    router: move |shutdown| {
                        Router::new()
                            .route(WS_PATH, get(lan_upgrade))
                            .with_state(App {
                                shared: Arc::clone(&shared),
                                via: Via::Webview,
                                live: live.clone(),
                                shutdown,
                            })
                    },
                    connections: self.tcp_connections,
                    shutdown: shutdown.clone(),
                }
                .run(),
            )
        });
        let (socket, tcp) = tokio::join!(socket.into_future(), tcp);
        if let Some(lan) = lan
            && let Err(error) = lan.await
        {
            tracing::warn!(
                event = "lan.failed",
                outcome = "error",
                stage = "task",
                error_kind = minicode_kernel::cause::joined(error.is_panic()).0,
            );
        }
        audit.abort();
        let _ = audit.await;
        all_closed.recv().await;
        socket.and(tcp)
    }
}

fn names(list: Vec<&'static str>) -> Vec<String> {
    list.into_iter().map(str::to_owned).collect()
}

#[derive(Clone)]
struct App {
    shared: Arc<Shared>,
    via: Via,
    live: mpsc::Sender<()>,
    shutdown: CancellationToken,
}

pub(crate) struct Opening {
    pub id: String,
    pub started: tokio::time::Instant,
    pub binding: TicketBinding,
    pub entry: &'static str,
}

const LAN_ENTRY: &str = "lan";

const LAN_ENABLED: &str = "lan-enabled-v1";

impl Opening {
    fn new(shared: &Shared, entry: &'static str) -> Opening {
        Opening {
            id: shared.connection_id(),
            started: tokio::time::Instant::now(),
            binding: TicketBinding::default(),
            entry,
        }
    }

    fn withdrawn(&self, shared: &Shared) -> bool {
        self.entry == LAN_ENTRY && !shared.lan.allowed()
    }

    pub(crate) fn closing(&self) -> String {
        if self.entry == LAN_ENTRY {
            "this machine's local connection closed".to_owned()
        } else {
            "the daemon is stopping".to_owned()
        }
    }
}

pub(crate) fn elapsed_ms(started: tokio::time::Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

pub(crate) fn via_name(via: Via) -> &'static str {
    match via {
        Via::Socket => "socket",
        Via::Webview => "webview",
    }
}

pub(crate) fn ticket_logged<T>(
    via: &'static str,
    outcome: &Result<T, BackendError>,
    device: Option<&DeviceId>,
    started: tokio::time::Instant,
) {
    let device_id = device.map(|device| device.as_str());
    match outcome {
        Ok(_) => tracing::info!(
            event = "auth.ticket.completed",
            outcome = "issued",
            via,
            device_id,
            duration_ms = elapsed_ms(started),
        ),
        Err(error) => tracing::info!(
            event = "auth.ticket.completed",
            outcome = "refused",
            via,
            reason = error.reason.as_deref().unwrap_or(error.code.as_str()),
            device_id,
            duration_ms = elapsed_ms(started),
        ),
    }
}

async fn socket_upgrade(
    State(app): State<App>,
    ConnectInfo(progress): ConnectInfo<Progress>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let opening = Opening::new(&app.shared, via_name(Via::Socket));
    match ws {
        Ok(ws) => upgrade(ws, app, opening, progress),
        Err(rejection) => {
            refusal_logged(&opening, rejection.status(), "not_upgrade");
            rejection.into_response()
        }
    }
}

async fn webview_upgrade(
    State(app): State<App>,
    ConnectInfo(progress): ConnectInfo<Progress>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let mut opening = Opening::new(&app.shared, via_name(Via::Webview));
    let admitted = auth::admitted_credential(&headers, app.shared.namespace, &app.shared.tickets);
    let credential = match admitted {
        Ok(credential) => credential,
        Err((status, reason)) => return refused(&app.shared, &opening, status, reason),
    };
    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => {
            refusal_logged(&opening, rejection.status(), "not_upgrade");
            return rejection.into_response();
        }
    };
    let binding = match credential {
        Credential::Ticket(ticket) => redeemed(&app.shared, &ticket).await,
        Credential::DeviceToken(token) => authenticated(&app.shared, &token).await,
    };
    opening.binding = match binding {
        Ok(binding) => binding,
        Err((status, reason)) => return refused(&app.shared, &opening, status, reason),
    };
    upgrade(ws.protocols([WEBVIEW_PROTOCOL]), app, opening, progress)
}

async fn lan_upgrade(
    State(app): State<App>,
    ConnectInfo(progress): ConnectInfo<Progress>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let mut opening = Opening::new(&app.shared, LAN_ENTRY);
    let token = match auth::device_token(&headers) {
        Ok(Some(token)) => token,
        Ok(None) => {
            let (status, reason) = (StatusCode::UNAUTHORIZED, "token_missing");
            return refused(&app.shared, &opening, status, reason);
        }
        Err((status, reason)) => return refused(&app.shared, &opening, status, reason),
    };
    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => {
            refusal_logged(&opening, rejection.status(), "not_upgrade");
            return rejection.into_response();
        }
    };
    opening.binding = match paired_mobile(&app.shared, &token).await {
        Ok(binding) => binding,
        Err((status, reason)) => return refused(&app.shared, &opening, status, reason),
    };
    if opening.withdrawn(&app.shared) {
        let (status, reason) = (StatusCode::SERVICE_UNAVAILABLE, "lan_off");
        return refused(&app.shared, &opening, status, reason);
    }
    upgrade(ws.protocols([WEBVIEW_PROTOCOL]), app, opening, progress)
}

async fn paired_mobile(
    shared: &Shared,
    token: &str,
) -> Result<TicketBinding, (StatusCode, &'static str)> {
    let binding = authenticated(shared, token).await?;
    let registered = match (&shared.devices, &binding.device) {
        (Some(devices), Some(device)) => devices.binding(device).await,
        _ => Ok(None),
    };
    match registered {
        Ok(Some((ClientKind::Mobile, _))) => Ok(binding),
        Ok(Some(_)) => Err((StatusCode::FORBIDDEN, "device_not_mobile")),
        Ok(None) => Err((StatusCode::UNAUTHORIZED, "device_unknown")),
        Err(_) => Err((StatusCode::INTERNAL_SERVER_ERROR, "device_store_failed")),
    }
}

async fn redeemed(
    shared: &Shared,
    ticket: &str,
) -> Result<TicketBinding, (StatusCode, &'static str)> {
    let binding = shared
        .tickets
        .redeem(ticket)
        .ok_or((StatusCode::UNAUTHORIZED, "ticket_invalid"))?;
    if let Some(id) = &binding.device {
        match &shared.devices {
            Some(devices) if devices.binding(id).await.ok().flatten().is_some() => {}
            _ => return Err((StatusCode::UNAUTHORIZED, "device_unknown")),
        }
    }
    Ok(binding)
}

async fn authenticated(
    shared: &Shared,
    token: &str,
) -> Result<TicketBinding, (StatusCode, &'static str)> {
    let devices = shared
        .devices
        .as_ref()
        .ok_or((StatusCode::UNAUTHORIZED, "token_invalid"))?;
    match devices.authenticate(token).await {
        Ok(Some(device)) => Ok(TicketBinding {
            device: Some(device),
        }),
        Ok(None) => Err((StatusCode::UNAUTHORIZED, "token_invalid")),
        Err(error) if error.code == ErrorCode::Forbidden => {
            Err((StatusCode::UNAUTHORIZED, "device_expired"))
        }
        Err(_) => Err((StatusCode::INTERNAL_SERVER_ERROR, "device_store_failed")),
    }
}

fn refused(
    shared: &Shared,
    opening: &Opening,
    status: StatusCode,
    reason: &'static str,
) -> Response {
    if shared.failures.upgrade() {
        refusal_logged(opening, status, reason);
    }
    (status, [(header::CONNECTION, "close")]).into_response()
}

fn refusal_logged(opening: &Opening, status: StatusCode, reason: &'static str) {
    tracing::info!(
        event = "connection.refused",
        outcome = "refused",
        connection_id = opening.id.as_str(),
        via = opening.entry,
        reason,
        status = status.as_u16(),
        duration_ms = elapsed_ms(opening.started),
    );
}

fn upgrade(ws: WebSocketUpgrade, app: App, opening: Opening, progress: Progress) -> Response {
    ws.max_message_size(WS_MESSAGE_BYTES)
        .max_frame_size(WS_MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            let App {
                shared,
                via,
                live,
                shutdown,
            } = app;
            connection::serve(socket, shared, via, shutdown, opening, progress).await;
            drop(live);
        })
}

fn storage_unavailable() -> BackendError {
    BackendError::new(ErrorCode::Unavailable, "pairing storage is unavailable")
}
