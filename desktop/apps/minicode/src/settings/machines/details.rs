use gpui::{AnyElement, Context, Focusable, FontWeight, IntoElement, Window, div, prelude::*, px};
use minicode_app_client::rules::machine_detail::{
    DetailAction, DetailNote, DetailState, DetailTone, NoteInput, StatusTone, detail_note,
    peer_detail_state, ssh_detail_state, status_badge,
};
use minicode_app_client::rules::{backend_labels, time};
use minicode_connection::link::MachineStatus;
use minicode_connection::minicode_protocol::auth::DeviceEventKind;
use minicode_connection::minicode_protocol::remote::{MachineIdParams, MachinesConnect};
use minicode_connection::minicode_protocol::settings::MachineUpdateMode;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::badge::{Badge, BadgeTone};
use minicode_ui::controls::{Facts, Segmented, SegmentedLook, section_label};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::{Button, theme};

use super::{
    MachinesPage, Removal,
    topology::{AddStep, Selected},
};
use minicode_ui::type_scale::{PX_12, PX_18, TypeScaled};

impl MachinesPage {
    pub(super) fn date(&self, at: i64, cx: &Context<Self>) -> String {
        self.date_at(at, jiff::Timestamp::now().as_millisecond(), cx)
    }

    fn date_at(&self, at: i64, now: i64, cx: &Context<Self>) -> String {
        let format = match cx
            .try_global::<crate::settings::appearance::Preferences>()
            .map(|prefs| prefs.clock.as_str())
        {
            Some("12h") => time::ClockFormat::TwelveHour,
            Some("24h") => time::ClockFormat::TwentyFourHour,
            _ => self.clock.format,
        };
        time::format_day_time(at, now, format, &self.clock.tz, self.clock.text.as_ref())
    }

    fn system_label(
        &self,
        description: &minicode_connection::minicode_protocol::backend::BackendDescription,
        cx: &Context<Self>,
    ) -> String {
        let mut label = backend_labels::system_label(description);
        if self.monitor_online(cx)
            && self.monitor_received
            && !self.stream_errors.contains_key("Monitor")
            && let Some(cpu) = self.stats.as_ref().map(|stats| stats.cpu.model.as_str())
            && !cpu.is_empty()
        {
            label.push_str(" · ");
            label.push_str(cpu);
        }
        label
    }

    fn running_since(&self, at: i64, now: i64, cx: &Context<Self>) -> String {
        format!(
            "{} · {}",
            self.date_at(at, now, cx),
            time::format_relative(at, now, &self.clock.tz, self.clock.text.as_ref())
        )
    }

