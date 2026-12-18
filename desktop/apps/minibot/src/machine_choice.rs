use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use gpui::{App, Context, Entity, EventEmitter, IntoElement, Render, Task, Window, div};
use minicode_app_client::rules::collation::locale_compare;
use minicode_app_client::rules::machine_status::LinkState;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::backend::{BackendStatusTopic, MachineStorage};
use minicode_connection::peers::Peer;
use minicode_minibot_logic::rules::home::{machine_status_label, resolve_machine};

use crate::machine_services::MachineServices;
use crate::settings::dialog;

pub const MACHINE_FILE: &str = "minibot-machine.json";
pub const PICKER_TITLE: &str = "Use this machine";
pub const THIS_MAC: &str = "This Mac";

#[derive(Clone, Debug)]
pub struct MachineChoice {
    path: PathBuf,
}

impl MachineChoice {
    pub fn new(data_root: &Path) -> Self {
        Self {
            path: data_root.join(MACHINE_FILE),
        }
    }

    pub fn read(&self) -> Result<Option<String>, String> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("Cannot read {}: {error}", self.path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("Cannot read {}: {error}", self.path.display())),
        }
    }

    pub fn write(&self, environment_id: Option<&str>) -> Result<(), String> {
        let bytes = serde_json::to_vec(&environment_id).map_err(|error| error.to_string())?;
        let parent = self
            .path
            .parent()
            .ok_or("The machine choice has no parent directory")?;
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let pending = self.path.with_extension("json.pending");
        std::fs::write(&pending, bytes)
            .and_then(|()| std::fs::rename(&pending, &self.path))
            .map_err(|error| format!("Not saved to {}: {error}", self.path.display()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineRow {
    pub id: MachineId,
    pub name: String,
    pub status: LinkState,
}

fn row_order(a: &MachineRow, b: &MachineRow) -> Ordering {
    let local = |row: &MachineRow| row.id != MachineId::local();
    local(a)
        .cmp(&local(b))
        .then_with(|| locale_compare(&a.name, &b.name))
}

pub fn named_rows(machines: &Machines, peers: &[Peer]) -> Vec<MachineRow> {
    let mut rows: Vec<MachineRow> = machines
        .machines()
        .filter_map(|(id, status)| {
            let peer = peers.iter().find(|peer| peer.environment_id == id.0);
            if peer.is_some_and(|peer| !peer.paired()) {
                return None;
            }
            let name = if *id == MachineId::local() {
                THIS_MAC.to_owned()
            } else {
                peer.map_or_else(|| id.0.clone(), |peer| peer.name.clone())
            };
            Some(MachineRow {
                name,
                id: id.clone(),
                status: status.link_state(),
            })
        })
        .collect();
    rows.sort_by(row_order);
    rows
}

pub fn machine_rows(machines: &Entity<Machines>, cx: &App) -> Vec<MachineRow> {
    let peers = cx
        .try_global::<MachineServices>()
        .map(|services| services.peers.read(cx).rows.as_slice())
        .unwrap_or_default();
    named_rows(machines.read(cx), peers)
}

pub fn machine_name(own: Option<&str>, rows: &[MachineRow], id: &MachineId) -> String {
    own.map(str::to_owned)
        .or_else(|| {
            rows.iter()
                .find(|row| row.id == *id)
                .map(|row| row.name.clone())
        })
        .unwrap_or_else(|| id.0.clone())
}

pub fn named_machine(
    machines: &Entity<Machines>,
    id: &MachineId,
    identity: Option<&Entity<MachineIdentity>>,
    cx: &App,
) -> String {
    let own = identity
        .and_then(|identity| identity.read(cx).name.as_deref())
        .filter(|name| !name.is_empty());
    machine_name(own, &machine_rows(machines, cx), id)
}

pub fn chosen_machine(saved: Option<&str>, rows: &[MachineRow]) -> Option<MachineId> {
    let listed: Vec<String> = rows.iter().map(|row| row.id.0.clone()).collect();
    resolve_machine(saved, &listed).map(|id| MachineId(id.to_owned()))
}

pub struct MachineIdentity {
    pub name: Option<String>,
    pub icon: Option<String>,
    pub boot_id: Option<String>,
    pub storage: Option<MachineStorage>,
    _feed: Option<Task<()>>,
}

impl MachineIdentity {
    pub fn connected(machines: &Entity<Machines>, id: &MachineId, cx: &mut Context<Self>) -> Self {
        let feed = machines
            .read(cx)
            .subscribe::<BackendStatusTopic>(id, Default::default())
            .ok()
            .map(|mut subscription| {
                cx.spawn(async move |this, cx| {
                    while let Some(step) = subscription.next().await {
                        let Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) = step
                        else {
                            continue;
                        };
                        let gone = this.update(cx, |this, cx| {
                            let boot_id = Some(data.boot_id);
                            if this.name != data.name
                                || this.icon != data.icon
                                || this.boot_id != boot_id
                                || this.storage != data.storage
                            {
                                this.name = data.name;
                                this.icon = data.icon;
                                this.boot_id = boot_id;
                                this.storage = data.storage;
                                cx.notify();
                            }
                        });
                        if gone.is_err() {
                            break;
                        }
                    }
                })
            });
        Self {
            name: None,
            icon: None,
            boot_id: None,
            storage: None,
            _feed: feed,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picked(pub MachineId);

#[derive(Default)]
pub struct MachinePicker {
    rows: Vec<MachineRow>,
    selected: Option<MachineId>,
    open: bool,
}

impl EventEmitter<Picked> for MachinePicker {}

impl MachinePicker {
    pub fn show(
        &mut self,
        rows: Vec<MachineRow>,
        selected: Option<MachineId>,
        cx: &mut Context<Self>,
    ) {
        self.rows = rows;
        self.selected = selected;
        self.open = true;
        cx.notify();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    pub fn pick(&mut self, id: MachineId, cx: &mut Context<Self>) {
        self.open = false;
        if self.selected.as_ref() != Some(&id) {
            cx.emit(Picked(id));
        }
        cx.notify();
    }
}

impl Render for MachinePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let look = minicode_ui::minibot_tokens(cx).clone();
        let ids: Vec<MachineId> = self.rows.iter().map(|row| row.id.clone()).collect();
        let picks = self
            .rows
            .iter()
            .map(|row| dialog::Pick {
                id: format!("machine-option-{}", row.id.0).into(),
                label: row.name.clone().into(),
                note: Some(machine_status_label(&row.status).into()),
                selected: self.selected.as_ref() == Some(&row.id),
            })
            .collect();
        let picker = cx.entity();
        let card = dialog::choice(
            "machine-picker",
            PICKER_TITLE,
            picks,
            &look,
            std::rc::Rc::new(move |index, _, cx| {
                let id = ids[index].clone();
                picker.update(cx, |this, cx| this.pick(id, cx));
            }),
            cx.listener(|this, _, _, cx| this.cancel(cx)),
        );
        let picker = cx.entity();
        dialog::layer(card, &look, window, cx, move |_, cx| {
            picker.update(cx, |this, cx| this.cancel(cx));
        })
    }
}
