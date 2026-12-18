use gpui::{Context, Task};
use minicode_app_client::rules::settings::AnySettingChange;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::settings::{
    MachineUpdateMode, SettingChange, SettingKey, SettingsSet, SettingsSetParams, SettingsTopic,
    SettingsTopicParams,
};

use super::MachinesPage;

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
                                if let Some(invalid) = data
                                    .invalid
                                    .iter()
                                    .find(|invalid| invalid.key == SettingKey::MachinesUpdateMode)
                                {
                                    page.stream_errors.insert(
                                        "Remote updates",
                                        format!("{}: {}", invalid.key.as_str(), invalid.error),
                                    );
                                } else {
                                    page.stream_errors.remove("Remote updates");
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
        if self.busy || !self.settings_loaded || mode == MachineUpdateMode::Unknown {
            return;
        }
        self.busy = true;
        let key = SettingKey::MachinesUpdateMode;
        self.machine_settings
            .edit(AnySettingChange::Daemon(SettingChange::MachinesUpdateMode(
                mode,
            )));
        let request = self.local.request::<SettingsSet>(
            SettingsSetParams {
                key,
                value: serde_json::to_value(mode).expect("update mode serializes"),
            },
            cx,
        );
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
