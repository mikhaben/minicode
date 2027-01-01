use minicode_app_client::rules::settings::MachineSettings;
use minicode_connection::minicode_protocol::backend::Platform;
use minicode_connection::minicode_protocol::settings::{
    SettingKey, SettingsSet, SettingsSetParams, SettingsState, SettingsTopic, SettingsTopicParams,
};
use minicode_ui::controls::{Toggle, ToggleLook};
use minicode_ui::type_scale::{PX_12, TypeScaled};

use super::*;
use crate::settings::cells::{cell, cell_text, cells, end};

const LABEL: &str = "Allow local connections";

#[derive(Default)]
pub struct LocalConnections {
    settings: MachineSettings,
    loaded: bool,
    saving: bool,
    read_error: Option<String>,
    save_error: Option<String>,
}

impl LocalConnections {
    pub fn allowed(&self) -> bool {
        self.settings.confirmed.daemon.connections_allow_local
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn saving(&self) -> bool {
        self.saving
    }

    pub fn error(&self) -> Option<&str> {
        self.save_error.as_deref().or(self.read_error.as_deref())
    }

    fn read(&mut self, step: Feed<SettingsState>) {
        match step {
            Feed::Value(state) => {
                self.settings.snapshot(&state);
                self.loaded = true;
                self.read_error = state
                    .invalid
                    .iter()
                    .find(|invalid| invalid.key == SettingKey::ConnectionsAllowLocal)
                    .map(|invalid| invalid.error.clone());
            }
            Feed::Failed(message) => {
                self.loaded = false;
                self.read_error = Some(message);
            }
        }
    }
}

impl MachinesPage {
    pub(super) fn watch_local_connections(
        &mut self,
        machines: &Entity<Machines>,
        id: &MachineId,
        cx: &mut Context<Self>,
    ) {
        if *id != MachineId::local() {
            return;
        }
        let at = id.clone();
        let feed = feed::<SettingsTopic, _, _>(
            machines,
            id,
            SettingsTopicParams {},
            cx,
            move |this: &mut Self, step, _| {
                if let Some(panel) = this.panels.get_mut(&at) {
                    panel.local_connections.read(step);
                }
            },
        );
        let panel = self.panels.entry(id.clone()).or_default();
        match feed {
            Ok(task) => panel.feeds.push(task),
            Err(message) => panel.local_connections.read(Feed::Failed(message)),
        }
    }

    fn allow_local_connections(&mut self, allow: bool, cx: &mut Context<Self>) {
        let id = MachineId::local();
        let (Some(sink), Some(panel)) = (&self.sink, self.panels.get_mut(&id)) else {
            return;
        };
        let state = &mut panel.local_connections;
        if state.saving || !state.loaded {
            return;
        }
        state.saving = true;
        state.save_error = None;
        let task = sink.machines.read(cx).request::<SettingsSet>(
            &id,
            SettingsSetParams {
                key: SettingKey::ConnectionsAllowLocal,
                value: serde_json::json!(allow),
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _gone = this.update(cx, |this, cx| {
                if let Some(panel) = this.panels.get_mut(&id) {
                    let state = &mut panel.local_connections;
                    state.saving = false;
                    match result {
                        Ok(result) => state.settings.accept(result.saved, result.revision),
                        Err(error) => state.save_error = Some(error.to_string()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn local_connections(
        &self,
        tile: &MachineTile,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let panel = self.panel(&tile.id).filter(|_| tile.local)?;
        if panel.description.as_ref()?.platform != Platform::Darwin {
            return None;
        }
        let state = &panel.local_connections;
        let entity = cx.entity();
        let row = cell("local-connections-row", look)
            .child(cell_text(
                LABEL,
                Some(
                    "With this on, each paired phone must connect the usual way once before it can connect locally."
                        .into(),
                ),
                look,
            ))
            .child(
                end(look).child(
                    Toggle::new(
                        "local-connections",
                        LABEL,
                        state.allowed(),
                        ToggleLook::minibot(look),
                    )
                    .disabled(!state.loaded)
                    .pending(state.saving)
                    .on_change(move |allow, _, cx| {
                        entity.update(cx, |this, cx| this.allow_local_connections(allow, cx));
                    }),
                ),
            );
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(cells([row], look))
                .children(state.error().map(|error| {
                    div()
                        .debug_selector(|| "local-connections-error".into())
                        .text_step(PX_12)
                        .text_color(look.attn)
                        .child(error.to_owned())
                })),
        )
    }
}
