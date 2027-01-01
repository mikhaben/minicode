use gpui::{AnyElement, Context, FontWeight, Task, div, prelude::*, px};
use minicode_app_client::rules::settings::AnySettingChange;
use minicode_connection::link::MachineStatus;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::backend::Platform;
use minicode_connection::minicode_protocol::settings::{
    MachineUpdateMode, SettingChange, SettingKey, SettingsSet, SettingsSetParams, SettingsTopic,
    SettingsTopicParams,
};
use minicode_ui::controls::{Toggle, ToggleLook, section_label};
use minicode_ui::theme;
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};

use super::{MachinesPage, topology::Selected};

const ALLOW_LOCAL: &str = "Allow local connections";
const WATCHED: [(&str, SettingKey); 2] = [
    ("Remote updates", SettingKey::MachinesUpdateMode),
    (ALLOW_LOCAL, SettingKey::ConnectionsAllowLocal),
];

impl MachinesPage {
    pub(super) fn follow_hub_settings(&mut self, cx: &mut Context<Self>) {
        let subscribed = self
            .local
            .subscribe::<SettingsTopic>(SettingsTopicParams {}, cx);
        self.settings_feed = Some(cx.spawn(async move |page, cx| {
            let mut feed = match subscribed {
                Ok(feed) => feed,
                Err(error) => {
                    let _ = page.update(cx, |page, cx| {
                        page.stream_errors
                            .insert("Remote updates", error.to_string());
                        cx.notify();
                    });
                    return;
                }
            };
            while let Some(step) = feed.next().await {
                if page
                    .update(cx, |page, cx| {
                        match step {
                            Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                                page.machine_settings.snapshot(&data);
                                page.settings_loaded = true;
                                for (label, key) in WATCHED {
                                    match data.invalid.iter().find(|invalid| invalid.key == key) {
                                        Some(invalid) => page.stream_errors.insert(
                                            label,
                                            format!("{}: {}", invalid.key.as_str(), invalid.error),
                                        ),
                                        None => page.stream_errors.remove(label),
                                    };
                                }
                            }
                            Err(error) => {
                                page.stream_errors
                                    .insert("Remote updates", error.to_string());
                            }
                            Ok(_) => {
                                page.stream_errors.insert(
                                    "Remote updates",
                                    "Settings stream ended; reopen Connections to reconnect".into(),
                                );
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    pub(super) fn set_update_mode(&mut self, mode: MachineUpdateMode, cx: &mut Context<Self>) {
        if mode == MachineUpdateMode::Unknown {
            return;
        }
        self.save_hub_setting(SettingChange::MachinesUpdateMode(mode), cx);
    }

    fn save_hub_setting(&mut self, change: SettingChange, cx: &mut Context<Self>) {
        if self.busy || !self.settings_loaded {
            return;
        }
        self.busy = true;
        let key = change.key();
        let value = change.value().expect("a hub setting serializes");
        self.machine_settings.edit(AnySettingChange::Daemon(change));
        let request = self
            .local
            .request::<SettingsSet>(SettingsSetParams { key, value }, cx);
        let work: Task<()> = cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(result) => {
                        page.machine_settings.accept(result.saved, result.revision);
                        page.error = None;
                    }
                    Err(error) => page.error = Some(error.to_string()),
                }
                page.machine_settings.settle(key.as_str());
                cx.notify();
            });
        });
        self.work = Some(work);
        cx.notify();
    }

    pub(super) fn render_local_connections(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let on_mac = self
            .description
            .as_ref()
            .is_some_and(|description| description.platform == Platform::Darwin);
        if self.selected != Selected::Hub || self.status.is_none() || !on_mac {
            return None;
        }
        let look = *theme(cx);
        let online = matches!(self.local.status(cx), Some(MachineStatus::Open { .. }));
        let saving = self
            .machine_settings
            .pending
            .iter()
            .any(|change| change.key() == SettingKey::ConnectionsAllowLocal.as_str());
        let weak = cx.weak_entity();
        let toggle = Toggle::new(
            "machine-local-connections",
            ALLOW_LOCAL,
            self.machine_settings
                .confirmed
                .daemon
                .connections_allow_local,
            ToggleLook::minicode(&look),
        )
        .disabled(!online || !self.settings_loaded || self.busy && !saving)
        .pending(saving)
        .on_change(crate::settings::with_switch_sound(move |allow, _, cx| {
            let _ = weak.update(cx, |page, cx| {
                page.save_hub_setting(SettingChange::ConnectionsAllowLocal(allow), cx)
            });
        }));
        let row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_step(PX_13)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look.text)
                            .child(ALLOW_LOCAL),
                    )
                    .child(
                        div()
                            .mt(px(2.))
                            .text_step(PX_12)
                            .text_color(look.text_tertiary)
                            .child("With this on, each paired phone must connect the usual way once before it can connect locally."),
                    ),
            )
            .child(toggle);
        Some(
            div()
                .child(section_label("Phones", cx))
                .child(self.reveal.control("local-connections", row, cx))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::MachinesPage;
    use crate::machine::Machine;
    use gpui::{AppContext, TestAppContext};
    use minicode_connection::machines::{MachineId, Machines};
    use minicode_connection::minicode_protocol::settings::MachineUpdateMode;

    #[gpui::test]
    fn a_failed_update_mode_write_rolls_back_instead_of_showing_a_false_saved_value(
        cx: &mut TestAppContext,
    ) {
        let runtime = minicode_connection::runtime().expect("connection runtime without a socket");
        cx.update(|cx| crate::settings::appearance::Preferences::default().apply(cx));
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let page = cx.new(|cx| {
            MachinesPage::new(
                Machine {
                    machines,
                    id: MachineId("absent-machine".into()),
                },
                cx,
            )
        });
        page.update(cx, |page, cx| {
            page.settings_loaded = true;
            page.set_update_mode(MachineUpdateMode::Auto, cx);
            assert_eq!(
                page.machine_settings.values().daemon.machines_update_mode,
                MachineUpdateMode::Auto
            );
        });
        cx.run_until_parked();
        page.read_with(cx, |page, _| {
            assert_eq!(
                page.machine_settings.values().daemon.machines_update_mode,
                MachineUpdateMode::Manual
            );
            assert!(
                page.error
                    .as_ref()
                    .is_some_and(|error| error.contains("absent-machine"))
            );
        });
    }
}
