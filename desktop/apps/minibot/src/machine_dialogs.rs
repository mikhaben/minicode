use std::time::{Duration, Instant};

use gpui::Focusable;
use gpui::{
    AnyElement, AppContext, ClipboardItem, Context, Div, Entity, IntoElement, KeyDownEvent, Role,
    Task, Window, div, prelude::*, px,
};
use minicode_app_client::rules::machines::{
    MachineIdentityChange, default_device_icon, is_machine_icon, machine_identity_params,
};
use minicode_app_client::rules::pairing_link::parse_pairing_link;
use minicode_app_client::rules::pairing_qr::{PAIRING_CODE_LIFETIME_MS, minted_at};
use minicode_connection::identity::{identity_pushes, push_device_identity};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::auth::{
    AuthDevicesUpdate, AuthPairingCreate, DeviceIdentity, DeviceUpdateParams, DeviceView,
    PairingCreateParams, PairingCreated,
};
use minicode_connection::minicode_protocol::backend::BackendIdentitySet;
use minicode_minibot_logic::rules::machine_glyphs::{MACHINE_ICON_GLYPHS, machine_icon_id};
use minicode_minibot_logic::rules::machines::MachineControl;
use minicode_theme::MiniTokens;
use minicode_ui::LucideIcon;
use minicode_ui::a11y::Named;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::focus::{ButtonFocus, TracksButton};
use minicode_ui::qr::{QrCode, QrLook};

use crate::machine_services::MachineServices;
use crate::machines::{MachineCall, MachineTile, MachinesPage, glyph, icon_action};
use crate::routines::COPIED;
use crate::settings::dialog;
use crate::this_app::{ThisApp, peer_identity};
use minicode_ui::type_scale::{PX_12, TypeScaled};

mod cards;
use cards::*;

const TICK: Duration = Duration::from_secs(1);

pub(crate) enum MachineDialog {
    Confirm(ConfirmDialog),
    Identity(IdentityDialog),
    PairMachine(PairMachineDialog),
    PairDevice(PairDeviceDialog),
}

