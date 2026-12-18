use super::monitor::monitor;
use super::*;
use crate::settings::cells::{Size, Tone, button, cell, cell_text, cells};
use minicode_ui::type_scale::{PX_12, PX_13, PX_14, PX_17, TypeScaled};

impl MachinesPage {
    pub(super) fn status_line(&self, panel: &Panel, online: bool, label: &str) -> String {
        match (&panel.backend, panel.seen_at) {
            (Some(backend), _) if online => format!(
                "{label} · up {}",
                machine_duration(panel.read_at - backend.started_at)
            ),
            (_, Some(seen)) if !online => format!(
                "{label} · last seen {}",
                format_locale_date_time(seen, &self.tz, self.text.as_ref())
            ),
            _ => label.to_owned(),
        }
    }

    fn row_status(&self, tile: &MachineTile, label: &str) -> String {
        if tile.local {
            return label.to_owned();
        }
        if tile.connect_again.is_some() {
            return "Disconnected".into();
        }
        match self
            .panel(&tile.id)
            .and_then(|panel| panel.connection.as_ref())
        {
            Some(MachineStatus::Failed { reason, .. }) if reason == "environment_offline" => {
                "Offline".into()
            }
            Some(MachineStatus::Failed { .. }) => "Connection failed".into(),
            Some(MachineStatus::Open { .. }) => "Online".into(),
            Some(MachineStatus::Connecting) => "Connecting…".into(),
            Some(MachineStatus::Reconnecting { .. }) => "Reconnecting…".into(),
            None => label.to_owned(),
        }
    }

    fn dot(&self, tile: &MachineTile, online: bool, look: &MiniTokens) -> Div {
        let connection = if tile.local {
            None
        } else {
            self.panel(&tile.id)
                .and_then(|panel| panel.connection.as_ref())
        };
        let color = if online {
            look.accent
        } else {
            match connection {
                Some(MachineStatus::Connecting | MachineStatus::Reconnecting { .. }) => look.tone2,
                Some(MachineStatus::Failed { reason, .. }) if reason != "environment_offline" => {
                    look.attn
                }
                _ => look.ink3,
            }
        };
        div().size(px(6.)).flex_none().rounded_full().bg(color)
    }

