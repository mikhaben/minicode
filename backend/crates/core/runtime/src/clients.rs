use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::{broadcast, watch};

use super::context::ClientInfo;
use minicode_kernel::ClientId;
use minicode_protocol::{ClientKind, EDITOR_PREFLIGHT_FEATURE, SSH_PROMPT_FEATURE};

const ATTACH_CAPACITY: usize = 1024;

#[derive(Debug, Clone)]
pub struct Clients {
    attached: Arc<Mutex<Attached>>,
    attach: broadcast::Sender<ClientInfo>,
    detach: broadcast::Sender<ClientId>,
    membership: Arc<watch::Sender<()>>,
}

#[derive(Debug, Default)]
struct Attached {
    entries: Vec<Attachment>,
    last: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Attachment {
    pub incarnation: u64,
    pub info: ClientInfo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EditorOwners {
    pub desktops: Vec<Attachment>,
    pub bridge: Option<Attachment>,
}

impl EditorOwners {
    pub(crate) fn asked(&self) -> Vec<&Attachment> {
        if self.desktops.is_empty() {
            self.bridge.iter().collect()
        } else {
            self.desktops.iter().collect()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("client {0} is already attached")]
pub struct AlreadyAttached(pub ClientId);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Added {
    pub incarnation: u64,
    pub evicted: Option<u64>,
}

impl Clients {
    pub fn new() -> Clients {
        Clients {
            attached: Arc::new(Mutex::new(Attached::default())),
            attach: broadcast::channel(ATTACH_CAPACITY).0,
            detach: broadcast::channel(ATTACH_CAPACITY).0,
            membership: Arc::new(watch::Sender::new(())),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Attached> {
        self.attached.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn attached(&self, kind: Option<ClientKind>) -> Vec<ClientInfo> {
        self.lock()
            .entries
            .iter()
            .map(|entry| &entry.info)
            .filter(|info| kind.is_none_or(|kind| info.kind == kind))
            .cloned()
            .collect()
    }

    pub(crate) fn editor_owners(&self) -> EditorOwners {
        let attached = self.lock();
        let owners = || {
            attached
                .entries
                .iter()
                .filter(|entry| entry.info.has_feature(EDITOR_PREFLIGHT_FEATURE))
        };
        EditorOwners {
            desktops: owners()
                .filter(|entry| entry.info.kind != ClientKind::Bridge)
                .cloned()
                .collect(),
            bridge: owners()
                .find(|entry| entry.info.kind == ClientKind::Bridge)
                .cloned(),
        }
    }

    pub(crate) fn snapshot(&self) -> Vec<Attachment> {
        self.lock().entries.clone()
    }

    pub fn attached_as(&self, id: &ClientId, incarnation: u64) -> bool {
        self.lock()
            .entries
            .iter()
            .any(|entry| entry.incarnation == incarnation && entry.info.id == *id)
    }

    pub fn membership(&self) -> watch::Receiver<()> {
        self.membership.subscribe()
    }

    pub fn focus(&self, id: &ClientId, window: String, now: i64) {
        let mut attached = self.lock();
        if let Some(info) = attached
            .entries
            .iter_mut()
            .map(|entry| &mut entry.info)
            .find(|info| info.id == *id && info.kind.is_interactive())
        {
            info.window = Some(window);
            info.focused_at = Some(now);
        }
    }

    pub fn on_attach(&self) -> broadcast::Receiver<ClientInfo> {
        self.attach.subscribe()
    }

    pub fn on_detach(&self) -> broadcast::Receiver<ClientId> {
        self.detach.subscribe()
    }

    pub fn add(&self, info: ClientInfo) -> Result<Added, AlreadyAttached> {
        let added = {
            let mut attached = self.lock();
            let previous = attached
                .entries
                .iter()
                .position(|other| other.info.id == info.id);
            let evicted = if let Some(at) = previous {
                let other = &attached.entries[at].info;
                let same = match (&info.device, &other.device) {
                    (Some(device), Some(other)) => device == other,
                    (None, None) => info.via == other.via,
                    _ => false,
                };
                if !same {
                    return Err(AlreadyAttached(info.id));
                }
                Some(attached.entries.remove(at).incarnation)
            } else {
                None
            };
            attached.last += 1;
            let incarnation = attached.last;
            attached.entries.push(Attachment {
                incarnation,
                info: info.clone(),
            });
            Added {
                incarnation,
                evicted,
            }
        };
        Ok(added)
    }

    pub fn notify_added(&self, info: &ClientInfo) {
        self.membership.send_replace(());
        let _ = self.attach.send(info.clone());
    }

    pub fn remove(&self, id: &ClientId, incarnation: u64) -> Option<ClientInfo> {
        let removed = {
            let mut attached = self.lock();
            let at = attached
                .entries
                .iter()
                .position(|entry| entry.info.id == *id && entry.incarnation == incarnation)?;
            attached.entries.remove(at).info
        };
        self.membership.send_replace(());
        let _ = self.detach.send(removed.id.clone());
        Some(removed)
    }
}

pub(crate) fn focused_desktop(entries: &[Attachment]) -> Option<&Attachment> {
    entries
        .iter()
        .filter(|entry| entry.info.has_feature(SSH_PROMPT_FEATURE))
        .filter_map(|entry| entry.info.focused_at.map(|at| (at, entry)))
        .max_by_key(|(at, _)| *at)
        .map(|(_, entry)| entry)
}

impl Default for Clients {
    fn default() -> Clients {
        Clients::new()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::context::Via;
    use minicode_protocol::AppId;

    pub(crate) fn duties(kind: ClientKind) -> Vec<String> {
        let duties: &[&str] = match kind {
            ClientKind::Desktop | ClientKind::Web => {
                &[EDITOR_PREFLIGHT_FEATURE, SSH_PROMPT_FEATURE]
            }
            ClientKind::Bridge => &[EDITOR_PREFLIGHT_FEATURE],
            _ => &[],
        };
        duties.iter().map(|duty| (*duty).to_owned()).collect()
    }

    fn info(id: &str, kind: ClientKind) -> ClientInfo {
        ClientInfo {
            id: ClientId(id.to_owned()),
            kind,
            name: id.to_owned(),
            app: kind.states_app().then_some(AppId::MINICODE),
            features: duties(kind),
            connected_at: 1,
            focused_at: None,
            window: None,
            via: Via::Socket,
            device: None,
        }
    }

    #[test]
    fn one_entry_per_id_and_only_desktops_take_focus() {
        let clients = Clients::new();
        let desktop = clients
            .add(info("desktop", ClientKind::Desktop))
            .unwrap()
            .incarnation;
        clients.add(info("cli", ClientKind::Cli)).unwrap();
        assert_eq!(
            clients.add(ClientInfo {
                via: Via::Webview,
                ..info("desktop", ClientKind::Desktop)
            }),
            Err(AlreadyAttached(ClientId("desktop".to_owned())))
        );

        clients.focus(&ClientId("cli".to_owned()), "w".to_owned(), 5);
        assert_eq!(focused_desktop(&clients.snapshot()), None);
        clients.focus(&ClientId("desktop".to_owned()), "main".to_owned(), 7);
        let snapshot = clients.snapshot();
        let focused = &focused_desktop(&snapshot).unwrap().info;
        assert_eq!(
            (focused.id.0.as_str(), focused.window.as_deref()),
            ("desktop", Some("main"))
        );
        assert_eq!(clients.attached(Some(ClientKind::Desktop)).len(), 1);

        assert!(
            clients
                .remove(&ClientId("desktop".to_owned()), desktop)
                .is_some()
        );
        assert!(
            clients
                .remove(&ClientId("desktop".to_owned()), desktop)
                .is_none()
        );
        assert!(
            clients
                .remove(&ClientId("absent".to_owned()), desktop)
                .is_none()
        );
        assert_eq!(clients.attached(None).len(), 1);
    }

    #[test]
    fn a_reconnect_under_the_same_id_is_another_incarnation() {
        let clients = Clients::new();
        clients.add(info("bridge", ClientKind::Bridge)).unwrap();
        let headless = clients.editor_owners();
        assert!(headless.desktops.is_empty());
        let asked: Vec<&str> = headless
            .asked()
            .iter()
            .map(|owner| owner.info.id.0.as_str())
            .collect();
        assert_eq!(asked, ["bridge"]);

        let desktop = clients
            .add(info("desktop", ClientKind::Desktop))
            .unwrap()
            .incarnation;
        let before = clients.editor_owners();
        assert_eq!(before.asked().len(), 1);
        assert_eq!(before.asked()[0].info.id.0, "desktop");
        clients.remove(&ClientId("desktop".to_owned()), desktop);
        clients.add(info("desktop", ClientKind::Desktop)).unwrap();
        let after = clients.editor_owners();
        assert_eq!(after.desktops[0].info, before.desktops[0].info);
        assert_ne!(after, before);
    }

    #[test]
    fn duties_route_editor_checks_and_prompts_not_kinds() {
        let clients = Clients::new();
        let bare = ClientInfo {
            features: Vec::new(),
            ..info("bare-desktop", ClientKind::Desktop)
        };
        clients.add(bare).unwrap();
        clients
            .add(ClientInfo {
                features: Vec::new(),
                ..info("bare-bridge", ClientKind::Bridge)
            })
            .unwrap();
        assert!(clients.editor_owners().asked().is_empty());
        clients.focus(&ClientId("bare-desktop".to_owned()), "main".to_owned(), 5);
        assert_eq!(focused_desktop(&clients.snapshot()), None);

        let phone = ClientInfo {
            features: vec![SSH_PROMPT_FEATURE.to_owned()],
            focused_at: Some(9),
            ..info("phone", ClientKind::Mobile)
        };
        clients.add(phone).unwrap();
        let snapshot = clients.snapshot();
        assert_eq!(focused_desktop(&snapshot).unwrap().info.id.0, "phone");
        assert!(clients.editor_owners().asked().is_empty());

        clients.add(info("editor", ClientKind::Desktop)).unwrap();
        let owners = clients.editor_owners();
        let asked: Vec<&str> = owners
            .asked()
            .iter()
            .map(|owner| owner.info.id.0.as_str())
            .collect();
        assert_eq!(asked, ["editor"]);
    }

    #[test]
    fn evicted_teardown_keeps_replacement_attached() {
        let clients = Clients::new();
        let info = info("c1", ClientKind::Web);
        let old = clients.add(info.clone()).unwrap();
        let mut detach = clients.on_detach();
        let new = clients.add(info.clone()).unwrap();
        assert_eq!(new.evicted, Some(old.incarnation));
        assert!(clients.remove(&info.id, old.incarnation).is_none());
        assert!(clients.attached_as(&info.id, new.incarnation));
        assert_eq!(clients.attached(None), [info]);
        assert!(matches!(
            detach.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }
}