    pub(super) fn render_selected(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        if let Selected::Device(id) = &self.selected {
            let Some(device) = self.devices.iter().find(|device| &device.device_id == id) else {
                return div()
                    .child("This device is no longer paired")
                    .into_any_element();
            };
            let id = device.device_id.clone();
            let edit_id = id.clone();
            let name = device.name.clone();
            let icon = device.icon.clone().unwrap_or_default();
            let header = div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(tile(
                    super::icons::device_glyph(device.kind, device.icon.as_deref()),
                    &look,
                ))
                .child(
                    div().flex_1().child(title(&device.name)).child(
                        div()
                            .mt(px(5.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(Badge::new(
                                "device-kind",
                                backend_labels::device_kind_label(device.kind),
                            ))
                            .child(
                                div().debug_selector(|| "device-app-badge".into()).child(
                                    Badge::new(
                                        "device-app",
                                        match device.app.as_str() {
                                            "minicode" => "Minicode",
                                            "minibot" => "MiniBot",
                                            other => other,
                                        }
                                        .to_owned(),
                                    ),
                                ),
                            )
                            .child(
                                Badge::new(
                                    "device-connection",
                                    if device.online {
                                        "Connected"
                                    } else {
                                        "Offline"
                                    },
                                )
                                .tone(if device.online {
                                    BadgeTone::Ok
                                } else {
                                    BadgeTone::Neutral
                                })
                                .dot(true),
                            ),
                    ),
                )
                .child(
                    minicode_ui::IconButton::new(
                        "edit-device",
                        HugeIcon::Pencil,
                        px(14.),
                        "Edit device",
                    )
                    .size(minicode_ui::IconButtonSize::Medium)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.editing_device = Some(edit_id.clone());
                        page.device_name
                            .update(cx, |field, cx| field.set_text(name.clone(), cx));
                        page.device_icon
                            .update(cx, |field, cx| field.set_text(icon.clone(), cx));
                        window.focus(&page.device_name.focus_handle(cx), cx);
                        cx.notify();
                    })),
                )
                .child(
                    connection_button("disconnect-device", false)
                        .disabled(self.busy)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.confirm = Some(Removal::Device(id.clone()));
                            cx.notify();
                        })),
                );
            let history = device.history.iter().fold(Facts::new(), |facts, event| {
                facts.row(
                    match event.event {
                        DeviceEventKind::Paired => "Paired",
                        DeviceEventKind::Disconnected => "Disconnected",
                        DeviceEventKind::Expired => "Access ended",
                        DeviceEventKind::Unknown => "Unknown event",
                    },
                    Some(self.date(event.at, cx)),
                )
            });
            let about = Facts::new()
                .row(
                    "Last seen",
                    (!device.online).then(|| self.date(device.last_seen_at, cx)),
                )
                .row(
                    "Access ends",
                    device
                        .expires_at
                        .map(|at| format!("{} if unused", self.date(at, cx))),
                )
                .row("App build", backend_labels::device_build_label(device));
            return div()
                .child(header)
                .children(backend_labels::device_update_note(device).map(|note| {
                    div().mt_4().child(minicode_ui::Note::new(
                        "device-update-note",
                        minicode_ui::NoteTone::Warn,
                        note,
                    ))
                }))
                .when(!about.is_empty(), |view| {
                    view.child(div().mt(px(22.)).child(about))
                })
                .when(!history.is_empty(), |view| {
                    view.child(section_label("History", cx)).child(history)
                })
                .into_any_element();
        }
        let mut name = self
            .description
            .as_ref()
            .map(|description| {
                description
                    .name
                    .as_ref()
                    .unwrap_or(&description.host_name)
                    .clone()
            })
            .unwrap_or_else(|| self.hub_name());
        let mut address = None;
        let mut history = Vec::new();
        let mut actions = div().flex().flex_wrap().gap(px(6.));
        let mut note = None;
        let mut badges = None;
        let mut release = None;
        match &self.selected {
            Selected::Ssh(id) => {
                if let Some(machine) = self.machines.iter().find(|machine| &machine.id == id) {
                    name = self
                        .description
                        .as_ref()
                        .and_then(|description| description.name.clone())
                        .unwrap_or_else(|| machine.name.clone());
                    address = Some(machine.ssh.target.clone());
                    release = Some(backend_labels::MachineRelease {
                        version: machine.version.clone(),
                        stamp: machine.stamp.clone(),
                    });
                    let state = ssh_detail_state(machine, self.hub_open(cx));
                    let hub = self.hub_name();
                    note = detail_note(&NoteInput {
                        state,
                        paired: false,
                        message: machine
                            .problem
                            .as_ref()
                            .map(|problem| problem.message.as_str()),
                        job: self.jobs.get(&machine.id).map(String::as_str),
                        hub_name: &hub,
                        machine_name: &name,
                    })
                    .map(|note| (note, machine.id.clone()));
                    let id = machine.id.clone();
                    let remove_id = id.clone();
                    let disconnected = state == DetailState::Disconnected;
                    badges = Some((true, state));
                    actions = actions
                        .child(
                            connection_button("selected-ssh-connect", disconnected)
                                .disabled(self.busy)
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    if disconnected {
                                        page.run::<MachinesConnect>(
                                            MachineIdParams { id: id.clone() },
                                            cx,
                                        );
                                    } else {
                                        page.confirm = Some(Removal::DisconnectMachine(id.clone()));
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::ghost("selected-ssh-remove", "Remove")
                                .disabled(self.busy)
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.confirm = Some(Removal::Machine(remove_id.clone()));
                                    cx.notify();
                                })),
                        );
                    history = machine.history.iter().map(|event| (match event.event { minicode_connection::minicode_protocol::remote::MachineEventKind::Added => "Added", minicode_connection::minicode_protocol::remote::MachineEventKind::Connected => "Connected", minicode_connection::minicode_protocol::remote::MachineEventKind::Disconnected => "Disconnected", minicode_connection::minicode_protocol::remote::MachineEventKind::Unknown => "Unknown event" }, self.date(event.at, cx))).collect();
                }
            }
            Selected::Peer(env) => {
                if let Some(services) = &self.services
                    && let Some(peer) = services
                        .peers
                        .read(cx)
                        .peer(&minicode_connection::machines::MachineId(env.clone()))
                {
                    name = peer.name.clone();
                    address = Some(peer.address().to_owned());
                    history = services
                        .peers
                        .read(cx)
                        .history(&peer.machine())
                        .iter()
                        .map(|event| {
                            (
                                match event.event.as_str() {
                                    "paired" => "Paired",
                                    "disconnected" => {
                                        if event.actor.as_deref() == Some("this") {
                                            "Disconnected by this device"
                                        } else {
                                            "Disconnected by machine"
                                        }
                                    }
                                    "accessEnded" => "Access ended",
                                    _ => "Unknown event",
                                },
                                self.date(event.at, cx),
                            )
                        })
                        .collect();
                    let link = services
                        .machines
                        .read(cx)
                        .status(&peer.machine())
                        .map(|status| status.link_state());
                    let (state, mut message) = peer_detail_state(peer.paired(), link.as_ref());
                    if state == DetailState::Reconnecting
                        && let Some(deadline) = services.machines.read(cx).retry_at(&peer.machine())
                    {
                        let at = jiff::Timestamp::now().as_millisecond()
                            + i64::try_from(
                                deadline
                                    .saturating_duration_since(tokio::time::Instant::now())
                                    .as_millis(),
                            )
                            .unwrap_or(i64::MAX);
                        let clock = time::format_clock(
                            at,
                            crate::settings::accounts::usage_clock(cx),
                            &self.clock.tz,
                            self.clock.text.as_ref(),
                        );
                        message = Some(format!(
                            "{} Retry at {clock}",
                            message.unwrap_or_else(|| "Reconnecting.".into())
                        ));
                    }
                    let hub = self.hub_name();
                    note = detail_note(&NoteInput {
                        state,
                        paired: true,
                        message: message.as_deref(),
                        job: None,
                        hub_name: &hub,
                        machine_name: &name,
                    })
                    .map(|note| (note, env.clone()));
                    badges = Some((false, state));
                    if peer.paired() {
                        let id = peer.machine();
                        actions = actions.child(
                            connection_button("selected-peer-disconnect", false)
                                .disabled(self.busy)
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.confirm = Some(Removal::Peer(id.clone()));
                                    cx.notify();
                                })),
                        );
                    } else {
                        let name = peer.name.clone();
                        let host = peer
                            .address()
                            .split(['/', ':'])
                            .next()
                            .unwrap_or_default()
                            .to_owned();
                        actions = actions.child(
                            connection_button("selected-peer-connect", true)
                                .disabled(self.busy)
                                .on_click(cx.listener(move |page, _, window, cx| {
                                    page.target
                                        .update(cx, |field, cx| field.set_text(host.clone(), cx));
                                    page.name
                                        .update(cx, |field, cx| field.set_text(name.clone(), cx));
                                    page.adding = Some(AddStep::Ssh);
                                    page.setup_state = None;
                                    page.error = None;
                                    window.focus(&page.target.focus_handle(cx), cx);
                                    cx.notify();
                                })),
                        );
                    }
                }
            }
            Selected::Hub | Selected::Device(_) => {}
        }
        if release.is_none()
            && let Some(MachineStatus::Open { welcome }) = self.detail.status(cx)
        {
            release = Some(backend_labels::MachineRelease {
                version: welcome.version,
                stamp: welcome.stamp,
            });
        }
        let header = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(tile(
                super::icons::glyph(
                    self.description
                        .as_ref()
                        .and_then(|description| description.icon.as_deref())
                        .unwrap_or("laptop"),
                ),
                &look,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(title(&name))
                            .child(
                                minicode_ui::IconButton::new(
                                    "edit-machine",
                                    HugeIcon::Pencil,
                                    px(14.),
                                    "Edit machine",
                                )
                                .size(minicode_ui::IconButtonSize::Medium)
                                .disabled(self.busy || self.description.is_none())
                                .on_click(cx.listener(
                                    |page, _, window, cx| {
                                        page.editing_machine = true;
                                        window.focus(&page.identity.focus_handle(cx), cx);
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .children((self.selected == Selected::Hub).then(|| {
                        div()
                            .mt(px(5.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_step(PX_12)
                            .text_color(look.text_tertiary)
                            .children(
                                self.description
                                    .as_ref()
                                    .map(|description| description.host_name.clone()),
                            )
                            .child(self.service_badge(cx))
                    }))
                    .children(address.clone().map(|address| {
                        div()
                            .mt(px(5.))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .text_step(PX_12)
                            .text_color(look.text_tertiary)
                            .child(div().mr(px(2.)).child(address))
                            .children(badges.map(|(ssh, state)| machine_badges(ssh, state)))
                    })),
            )
            .child(actions.children((self.selected == Selected::Hub).then(|| {
                div()
                    .debug_selector(|| "backend-controls".into())
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(self.service_actions(cx))
            })));
        let monitor = self.render_monitor(window, cx);
        let mut body = div()
            .child(header)
            .children(
                note.map(|(note, id)| div().mt_4().child(self.detail_note_element(note, id, cx))),
            )
            .children(if self.selected == Selected::Hub {
                self.service_notes(cx)
            } else {
                Vec::new()
            });
        if let Some(status) = &self.status {
            let mut items = backend_labels::running_items(&status.running);
            let kinds = [
                "session",
                "terminal",
                "jobs",
                "textRun",
                "accountOperation",
                "accountRefresh",
                "automationLaunch",
                "report",
            ];
            items.sort_by_key(|item| {
                kinds
                    .iter()
                    .position(|kind| *kind == item.kind)
                    .unwrap_or(kinds.len())
            });
            body = body.child(section_label("Running now", cx)).child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(items.iter().map(|item| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .rounded(RADIUS_DESKTOP.sm)
                            .bg(look.fill_subtle)
                            .px_2()
                            .py(px(3.))
                            .text_step(PX_12)
                            .text_color(look.text_tertiary)
                            .child(Icon::new(
                                match item.kind.as_str() {
                                    "session" => HugeIcon::MessageSquare,
                                    "terminal" => HugeIcon::Terminal,
                                    "jobs" => HugeIcon::Terminal,
                                    "textRun" => HugeIcon::FileDiff,
                                    "accountOperation" => HugeIcon::Key,
                                    "accountRefresh" => HugeIcon::RefreshCw,
                                    "automationLaunch" => minicode_ui::icon::AUTOMATION_ICON,
                                    "report" => HugeIcon::Bot,
                                    _ => HugeIcon::Square,
                                },
                                px(13.),
                                look.text_tertiary,
                            ))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(look.text)
                                    .child(item.count.to_string()),
                            )
                            .child(item.label.clone())
                    }))
                    .when(items.is_empty(), |row| row.child("Nothing running")),
            );
        }
        if self.selected == Selected::Hub && self.status.is_some() {
            let weak = cx.weak_entity();
            let enabled = self.settings_loaded && !self.busy;
            let choices = Segmented::new(
                "remote-update-mode",
                "Remote updates",
                vec![
                    (MachineUpdateMode::Manual, "Manual".into()),
                    (MachineUpdateMode::Auto, "Automatic".into()),
                ],
                self.machine_settings.values().daemon.machines_update_mode,
                SegmentedLook::minicode(&look),
            );
            let choices = if enabled {
                choices.on_change(move |mode, _, cx| {
                    let _ = weak.update(cx, |page, cx| page.set_update_mode(*mode, cx));
                })
            } else {
                choices
            };
            body = body.child(
                self.reveal.control(
                    "remote-updates",
                    div().child(section_label("Remote updates", cx)).child(
                        div()
                            .w(px(162.))
                            .when(!enabled, |row| {
                                row.opacity(minicode_theme::OPACITY.disabled)
                            })
                            .child(choices),
                    ),
                    cx,
                ),
            );
        }
        body = body
            .children(self.render_local_connections(cx))
            .child(section_label("Monitor", cx))
            .child(monitor);
        if let Some(jobs_section) = self.render_jobs_section(cx) {
            body = body.child(jobs_section);
        }
        let mut about = Facts::new();
        if let Some(description) = &self.description {
            about = about
                .row("System", Some(self.system_label(description, cx)))
                .row(
                    "Backend build",
                    backend_labels::build_label(release.as_ref(), Some(&description.build)),
                );
            if self.selected != Selected::Hub {
                about = about.row("Host name", Some(description.host_name.clone()));
            }
        }
        if let Selected::Ssh(id) = &self.selected
            && let Some(machine) = self.machines.iter().find(|machine| &machine.id == id)
        {
            about = about.row(
                "Port",
                Some(
                    machine
                        .ssh
                        .port
                        .map_or_else(|| "From SSH config".into(), |port| port.to_string()),
                ),
            );
        }
        if self.selected == Selected::Hub {
            about = about
                .row("App build", super::app_build())
                .row("App", self.app_identity_value(cx));
        }
        if let Some(status) = &self.status {
            about = about.row(
                "Running since",
                Some(self.running_since(
                    status.started_at,
                    jiff::Timestamp::now().as_millisecond(),
                    cx,
                )),
            );
        }
        if !about.is_empty() {
            body = body.child(section_label("About", cx)).child(about);
        }
        if self.selected == Selected::Hub {
            body = body.children(self.app_identity_failures(cx));
        }
        if !history.is_empty() {
            body = body.child(section_label("History", cx)).child(
                div().debug_selector(|| "connection-history".into()).child(
                    history
                        .into_iter()
                        .fold(Facts::new(), |facts, (label, at)| {
                            facts.row(label, Some(at))
                        }),
                ),
            );
        }
        if !matches!(self.selected, Selected::Hub | Selected::Device(_)) {
            let uncertain = self.detail.machines.read(cx).uncertain(&self.detail.id);
            if !uncertain.is_empty() {
                body = body
                    .child(section_label("Unsent", cx))
                    .children(uncertain.into_iter().map(|command| {
                        let target = self.detail.clone();
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .py_2()
                            .child(backend_labels::command_label(&command.method).to_owned())
                            .child(
                                Button::secondary(
                                    format!("discard-uncertain-{}", command.command_id),
                                    "Discard",
                                )
                                .tooltip("Forget this command. The machine may already have run it")
                                .on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        target.discard(&command.command_id, cx);
                                        cx.notify();
                                    },
                                )),
                            )
                    }));
            }
        }
        body.into_any_element()
    }
}