    pub(super) fn list(&self, look: &MiniTokens, cx: &mut Context<Self>) -> Div {
        let current = self.current().map(|tile| tile.id.clone());
        let mut list = div()
            .w(px(204.))
            .self_start()
            .flex_none()
            .flex()
            .flex_col()
            .gap_0p5()
            .p(look.r_lg - look.r)
            .rounded(look.r_lg)
            .bg(look.surface)
            .border_1()
            .border_color(look.line);
        for tile in &self.tiles {
            let online = self.online(tile);
            let service = self.service_of(tile);
            let label = machine_state(tile.local, online, service.as_ref());
            let selected = current.as_ref() == Some(&tile.id);
            let id = tile.id.clone();
            list = list.child(
                action(format!("machine-row-{}", tile.id), "", look)
                    .named(Role::Button, format!("Open {}", self.title(tile)))
                    .min_h(px(56.))
                    .pl_2()
                    .pr_3()
                    .rounded(look.r)
                    .gap_3()
                    .when(selected, |row| row.bg(look.sunk2))
                    .child(self.symbol(self.panel(&tile.id).and_then(Panel::icon), look))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_step(PX_13)
                                    .font_weight(gpui::FontWeight(560.))
                                    .text_color(look.ink)
                                    .child(self.title(tile)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_step(PX_12)
                                    .text_color(look.ink3)
                                    .child(self.dot(tile, online, look))
                                    .child(self.row_status(tile, &label)),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(id.clone());
                        cx.notify();
                    })),
            );
        }
        list.child(
            action("add-machine", "", look)
                .named(Role::Button, "Add machine")
                .min_h(px(56.))
                .pl_2()
                .pr_3()
                .gap_3()
                .rounded(look.r)
                .text_step(PX_13)
                .text_color(look.ink2)
                .child(
                    div()
                        .size(px(36.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(look.r_xs)
                        .border_1()
                        .border_color(look.line2)
                        .child(glyph("plus", ICON, look.ink3)),
                )
                .child("Add machine")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_pair_machine("Add a machine", "", window, cx)
                })),
        )
    }

    fn symbol_glyph(&self, name: &str, look: &MiniTokens) -> Div {
        div()
            .size(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(look.r_xs)
            .bg(look.sunk)
            .child(glyph(name, ICON, look.ink2))
    }

    fn symbol(&self, icon: Option<&str>, look: &MiniTokens) -> Div {
        self.symbol_glyph(machine_glyph(icon), look)
    }

    pub(super) fn detail(
        &self,
        tile: &MachineTile,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let empty = Panel::default();
        let panel = self.panel(&tile.id).unwrap_or(&empty);
        let service = self.service_of(tile);
        let online = self.online(tile);
        let title = self.title(tile);
        let label = machine_state(tile.local, online, service.as_ref());
        let notice = tile.local.then(|| self.local.notice()).flatten();
        let failure = match &panel.connection {
            Some(MachineStatus::Failed { reason, message })
                if !matches!(
                    reason.as_str(),
                    "not_installed" | "stopped" | "environment_offline"
                ) && notice != Some(MachineNotice::AppOutdated) =>
            {
                Some(message.clone())
            }
            _ => None,
        };
        let own = match notice {
            Some(MachineNotice::UpdateReady { .. } | MachineNotice::UpdateFailed { .. }) => None,
            _ => service.as_ref().and_then(|service| service.detail.clone()),
        };
        let failed_detail = match &notice {
            Some(MachineNotice::UpdateFailed { detail }) => Some(detail.clone()),
            _ => None,
        };
        let alert = [
            self.error.clone(),
            tile.local.then(|| self.local.error.clone()).flatten(),
            panel.error.clone(),
            failure,
            own,
        ]
        .into_iter()
        .flatten()
        .find(|text| !text.is_empty() && Some(text) != failed_detail.as_ref());
        let status = self.status_line(panel, online, &label);
        let notice_line = notice
            .as_ref()
            .filter(|_| {
                service
                    .as_ref()
                    .is_none_or(|service| service.busy.is_none())
            })
            .map(|notice| machine_notice_line(notice, service.as_ref()));
        let running = self.running(tile).cloned();
        let plan = machine_update_plan(service.as_ref(), running.as_ref());
        let busy = self.local.busy.is_some() && tile.local || panel.busy;
        let mut actions = div().flex().items_center().gap_2();
        if let Some(link) = tile.connect_again.clone() {
            let again = format!("Connect {title} again");
            actions = actions.child(
                bar_button(
                    "machine-connect-again",
                    "Connect again",
                    "link",
                    false,
                    look,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_pair_machine(&again, &link, window, cx)
                })),
            );
        }
        for (control, text) in self.controls(tile) {
            let danger = matches!(control, MachineControl::Disconnect | MachineControl::Stop)
                || control == MachineControl::Update && plan.stops.is_some();
            let target = tile.clone();
            actions = actions.child(
                bar_button(
                    format!("machine-{}", control.as_str()),
                    text,
                    control_icon(control),
                    danger,
                    look,
                )
                .when(busy, |button| button.opacity(0.5))
                .when(!busy, |button| {
                    button.on_click(
                        cx.listener(move |this, _, _, cx| this.control(&target, control, cx)),
                    )
                }),
            );
        }
        let bar = machine_bar(
            div()
                .id("machine-status")
                .debug_selector(|| "machine-status".into())
                .flex()
                .items_center()
                .gap_2()
                .text_step(PX_13)
                .font_weight(gpui::FontWeight(560.))
                .text_color(
                    if matches!(notice, Some(MachineNotice::UpdateFailed { .. }))
                        && notice_line.is_some()
                    {
                        look.attn
                    } else {
                        look.ink2
                    },
                )
                .child(self.dot(tile, online, look))
                .child(if tile.connect_again.is_some() {
                    "Disconnected".to_owned()
                } else {
                    notice_line.unwrap_or(status)
                }),
            actions,
            look,
        );
        let edit_target = tile.clone();
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(self.symbol(panel.icon(), look))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_step(PX_13.em(2.).with_leading(1.15))
                                    .font_family(look.font_display)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .letter_spacing(PX_13.em(2.).tracking(-0.03))
                                    .child(title.clone()),
                            )
                            .when(online, |row| {
                                row.child(
                                    icon_action(
                                        "edit-machine",
                                        "Edit machine",
                                        "pencil",
                                        false,
                                        look,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.edit_machine(&edit_target, window, cx)
                                        },
                                    )),
                                )
                            }),
                    )
                    .child(
                        div().text_step(PX_12).text_color(look.ink3).child(
                            [
                                Some(tile.address.clone()).filter(|address| !address.is_empty()),
                                panel.description.as_ref().map(system_label),
                            ]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join(" · "),
                        ),
                    ),
            );
        let retry_target = tile.clone();
        let off = if online && panel.stats.is_some() {
            None
        } else if online {
            Some("Reading monitor…")
        } else if tile.local {
            Some(
                if service
                    .as_ref()
                    .is_some_and(|service| service.state == "running")
                {
                    "Not connected"
                } else {
                    "The service isn’t running"
                },
            )
        } else if tile.connect_again.is_some() {
            Some("Disconnected")
        } else {
            Some("Machine is offline")
        };
        let unsent = if online {
            Vec::new()
        } else {
            self.uncertain(tile, cx)
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_4()
            .child(header)
            .child(bar)
            .children(alert.map(|alert| {
                div()
                    .id("machine-alert")
                    .debug_selector(|| "machine-alert".into())
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(look.attn)
                    .child(alert)
                    .child(
                        action("machine-retry", "Retry", look).on_click(
                            cx.listener(move |this, _, _, cx| this.retry(&retry_target, cx)),
                        ),
                    )
            }))
            .when(notice.is_none() && tile.local, |page| {
                page.children(
                    self.local
                        .info
                        .as_ref()
                        .and_then(|info| info.detail.clone())
                        .map(|detail| div().text_step(PX_12).text_color(look.ink3).child(detail)),
                )
            })
            .child(monitor(
                if online { panel.stats.as_ref() } else { None },
                &panel.samples,
                off,
                look,
            ))
            .children(self.about(tile, panel, online, running.as_ref(), look, cx))
            .when(online, |page| {
                page.child(self.devices(tile, &title, look, cx))
            })
            .when(!unsent.is_empty(), |page| {
                page.child(self.unsent(tile, unsent, look, cx))
            })
            .into_any_element()
    }

    fn about(
        &self,
        tile: &MachineTile,
        panel: &Panel,
        online: bool,
        running: Option<&minicode_connection::minicode_protocol::backend::RunningWork>,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let system = panel.description.as_ref().map(|description| {
            [
                Some(system_label(description)),
                panel.stats.as_ref().map(|stats| stats.cpu.model.clone()),
            ]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
        });
        let version = panel
            .description
            .as_ref()
            .and_then(|description| {
                build_label(panel.release.as_ref(), Some(description.build.as_str()))
            })
            .or_else(|| {
                tile.local
                    .then(|| self.local.installed_version.clone())
                    .flatten()
            });
        let app_build = tile
            .local
            .then(|| build_label(Some(&this_app::release()), None))
            .flatten();
        let app = tile
            .local
            .then(|| cx.try_global::<ThisApp>().map(|app| app.identity().clone()))
            .flatten();
        if !online && version.is_none() && system.is_none() && app.is_none() {
            return None;
        }
        let item = |term: &'static str, value: AnyElement| {
            cell(SharedString::from(format!("about-{term}")), look)
                .child(cell_text(term, None, look))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .text_step(PX_14)
                        .text_color(look.ink2)
                        .child(value),
                )
        };
        let mut list = Vec::new();
        if online {
            let items = running.map(running_items).unwrap_or_default();
            let value = if items.is_empty() {
                div().child("Nothing").into_any_element()
            } else {
                div()
                    .flex()
                    .gap_3()
                    .children(items.into_iter().map(|item| {
                        div()
                            .flex()
                            .gap_1()
                            .child(div().text_color(look.ink).child(item.count.to_string()))
                            .child(item.label)
                    }))
                    .into_any_element()
            };
            list.push(item("Running now", value));
        }
        if let Some(system) = system {
            list.push(item("System", div().child(system).into_any_element()));
        }
        if let Some(version) = version {
            list.push(item(
                "Backend build",
                div().child(version).into_any_element(),
            ));
        }
        if let Some(app_build) = app_build {
            list.push(
                item("App build", div().child(app_build).into_any_element())
                    .debug_selector(|| "about-app-build".into()),
            );
        }
        if let Some(app) = app {
            list.push(item(
                "App",
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(glyph(
                        device_glyph(DeviceKind::Desktop, app.icon.as_deref()),
                        SMALL_ICON,
                        look.ink2,
                    ))
                    .child(app.name)
                    .child(
                        icon_action("edit-app", "Edit app", "pencil", false, look)
                            .on_click(cx.listener(|this, _, window, cx| this.edit_app(window, cx))),
                    )
                    .into_any_element(),
            ));
        }
        if let Some(backend) = panel.backend.as_ref().filter(|_| online) {
            list.push(item(
                "Running since",
                div()
                    .child(format!(
                        "{} · {}",
                        format_day_time(
                            backend.started_at,
                            panel.read_at,
                            CLOCK,
                            &self.tz,
                            self.text.as_ref()
                        ),
                        format_relative(
                            backend.started_at,
                            panel.read_at,
                            &self.tz,
                            self.text.as_ref()
                        )
                    ))
                    .into_any_element(),
            ));
        }
        let failures = self.app_failures.iter().map(|failure| {
            div().text_step(PX_12).text_color(look.attn).child(format!(
                "Not updated on {}: {}",
                failure.name, failure.message
            ))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .pt_4()
                .child(
                    div()
                        .text_step(PX_17)
                        .font_weight(gpui::FontWeight(550.))
                        .text_color(look.ink)
                        .child("About"),
                )
                .child(cells(list, look))
                .children(failures),
        )
    }

    fn unsent(
        &self,
        tile: &MachineTile,
        unsent: Vec<UncertainCommand>,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Div {
        let rows: Vec<_> = unsent
            .iter()
            .map(|entry| {
                let id = tile.id.clone();
                let command = entry.command_id.clone();
                cell(
                    SharedString::from(format!("unsent-{}", entry.command_id)),
                    look,
                )
                .child(cell_text(
                    command_label(&entry.method).to_owned(),
                    None,
                    look,
                ))
                .child(
                    button(
                        format!("discard-{}", entry.command_id),
                        "Discard",
                        None,
                        (Tone::Quiet, Size::Small),
                        true,
                        look,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(sink) = &this.sink {
                            sink.machines.read(cx).discard(&id, &command);
                        }
                        cx.notify();
                    })),
                )
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_step(PX_17)
                    .font_weight(gpui::FontWeight(550.))
                    .text_color(look.ink)
                    .child("Unsent"),
            )
            .child(cells(rows, look))
    }
}

fn control_icon(control: MachineControl) -> &'static str {
    match control {
        MachineControl::Disconnect => "unplug",
        MachineControl::Restart | MachineControl::Refresh => "rotate-cw",
        MachineControl::Stop => "square",
        MachineControl::Start => "play",
        MachineControl::Update => "download",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_platform::date::SystemDateText;

    const SEEN: i64 = 1_793_999_109_000;

    #[test]
    fn last_seen_is_to_locale_string_as_react_shows_it() {
        let page = MachinesPage::new(
            Rc::new(|| SEEN + 60_000),
            Box::new(SystemDateText::new(Some("en-US"))),
            TimeZone::UTC,
        );
        let panel = Panel {
            seen_at: Some(SEEN),
            ..Panel::default()
        };
        assert_eq!(
            page.status_line(&panel, false, "Offline"),
            "Offline · last seen 11/6/2026, 9:05:09 PM"
        );
    }
}
