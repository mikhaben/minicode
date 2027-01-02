use gpui::{Context, Div, Stateful, div, prelude::*, px};
use minicode_app_client::rules::backend_labels::{
    device_build_label, device_kind_label, device_update_note,
};
use minicode_app_client::rules::time::format_day_time;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::auth::{
    AuthDevicesRevoke, DeviceRevokeParams, DeviceView,
};
use minicode_minibot_logic::rules::machine_glyphs::device_glyph;
use minicode_minibot_logic::rules::machines::{can_rename_device, device_groups};
use minicode_theme::MiniTokens;

use crate::machine_dialogs::{ConfirmDialog, Confirmed, MachineDialog};
use crate::machines::{MachineTile, MachinesPage, bar_button, glyph, machine_bar, round_action};
use crate::routines::CLOCK;
use crate::settings::cells::{cell, cell_text, cells};
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};

const ICON: f32 = 19.;
const TILE: f32 = 40.;

impl MachinesPage {
    pub(crate) fn devices(
        &self,
        tile: &MachineTile,
        title: &str,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Div {
        let panel = self.panel(&tile.id);
        let busy = panel.is_some_and(|panel| panel.busy);
        let pair_target = tile.clone();
        let bar = machine_bar(
            div()
                .text_step(PX_13)
                .font_weight(gpui::FontWeight(560.))
                .text_color(look.ink)
                .child(format!("Paired with {title}")),
            bar_button("pair-device", "Pair device", "plus", false, look).on_click(cx.listener(
                move |this, _, window, cx| this.open_pair_device(&pair_target, window, cx),
            )),
            look,
        );
        let body = match panel.and_then(|panel| panel.devices.as_ref()) {
            None => div().text_color(look.ink3).child("Loading devices…"),
            Some(devices) if devices.is_empty() => {
                div().text_color(look.ink3).child("No paired devices.")
            }
            Some(devices) => {
                let mut groups = div().flex().flex_col().gap_5();
                for group in device_groups(devices) {
                    let rows = group
                        .devices
                        .iter()
                        .map(|device| self.device(tile, title, device, busy, look, cx))
                        .collect::<Vec<_>>();
                    groups = groups.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .id(gpui::SharedString::from(format!(
                                        "device-group-{}",
                                        group.app
                                    )))
                                    .debug_selector({
                                        let app = group.app.clone();
                                        move || format!("device-group-{app}")
                                    })
                                    .flex()
                                    .gap_2()
                                    .text_step(PX_13)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(look.ink3)
                                    .child(group.label)
                                    .child(group.devices.len().to_string()),
                            )
                            .child(cells(rows, look)),
                    );
                }
                groups
            }
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .pt_6()
            .child(bar)
            .children(self.local_connections(tile, look, cx))
            .child(body)
    }

    fn device(
        &self,
        tile: &MachineTile,
        title: &str,
        device: &DeviceView,
        busy: bool,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let seen = if device.online {
            "Online".to_owned()
        } else if device.last_seen_at > 0 {
            format!(
                "Last seen {}",
                format_day_time(
                    device.last_seen_at,
                    self.now(),
                    CLOCK,
                    &self.tz,
                    self.text.as_ref()
                )
            )
        } else {
            "Offline".to_owned()
        };
        let line = [
            Some(device_kind_label(device.kind).to_owned()),
            Some(seen),
            device_build_label(device),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let own = tile.own.as_deref() == Some(device.device_id.as_str());
        let edit = can_rename_device(tile.local, tile.own.as_deref(), device).then(|| {
            let target = tile.id.clone();
            let device = device.clone();
            round_action(
                format!("edit-device-{}", device.device_id),
                format!("Edit {}", device.name),
                "pencil",
                false,
                look,
            )
            .when(!busy, |button| {
                button.on_click(cx.listener(move |this, _, window, cx| {
                    if own {
                        this.edit_app(window, cx);
                    } else {
                        this.edit_device(&target, &device, window, cx);
                    }
                }))
            })
        });
        let revoke = {
            let machine = tile.id.clone();
            let name = device.name.clone();
            let device_id = device.device_id.clone();
            let title = title.to_owned();
            let action = if own { "Unpair" } else { "Revoke" };
            round_action(
                format!("revoke-device-{}", device.device_id),
                format!("{action} {name}"),
                "unplug",
                true,
                look,
            )
            .when(!busy, |button| {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    this.dialog = Some(MachineDialog::Confirm(ConfirmDialog {
                        title: format!("{action} {name}?"),
                        body: format!(
                            "It disconnects from {title} and needs a new code to pair again."
                        ),
                        label: action,
                        danger: true,
                        then: Confirmed::Revoke {
                            machine: machine.clone(),
                            device_id: device_id.clone(),
                        },
                    }));
                    cx.notify();
                }))
            })
        };
        let id = device.device_id.clone();
        let name = div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(device.name.clone())
            .when(own, |name| {
                name.child(
                    div()
                        .debug_selector(|| "this-app".into())
                        .text_step(PX_13)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(look.ink3)
                        .child("This app"),
                )
            });
        cell(gpui::SharedString::from(format!("device-{id}")), look)
            .debug_selector(move || format!("device-{id}"))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(TILE))
                    .rounded(look.r_sm)
                    .bg(look.sunk)
                    .child(glyph(
                        device_glyph(device.kind, device.icon.as_deref()),
                        ICON,
                        look.ink,
                    )),
            )
            .child(
                cell_text(name, Some(line.into()), look).children(
                    device_update_note(device)
                        .map(|note| div().text_step(PX_12).text_color(look.attn).child(note)),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_2()
                    .children(edit)
                    .child(revoke),
            )
    }

    pub(crate) fn revoke(
        &mut self,
        machine: &MachineId,
        device_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(sink) = &self.sink else {
            return;
        };
        let task = sink.machines.read(cx).request::<AuthDevicesRevoke>(
            machine,
            DeviceRevokeParams { device_id },
            cx,
        );
        let machine = machine.clone();
        self.update_panel(&machine, |panel| panel.busy = true, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _gone = this.update(cx, |this, cx| {
                this.update_panel(
                    &machine,
                    |panel| {
                        panel.busy = false;
                        panel.error = result.err().map(|error| error.to_string());
                    },
                    cx,
                )
            });
        })
        .detach();
    }
}
