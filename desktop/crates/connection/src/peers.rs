use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{Context, Entity, Task};
use minicode_app_client::rules::pairing_link::parse_pairing_link;
use minicode_peer_store::{
    AppIdentity, DeviceKey, DisconnectCause, NativeHttp, PeerError, PeerStore, PeerSummary, now_ms,
    refuse_reserved, request_pair, request_ticket, socket_url,
};
use minicode_protocol::auth::{AuthDevicesRevoke, DeviceRevokeParams};
use serde::Deserialize;
use serde_json::json;
use tokio::runtime::Handle;

use crate::link::{
    ConnectInfo, ConnectInfoSource, ConnectRefusal, CredentialFuture, DeviceCredential, InfoError,
    InfoFuture, MachineStatus, RefusalReason,
};
use crate::machines::{MachineId, Machines};

pub const REVOKE_DEADLINE: Duration = Duration::from_millis(12_000);

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Peer {
    pub device_id: String,
    pub environment_id: String,
    pub name: String,
    pub base_url: String,
    #[serde(default = "paired")]
    pub state: String,
}

fn paired() -> String {
    "paired".into()
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PeerHistory {
    pub event: String,
    pub actor: Option<String>,
    pub at: i64,
}

type StoredPeer = (Peer, bool, Vec<PeerHistory>);

impl Peer {
    pub fn machine(&self) -> MachineId {
        MachineId(self.environment_id.clone())
    }

    pub fn paired(&self) -> bool {
        self.state == "paired"
    }

    pub fn address(&self) -> &str {
        self.base_url
            .split_once("://")
            .map_or(self.base_url.as_str(), |(_, rest)| rest)
    }

    fn read(summary: &PeerSummary) -> Result<StoredPeer, String> {
        let value =
            serde_json::to_value(summary).map_err(|error| format!("Peer store: {error}"))?;
        let ended_here = value["history"][0]["event"] == "disconnected"
            && value["history"][0]["actor"] == "this";
        let history = serde_json::from_value(value["history"].clone())
            .map_err(|error| format!("Peer history: {error}"))?;
        serde_json::from_value(value)
            .map(|peer| (peer, ended_here, history))
            .map_err(|error| format!("Peer store: {error}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerIdentity {
    pub name: String,
    pub icon: Option<String>,
    pub updated_at: i64,
}

impl PeerIdentity {
    fn app(&self) -> Result<AppIdentity, String> {
        serde_json::from_value(json!({
            "name": self.name,
            "icon": self.icon,
            "updatedAt": self.updated_at,
        }))
        .map_err(|error| format!("Device identity: {error}"))
    }
}

#[derive(Clone)]
pub struct PeerPorts {
    pub store: Arc<PeerStore>,
    pub key: Arc<DeviceKey>,
    pub app: &'static str,
}

fn message(error: PeerError) -> String {
    error.message
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, PeerError> + Send + 'static,
) -> Result<T, PeerError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| PeerError::new("unavailable", format!("Peer store: {error}")))?
}

struct PeerSource {
    store: Arc<PeerStore>,
    device_id: String,
    access_ended: Arc<AtomicBool>,
}

impl ConnectInfoSource for PeerSource {
    fn connect_info(&self) -> InfoFuture {
        let store = self.store.clone();
        let device_id = self.device_id.clone();
        let ended = self.access_ended.clone();
        Box::pin(async move {
            let read = store.clone();
            let ticket = async {
                let (peer, token) = blocking(move || read.credential(&device_id)).await?;
                let ticket = request_ticket(&NativeHttp::new()?, &peer, &token).await;
                blocking(move || {
                    store.validate_credential(&peer, &token)?;
                    ticket
                })
                .await
            };
            match ticket.await {
                Ok(ticket) => Ok(ConnectInfo {
                    url: ticket.url,
                    ticket: ticket.ticket,
                }),
                Err(error) if error.reason == "unpaired" => {
                    ended.store(true, Ordering::SeqCst);
                    Err(InfoError::Refused(ConnectRefusal {
                        reason: RefusalReason::Unpaired,
                        message: error.message,
                    }))
                }
                Err(error) => Err(InfoError::Unavailable(error.message)),
            }
        })
    }

    fn device_credential(&self) -> Option<CredentialFuture> {
        let store = self.store.clone();
        let device_id = self.device_id.clone();
        Some(Box::pin(async move {
            let (peer, token) = blocking(move || store.credential(&device_id))
                .await
                .map_err(|error| InfoError::Unavailable(error.message))?;
            let url = socket_url(&peer).map_err(|error| InfoError::Unavailable(error.message))?;
            Ok(DeviceCredential { url, token })
        }))
    }
}

struct Connected {
    device_id: String,
    access_ended: Arc<AtomicBool>,
}

pub struct Peers {
    pub rows: Vec<Peer>,
    pub error: Option<String>,
    pub problems: Vec<String>,
    pub loaded: bool,
    ports: PeerPorts,
    handle: Handle,
    machines: Entity<Machines>,
    connected: HashMap<MachineId, Connected>,
    ending: HashSet<String>,
    held: HashSet<String>,
    ended_here: HashSet<String>,
    histories: HashMap<MachineId, Vec<PeerHistory>>,
    generation: u64,
}

impl Peers {
    pub fn new(
        ports: PeerPorts,
        machines: Entity<Machines>,
        handle: Handle,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&machines, |this, _, cx| this.watch(cx)).detach();
        let store = ports.store.clone();
        let recovered = handle.spawn_blocking(move || store.recover(now_ms()));
        cx.spawn(async move |this, cx| {
            let _ = recovered.await;
            let _gone = this.update(cx, |this, cx| this.refresh(cx));
        })
        .detach();
        Self {
            rows: Vec::new(),
            error: None,
            problems: Vec::new(),
            loaded: false,
            ports,
            handle,
            machines,
            connected: HashMap::new(),
            ending: HashSet::new(),
            held: HashSet::new(),
            ended_here: HashSet::new(),
            histories: HashMap::new(),
            generation: 0,
        }
    }

    pub fn peer(&self, id: &MachineId) -> Option<&Peer> {
        self.rows.iter().find(|peer| peer.environment_id == id.0)
    }

    pub fn disconnected_here(&self, environment_id: &str) -> bool {
        self.ended_here.contains(environment_id)
    }

    pub fn history(&self, id: &MachineId) -> &[PeerHistory] {
        self.histories
            .get(id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let store = self.ports.store.clone();
        let listed = self.handle.spawn_blocking(move || store.list());
        cx.spawn(async move |this, cx| {
            let listed = listed.await;
            let _gone = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.problems.clear();
                let rows: Result<Vec<_>, String> = match listed {
                    Ok(Ok(rows)) => rows.iter().map(Peer::read).collect(),
                    Ok(Err(error)) => Err(message(error)),
                    Err(error) => Err(format!("Peer store: {error}")),
                };
                match rows {
                    Ok(rows) => {
                        if !this.loaded {
                            this.error = None;
                        }
                        this.loaded = true;
                        let rows = this.without_reserved(rows);
                        this.ended_here = rows
                            .iter()
                            .filter(|(_, ended_here, _)| *ended_here)
                            .map(|(peer, _, _)| peer.environment_id.clone())
                            .collect();
                        this.histories = rows
                            .iter()
                            .map(|(peer, _, history)| (peer.machine(), history.clone()))
                            .collect();
                        this.apply(rows.into_iter().map(|(peer, _, _)| peer).collect(), cx);
                    }
                    Err(error) => {
                        this.error = Some(error);
                        this.loaded = false;
                        this.ended_here.clear();
                        this.histories.clear();
                        this.apply(Vec::new(), cx);
                    }
                }
            });
        })
        .detach();
    }

    fn without_reserved(&mut self, mut rows: Vec<StoredPeer>) -> Vec<StoredPeer> {
        rows.retain(|(peer, _, _)| match refuse_reserved(&peer.environment_id) {
            Ok(()) => true,
            Err(refused) => {
                let problem = format!("{} ({}): {refused}", peer.name, peer.address());
                self.problems.push(problem);
                false
            }
        });
        rows
    }

    fn apply(&mut self, rows: Vec<Peer>, cx: &mut Context<Self>) {
        let keep: HashMap<MachineId, &Peer> = rows
            .iter()
            .filter(|peer| peer.paired() || self.held.contains(&peer.device_id))
            .map(|peer| (peer.machine(), peer))
            .collect();
        let gone: Vec<MachineId> = self
            .connected
            .iter()
            .filter(|(id, connected)| {
                keep.get(*id)
                    .is_none_or(|peer| peer.device_id != connected.device_id)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.connected.remove(&id);
            self.machines
                .update(cx, |machines, cx| machines.disconnect(&id, cx));
        }
        for (id, peer) in keep {
            if self.connected.contains_key(&id) || !peer.paired() {
                continue;
            }
            let access_ended = Arc::new(AtomicBool::new(false));
            let source = PeerSource {
                store: self.ports.store.clone(),
                device_id: peer.device_id.clone(),
                access_ended: access_ended.clone(),
            };
            self.machines.update(cx, |machines, cx| {
                machines.connect(id.clone(), Arc::new(source), cx)
            });
            self.connected.insert(
                id,
                Connected {
                    device_id: peer.device_id.clone(),
                    access_ended,
                },
            );
        }
        self.rows = rows;
        cx.notify();
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let ended: Vec<(String, DisconnectCause)> = self
            .connected
            .iter()
            .filter(|(id, connected)| {
                !self.held.contains(&connected.device_id)
                    && matches!(
                        self.machines.read(cx).status(id),
                        Some(MachineStatus::Failed { reason, .. }) if reason == "unpaired"
                    )
            })
            .map(|(_, connected)| {
                let cause = if connected.access_ended.load(Ordering::SeqCst) {
                    DisconnectCause::AccessEnded
                } else {
                    DisconnectCause::Machine
                };
                (connected.device_id.clone(), cause)
            })
            .collect();
        for (device_id, cause) in ended {
            self.ended(device_id, cause, cx);
        }
    }

    fn ended(&mut self, device_id: String, cause: DisconnectCause, cx: &mut Context<Self>) {
        if !self.ending.insert(device_id.clone()) {
            return;
        }
        let store = self.ports.store.clone();
        let id = device_id.clone();
        let recorded = self
            .handle
            .spawn_blocking(move || store.disconnect(&id, cause, now_ms()));
        cx.spawn(async move |this, cx| {
            let result = recorded.await;
            let _gone = this.update(cx, |this, cx| {
                this.ending.remove(&device_id);
                if let Ok(Err(error)) = result {
                    this.error = Some(message(error));
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    pub fn pair(
        &mut self,
        link: String,
        identity: PeerIdentity,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let parsed = parse_pairing_link(&link).map_err(|error| error.message.to_owned());
        let ports = self.ports.clone();
        let paired = self.handle.spawn(async move {
            let parsed = parsed?;
            let identity = identity.app()?;
            let key = ports.key.clone();
            let device_key = blocking(move || key.get()).await.map_err(message)?;
            let http = NativeHttp::new().map_err(message)?;
            let (summary, token) = request_pair(
                &http,
                parsed.base_url,
                parsed.code,
                identity,
                device_key,
                ports.app,
            )
            .await
            .map_err(message)?;
            let store = ports.store.clone();
            blocking(move || store.paired(summary, token, now_ms()))
                .await
                .map(|_| ())
                .map_err(message)
        });
        cx.spawn(async move |this, cx| {
            let result = paired
                .await
                .unwrap_or_else(|error| Err(format!("Pairing failed: {error}")));
            let _gone = this.update(cx, |this, cx| this.refresh(cx));
            result
        })
    }

    pub fn disconnect(
        &mut self,
        id: &MachineId,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let Some(peer) = self.peer(id).cloned() else {
            return Task::ready(Ok(()));
        };
        self.held.insert(peer.device_id.clone());
        let open = matches!(
            self.machines.read(cx).status(id),
            Some(MachineStatus::Open { .. })
        );
        let store = self.ports.store.clone();
        let device_id = peer.device_id.clone();
        let first = self
            .handle
            .spawn_blocking(move || store.disconnect(&device_id, DisconnectCause::This, now_ms()));
        let machine = id.clone();
        let store = self.ports.store.clone();
        let handle = self.handle.clone();
        cx.spawn(async move |this, cx| {
            let first = first.await.map_err(|error| error.to_string())?;
            let outcome = match first {
                Err(error) => Err(message(error)),
                Ok(_) => {
                    if open {
                        let revoke = this.update(cx, |this, cx| {
                            this.machines.read(cx).request::<AuthDevicesRevoke>(
                                &machine,
                                DeviceRevokeParams {
                                    device_id: peer.device_id.clone(),
                                },
                                cx,
                            )
                        });
                        if let Ok(revoke) = revoke {
                            let deadline = cx.background_executor().timer(REVOKE_DEADLINE);
                            let _ =
                                futures::future::select(Box::pin(revoke), Box::pin(deadline)).await;
                        }
                    }
                    let device_id = peer.device_id.clone();
                    handle
                        .spawn_blocking(move || {
                            store.disconnect(&device_id, DisconnectCause::This, now_ms())
                        })
                        .await
                        .map_err(|error| error.to_string())?
                        .map(|_| ())
                        .map_err(message)
                }
            };
            let _gone = this.update(cx, |this, cx| {
                this.held.remove(&peer.device_id);
                this.refresh(cx);
            });
            outcome
        })
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;

    #[test]
    fn only_this_desktops_disconnect_changes_pair_again_to_connect() {
        for (event, actor, expected) in [
            ("disconnected", Some("this"), true),
            ("disconnected", Some("machine"), false),
            ("accessEnded", None, false),
            ("paired", None, false),
        ] {
            let summary = serde_json::from_value(json!({
                "deviceId":"device", "environmentId":"machine", "name":"Synthetic",
                "baseUrl":"https://synthetic.invalid", "state":"disconnected",
                "history":[{"event":event,"actor":actor,"at":1}]
            }))
            .expect("synthetic peer history");
            let (_, ended_here, history) = Peer::read(&summary).expect("peer read");
            assert_eq!(ended_here, expected, "{event} {actor:?}");
            assert_eq!(
                history[0],
                PeerHistory {
                    event: event.into(),
                    actor: actor.map(str::to_owned),
                    at: 1
                }
            );
        }
    }
}