pub(crate) struct ConfirmDialog {
    pub title: String,
    pub body: String,
    pub label: &'static str,
    pub danger: bool,
    pub then: Confirmed,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Confirmed {
    Local {
        control: MachineControl,
        force: bool,
    },
    Disconnect(MachineId),
    Revoke {
        machine: MachineId,
        device_id: String,
    },
}

#[derive(Clone)]
pub(crate) enum IdentityTarget {
    App,
    Machine(MachineId),
    Device {
        machine: MachineId,
        device_id: String,
    },
}

pub(crate) struct IdentityDialog {
    title: &'static str,
    target: IdentityTarget,
    name: Entity<Field>,
    saved_name: String,
    icon: String,
    saved_icon: String,
    name_required: bool,
    busy: bool,
    error: Option<String>,
    icon_focus: Vec<ButtonFocus>,
}

pub(crate) struct PairMachineDialog {
    title: String,
    link: Entity<Field>,
    busy: bool,
    error: Option<String>,
}

pub(crate) struct PairDeviceDialog {
    machine: MachineId,
    machine_name: String,
    local: bool,
    tailscale: bool,
    base: Entity<Field>,
    pairing: Option<PairingCreated>,
    arrived: Option<Instant>,
    busy: bool,
    error: Option<String>,
    copied: bool,
    ticker: Option<Task<()>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairCountdown {
    pub left_ms: i64,
    pub expired: bool,
}

impl PairDeviceDialog {
    fn left_ms(&self, now: Instant) -> Option<i64> {
        self.pairing.as_ref()?;
        Some(
            PAIRING_CODE_LIFETIME_MS
                - now.saturating_duration_since(self.arrived?).as_millis() as i64,
        )
    }
}

fn countdown_text(left_ms: i64) -> String {
    let seconds = (left_ms.max(0) + 999) / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn field(
    label: &str,
    placeholder: &str,
    text: &str,
    cx: &mut Context<MachinesPage>,
) -> Entity<Field> {
    let (label, placeholder, text) = (label.to_owned(), placeholder.to_owned(), text.to_owned());
    let field = cx.new(|cx| {
        let mut field = Field::new(FieldKind::SingleLine, cx);
        field.set_label(label);
        field.set_placeholder(placeholder, cx);
        field.set_text(text, cx);
        field
    });
    cx.subscribe(&field, |page, _, event: &FieldEvent, cx| {
        if matches!(event, FieldEvent::Submit) {
            page.submit(cx);
        }
    })
    .detach();
    field
}

fn icon_stops(cx: &mut gpui::App) -> Vec<ButtonFocus> {
    MACHINE_ICON_GLYPHS
        .iter()
        .map(|_| ButtonFocus::new(cx))
        .collect()
}

fn icon_step(key: &str) -> Option<isize> {
    match key {
        "right" | "down" => Some(1),
        "left" | "up" => Some(-1),
        _ => None,
    }
}

impl MachinesPage {
    fn focus_name(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(MachineDialog::Identity(dialog)) = &self.dialog {
            window.focus(&dialog.name.focus_handle(cx), cx);
        }
    }

    fn step_icon(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(MachineDialog::Identity(dialog)) = &mut self.dialog else {
            return;
        };
        if dialog.busy {
            return;
        }
        let count = MACHINE_ICON_GLYPHS.len() as isize;
        let focused = dialog
            .icon_focus
            .iter()
            .position(|focus| focus.is_focused(window));
        let at = focused
            .or_else(|| {
                MACHINE_ICON_GLYPHS
                    .iter()
                    .position(|(id, _, _)| *id == dialog.icon)
            })
            .map_or(-1, |at| at as isize);
        let next = (at + step).rem_euclid(count) as usize;
        dialog.icon = MACHINE_ICON_GLYPHS[next].0.to_owned();
        dialog.icon_focus[next].focus(window, cx);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        match &self.dialog {
            Some(MachineDialog::PairMachine(dialog)) => {
                let text = dialog.link.read(cx).text().trim().to_owned();
                if !text.is_empty() && !dialog.busy {
                    self.pair_machine(text, cx);
                }
            }
            Some(MachineDialog::Identity(_)) => self.save_identity(cx),
            Some(MachineDialog::PairDevice(dialog)) => {
                let ready = dialog.tailscale || !dialog.base.read(cx).text().trim().is_empty();
                if dialog.local && ready && !dialog.busy && dialog.pairing.is_none() {
                    self.create_code(cx);
                }
            }
            Some(MachineDialog::Confirm(_)) | None => {}
        }
    }

    pub fn pair_countdown(&self, cx: &gpui::App) -> Option<PairCountdown> {
        let Some(MachineDialog::PairDevice(dialog)) = &self.dialog else {
            return None;
        };
        let left_ms = dialog.left_ms(cx.background_executor().now())?;
        Some(PairCountdown {
            left_ms,
            expired: left_ms <= 0,
        })
    }

    pub fn pairing_created(
        &mut self,
        result: Result<PairingCreated, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(MachineDialog::PairDevice(dialog)) = &mut self.dialog else {
            return;
        };
        dialog.busy = false;
        match result {
            Ok(pairing) => {
                dialog.pairing = Some(pairing);
                dialog.arrived = Some(cx.background_executor().now());
                dialog.error = None;
                dialog.copied = false;
                dialog.ticker = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(TICK).await;
                        let ticking = this.update(cx, |this, cx| {
                            cx.notify();
                            this.pair_countdown(cx)
                                .is_some_and(|countdown| !countdown.expired)
                        });
                        if !matches!(ticking, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
            Err(error) => dialog.error = Some(error),
        }
        cx.notify();
    }

    pub fn dialog_open(&self) -> bool {
        self.dialog.is_some()
    }

    pub(crate) fn open_pair_machine(
        &mut self,
        title: &str,
        initial: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialog = Some(MachineDialog::PairMachine(PairMachineDialog {
            title: title.to_owned(),
            link: field("Pairing link", "Paste a pairing link", initial, cx),
            busy: false,
            error: None,
        }));
        cx.notify();
    }

    pub(crate) fn open_pair_device(
        &mut self,
        tile: &MachineTile,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialog = Some(MachineDialog::PairDevice(PairDeviceDialog {
            arrived: None,
            machine: tile.id.clone(),
            machine_name: self.title(tile),
            local: tile.local,
            tailscale: true,
            base: field("HTTPS address", "https://mini.example.dev", "", cx),
            pairing: None,
            busy: false,
            error: None,
            copied: false,
            ticker: None,
        }));
        if !tile.local {
            self.create_code(cx);
        }
        cx.notify();
    }

    pub(crate) fn edit_machine(
        &mut self,
        tile: &MachineTile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = self.panel(&tile.id);
        let name = panel
            .and_then(|panel| {
                panel
                    .backend
                    .as_ref()
                    .and_then(|backend| backend.name.clone())
                    .or_else(|| panel.description.as_ref()?.name.clone())
            })
            .unwrap_or_default();
        let icon = panel
            .and_then(|panel| {
                panel
                    .backend
                    .as_ref()
                    .and_then(|backend| backend.icon.clone())
                    .or_else(|| panel.description.as_ref()?.icon.clone())
            })
            .map(|icon| machine_icon_id(Some(&icon)).to_owned())
            .unwrap_or_default();
        let placeholder = panel
            .and_then(|panel| panel.description.as_ref())
            .map_or_else(
                || tile.name.clone(),
                |description| description.host_name.clone(),
            );
        self.dialog = Some(MachineDialog::Identity(IdentityDialog {
            title: "Edit machine",
            target: IdentityTarget::Machine(tile.id.clone()),
            name: field("Name", &placeholder, &name, cx),
            saved_name: name,
            icon: icon.clone(),
            saved_icon: icon,
            name_required: false,
            busy: false,
            error: None,
            icon_focus: icon_stops(cx),
        }));
        self.focus_name(window, cx);
        cx.notify();
    }

    pub(crate) fn edit_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(identity) = cx.try_global::<ThisApp>().map(|app| app.identity().clone()) else {
            return;
        };
        let icon = identity
            .icon
            .clone()
            .filter(|icon| is_machine_icon(Some(icon)))
            .unwrap_or_default();
        self.dialog = Some(MachineDialog::Identity(IdentityDialog {
            title: "Edit this app",
            target: IdentityTarget::App,
            name: field("Name", "App name", &identity.name, cx),
            saved_name: identity.name.clone(),
            icon: icon.clone(),
            saved_icon: icon,
            name_required: true,
            busy: false,
            error: None,
            icon_focus: icon_stops(cx),
        }));
        self.focus_name(window, cx);
        cx.notify();
    }

    fn save_app(&mut self, change: MachineIdentityChange, cx: &mut Context<Self>) {
        let now = (self.clock)();
        let saved = if cx.has_global::<ThisApp>() {
            cx.update_global::<ThisApp, _>(|app, _| app.save(&change, now))
        } else {
            Err("This app's identity isn't loaded".to_owned())
        };
        match saved {
            Ok(identity) => {
                self.dialog = None;
                self.identity_changed(&identity, cx);
                self.push_app(identity, cx);
            }
            Err(error) => {
                if let Some(MachineDialog::Identity(dialog)) = &mut self.dialog {
                    dialog.error = Some(error);
                }
            }
        }
        cx.notify();
    }

    fn push_app(&mut self, identity: DeviceIdentity, cx: &mut Context<Self>) {
        self.app_failures.clear();
        let Some(sink) = &self.sink else {
            return;
        };
        let Some(services) = &sink.services else {
            return;
        };
        let pushes = identity_pushes(&services.peers.read(cx).rows, sink.machines.read(cx));
        let task = push_device_identity(&sink.machines, pushes, &identity, cx);
        cx.spawn(async move |this, cx| {
            let failures = task.await;
            let _gone = this.update(cx, |this, cx| {
                this.app_failures = failures;
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn identity_changed(&mut self, identity: &DeviceIdentity, cx: &mut Context<Self>) {
        let peer = peer_identity(identity);
        if cx.has_global::<MachineServices>() {
            let shared = peer.clone();
            cx.update_global::<MachineServices, _>(|services, _| services.identity = shared);
        }
        if let Some(services) = self.sink.as_mut().and_then(|sink| sink.services.as_mut()) {
            services.identity = peer;
        }
    }

    pub(crate) fn edit_device(
        &mut self,
        machine: &MachineId,
        device: &DeviceView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let icon = device
            .icon
            .clone()
            .filter(|icon| is_machine_icon(Some(icon)))
            .or_else(|| default_device_icon(device.kind).map(str::to_owned))
            .unwrap_or_default();
        self.dialog = Some(MachineDialog::Identity(IdentityDialog {
            title: "Edit device",
            target: IdentityTarget::Device {
                machine: machine.clone(),
                device_id: device.device_id.clone(),
            },
            name: field("Name", "Device name", &device.name, cx),
            saved_name: device.name.clone(),
            icon: icon.clone(),
            saved_icon: icon,
            name_required: true,
            busy: false,
            error: None,
            icon_focus: icon_stops(cx),
        }));
        self.focus_name(window, cx);
        cx.notify();
    }

    fn create_code(&mut self, cx: &mut Context<Self>) {
        let remote_base = match &self.dialog {
            Some(MachineDialog::PairDevice(dialog)) => self.services().and_then(|services| {
                services
                    .peers
                    .read(cx)
                    .peer(&dialog.machine)
                    .map(|peer| peer.base_url.clone())
            }),
            _ => None,
        };
        let Some(MachineDialog::PairDevice(dialog)) = &mut self.dialog else {
            return;
        };
        if dialog.busy {
            return;
        }
        let params = if !dialog.local {
            PairingCreateParams {
                base: remote_base,
                tailscale: None,
            }
        } else if dialog.tailscale {
            PairingCreateParams {
                base: None,
                tailscale: Some(true),
            }
        } else {
            PairingCreateParams {
                base: Some(dialog.base.read(cx).text().trim().to_owned()),
                tailscale: None,
            }
        };
        dialog.busy = true;
        dialog.error = None;
        dialog.pairing = None;
        dialog.ticker = None;
        let machine = dialog.machine.clone();
        let Some(sink) = &self.sink else {
            cx.notify();
            return;
        };
        let task = sink
            .machines
            .read(cx)
            .request::<AuthPairingCreate>(&machine, params, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|error| error.to_string());
            let _gone = this.update(cx, |this, cx| this.pairing_created(result, cx));
        })
        .detach();
        cx.notify();
    }

    fn save_identity(&mut self, cx: &mut Context<Self>) {
        let Some(MachineDialog::Identity(dialog)) = &mut self.dialog else {
            return;
        };
        let name = dialog.name.read(cx).text().trim().to_owned();
        if dialog.busy || dialog.name_required && name.is_empty() {
            return;
        }
        let change = MachineIdentityChange {
            name: (name != dialog.saved_name.trim()).then_some(name),
            icon: (dialog.icon != dialog.saved_icon).then(|| dialog.icon.clone()),
        };
        if change.name.is_none() && change.icon.is_none() {
            self.dialog = None;
            cx.notify();
            return;
        }
        if matches!(dialog.target, IdentityTarget::App) {
            self.save_app(change, cx);
            return;
        }
        let Some(sink) = &self.sink else {
            return;
        };
        dialog.busy = true;
        dialog.error = None;
        let machines = sink.machines.read(cx);
        let task: Task<Result<(), String>> = match dialog.target.clone() {
            IdentityTarget::Machine(machine) => {
                let request = machines.request::<BackendIdentitySet>(
                    &machine,
                    machine_identity_params(&change),
                    cx,
                );
                cx.background_spawn(async move {
                    request.await.map(|_| ()).map_err(|error| error.to_string())
                })
            }
            IdentityTarget::App => return,
            IdentityTarget::Device { machine, device_id } => {
                let request = machines.request::<AuthDevicesUpdate>(
                    &machine,
                    DeviceUpdateParams {
                        device_id,
                        name: change.name,
                        icon: change.icon,
                    },
                    cx,
                );
                cx.background_spawn(async move {
                    request.await.map(|_| ()).map_err(|error| error.to_string())
                })
            }
        };
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _gone = this.update(cx, |this, cx| {
                if let Some(MachineDialog::Identity(dialog)) = &mut this.dialog {
                    match result {
                        Ok(()) => this.dialog = None,
                        Err(error) => {
                            dialog.busy = false;
                            dialog.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn pair_device_busy(&self) -> Option<bool> {
        let Some(MachineDialog::PairDevice(dialog)) = &self.dialog else {
            return None;
        };
        Some(dialog.busy)
    }

    pub fn pair_machine_form(&self, cx: &gpui::App) -> Option<(String, String)> {
        let Some(MachineDialog::PairMachine(dialog)) = &self.dialog else {
            return None;
        };
        Some((dialog.title.clone(), dialog.link.read(cx).text().to_owned()))
    }

    pub fn pair_target(&self, cx: &gpui::App) -> Option<String> {
        let Some(MachineDialog::PairMachine(dialog)) = &self.dialog else {
            return None;
        };
        parse_pairing_link(dialog.link.read(cx).text())
            .ok()
            .map(|parsed| parsed.base_url)
    }

    fn pair_machine(&mut self, link: String, cx: &mut Context<Self>) {
        let Some(MachineDialog::PairMachine(dialog)) = &mut self.dialog else {
            return;
        };
        if dialog.busy {
            return;
        }
        let Some(services) = self.services().cloned() else {
            self.dispatch(MachineCall::Pair(link), cx);
            self.close_dialog(cx);
            return;
        };
        if let Some(MachineDialog::PairMachine(dialog)) = &mut self.dialog {
            dialog.busy = true;
            dialog.error = None;
        }
        cx.emit(MachineCall::Pair(link.clone()));
        let task = services.peers.update(cx, |peers, cx| {
            peers.pair(link, services.identity.clone(), cx)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _gone = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.dialog = None,
                    Err(error) => {
                        if let Some(MachineDialog::PairMachine(dialog)) = &mut this.dialog {
                            dialog.busy = false;
                            dialog.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        cx.notify();
    }

    pub(crate) fn dialog_view(
        &mut self,
        look: &MiniTokens,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let card = match self.dialog.as_ref()? {
            MachineDialog::Confirm(confirm) => confirm_card(confirm, look, cx),
            MachineDialog::Identity(dialog) => identity_card(dialog, look, cx),
            MachineDialog::PairMachine(dialog) => pair_machine_card(dialog, look, cx),
            MachineDialog::PairDevice(dialog) => {
                let devices = self
                    .panel(&dialog.machine)
                    .and_then(|panel| panel.devices.clone())
                    .unwrap_or_default();
                pair_device_card(dialog, &devices, look, cx)
            }
        };
        let page = cx.entity();
        Some(dialog::layer(card, look, window, cx, move |_, cx| {
            page.update(cx, |page, cx| {
                page.dismiss_dialog(cx);
            })
        }))
    }
}