impl MachinesPage {
    fn hub_open(&self, cx: &Context<Self>) -> bool {
        matches!(self.local.status(cx), Some(MachineStatus::Open { .. }))
    }

    fn detail_note_element(
        &self,
        note: DetailNote,
        id: String,
        cx: &Context<Self>,
    ) -> minicode_ui::Note {
        let tone = match note.tone {
            DetailTone::Plain => minicode_ui::NoteTone::Plain,
            DetailTone::Warn => minicode_ui::NoteTone::Warn,
            DetailTone::Bad => minicode_ui::NoteTone::Bad,
        };
        let job = self.jobs.contains_key(&id);
        let element = minicode_ui::Note::new("machine-problem", tone, note.text);
        let Some(action) = note.action else {
            return element;
        };
        let (label, glyph) = match action {
            DetailAction::Update => ("Update", HugeIcon::Download),
            DetailAction::StartBackend => ("Start backend", HugeIcon::Play),
            DetailAction::Retry => ("Retry", HugeIcon::RefreshCw),
            DetailAction::Reconnect => ("Reconnect", HugeIcon::RefreshCw),
        };
        let button = Button::primary(format!("machine-note-{label}"), label)
            .icon(glyph)
            .disabled(job && matches!(action, DetailAction::Update | DetailAction::Reconnect))
            .on_click(cx.listener(move |page, _, _, cx| match action {
                DetailAction::Update => page.run_job(&id, true, cx),
                DetailAction::Reconnect => page.run_job(&id, false, cx),
                DetailAction::StartBackend => {
                    page.service_action(minicode_connection::local::LocalAction::Start, cx)
                }
                DetailAction::Retry => page.retry_peer(&id, cx),
            }));
        element.action(button)
    }

    fn retry_peer(&mut self, env: &str, cx: &mut Context<Self>) {
        if let Some(services) = &self.services {
            services
                .machines
                .read(cx)
                .reconnect(&minicode_connection::machines::MachineId(env.to_owned()));
        }
        cx.notify();
    }
}

fn connection_button(id: &'static str, connect: bool) -> Button {
    if connect {
        Button::secondary(id, "Connect").icon(HugeIcon::UsbConnected)
    } else {
        Button::ghost(id, "Disconnect")
            .danger(true)
            .icon(HugeIcon::UsbNotConnected)
    }
}

fn machine_badges(ssh: bool, state: DetailState) -> impl IntoElement {
    let (label, tone, pulse) = status_badge(state);
    let tone = match tone {
        StatusTone::Ok => BadgeTone::Ok,
        StatusTone::Warn => BadgeTone::Warn,
        StatusTone::Neutral => BadgeTone::Neutral,
        StatusTone::Bad => BadgeTone::Bad,
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(if ssh {
            Badge::new("machine-via", "SSH").icon(HugeIcon::Terminal)
        } else {
            Badge::new("machine-via", "Paired").icon(HugeIcon::Link)
        })
        .child(
            Badge::new("machine-state", label)
                .tone(tone)
                .dot(true)
                .pulse(pulse),
        )
}

fn title(name: &str) -> impl IntoElement {
    div()
        .truncate()
        .text_step(PX_18)
        .letter_spacing(PX_18.tracking(-0.01))
        .font_weight(FontWeight::SEMIBOLD)
        .child(name.to_owned())
}
fn tile(icon: HugeIcon, look: &minicode_theme::Theme) -> impl IntoElement {
    div()
        .size(px(56.))
        .flex_none()
        .rounded(RADIUS_DESKTOP.lg)
        .bg(look.fill_hover)
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(icon, px(28.), look.text_tertiary))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::flow_tests::{Fixture, until};
    use gpui::TestAppContext;

    #[gpui::test]
    fn the_system_fact_appends_only_the_live_monitors_cpu_model(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let page = cx.new(|cx| MachinesPage::new(fixture.machine.clone(), cx));
        until(cx, "description and live monitor arrive", |cx| {
            let page = page.read(cx);
            page.description.is_some() && page.monitor_received && page.stats.is_some()
        });
        page.update(cx, |page, cx| {
            page.detail_feeds.clear();
            let mut description = page.description.clone().expect("synthetic description");
            description.platform =
                minicode_connection::minicode_protocol::backend::Platform::Darwin;
            description.arch = "aarch64".into();
            page.stats.as_mut().expect("live synthetic CPU").cpu.model = "Synthetic M5".into();
            assert_eq!(
                page.system_label(&description, cx),
                "macOS · arm64 · Synthetic M5"
            );
            page.stream_errors
                .insert("Monitor", "Synthetic failure".into());
            assert_eq!(page.system_label(&description, cx), "macOS · arm64");
            page.stream_errors.remove("Monitor");
            page.stats.as_mut().expect("retained CPU").cpu.model.clear();
            assert_eq!(page.system_label(&description, cx), "macOS · arm64");
            page.stats.as_mut().expect("retained CPU").cpu.model = "Stale CPU".into();
            page.detail.id = minicode_connection::machines::MachineId("offline".into());
            assert_eq!(page.system_label(&description, cx), "macOS · arm64");
            page.detail = fixture.machine.clone();
            page.stats = None;
            assert_eq!(page.system_label(&description, cx), "macOS · arm64");
        });
    }

    #[gpui::test]
    fn running_since_combines_the_date_and_age_at_the_injected_time(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let page = cx.new(|cx| MachinesPage::new(fixture.machine.clone(), cx));
        let started = "2026-11-07T12:00:00Z"
            .parse::<jiff::Timestamp>()
            .expect("synthetic start time")
            .as_millisecond();
        page.update(cx, |page, cx| {
            page.clock = crate::listing::Clock {
                tz: jiff::tz::TimeZone::UTC,
                text: std::rc::Rc::new(minicode_platform::date::SystemDateText::new(Some("en-US"))),
                format: time::ClockFormat::TwentyFourHour,
            };
            assert_eq!(
                page.running_since(started, started + 90 * 60_000, cx),
                "Today 12:00 · 1h 30m"
            );
            assert_eq!(
                page.running_since(started, started + 91 * 60_000, cx),
                "Today 12:00 · 1h 31m"
            );
        });
    }
}
