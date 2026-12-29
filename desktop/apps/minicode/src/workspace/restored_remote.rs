use gpui::{
    AnyElement, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::skills::has_native_commands;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::remote::{Machine as RemoteMachine, MachineConnection};
use minicode_theme::{RADIUS_DESKTOP, Theme};

use super::Workspace;
use crate::machine::Machine;
use crate::scope::unscoped;
use crate::session_view::SessionView;
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};

const MACHINE_DETAILS_MISSING: &str =
    "This project’s machine details are missing. Add the project again from the project rail.";
const MACHINE_NOT_CONNECTED: &str =
    "The machine for this project isn’t connected on this computer.";
const CONNECTING_TO_THE_MACHINE: &str = "Connecting to the machine…";
const MANAGE_MACHINES: &str = "Manage machines";
const CONNECTIONS_PAGE: &str = "machines";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Awaiting {
    DetailsMissing,
    NotConnected,
    Connecting,
    Pane,
}

fn awaiting(listed: Option<&[RemoteMachine]>, env: &str) -> Awaiting {
    let Some(machines) = listed else {
        return Awaiting::Connecting;
    };
    match machines
        .iter()
        .find(|machine| machine.environment_id == env)
        .map(|machine| machine.connection)
    {
        None => Awaiting::NotConnected,
        Some(MachineConnection::Connected) => Awaiting::DetailsMissing,
        Some(_) => Awaiting::Pane,
    }
}

impl Workspace {
    fn awaited_remote_session(&self) -> Option<&str> {
        let id = self.decks.active_session()?;
        (unscoped(id).0.is_some()
            && !self.views.contains_key(id)
            && self.new_session_draft().is_none())
        .then_some(id)
    }

    fn awaiting(&self, env: &str) -> Awaiting {
        if !self
            .machine_rows
            .iter()
            .any(|row| row.environment_id == env)
            && self.lists_machine(env)
        {
            return if self.machine_open(env) {
                Awaiting::DetailsMissing
            } else {
                Awaiting::Pane
            };
        }
        awaiting(
            self.sessions
                .machines_listed()
                .then_some(self.machine_rows.as_slice()),
            env,
        )
    }

    pub(super) fn remote_tab_notice(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = self.awaited_remote_session()?;
        let env = unscoped(id).0?;
        if self.remotes.contains_key(&env) && self.sessions.rows().any(|row| row.id == id) {
            return None;
        }
        let state = self.awaiting(&env);
        let (selector, text) = match state {
            Awaiting::DetailsMissing => {
                ("session-machine-details-missing", MACHINE_DETAILS_MISSING)
            }
            Awaiting::NotConnected => ("session-machine-not-connected", MACHINE_NOT_CONNECTED),
            Awaiting::Connecting => ("session-machine-connecting", CONNECTING_TO_THE_MACHINE),
            Awaiting::Pane => return None,
        };
        let manage = div()
            .id("session-manage-machines")
            .debug_selector(|| "session-manage-machines".into())
            .role(gpui::Role::Button)
            .rounded(RADIUS_DESKTOP.md)
            .bg(theme.fill_selected)
            .px(px(12.))
            .py(px(6.))
            .text_step(PX_12)
            .text_color(theme.text)
            .cursor_pointer()
            .hover(|style| style.bg(theme.fill_strong))
            .child(MANAGE_MACHINES)
            .on_click(cx.listener(|workspace, _, window, cx| {
                workspace.open_settings_page(CONNECTIONS_PAGE, window, cx)
            }));
        Some(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .p(px(24.))
                .text_center()
                .child(
                    div()
                        .debug_selector(move || selector.into())
                        .text_step(PX_13)
                        .text_color(theme.text_tertiary)
                        .child(text),
                )
                .when(state == Awaiting::NotConnected, |notice| {
                    notice.child(manage)
                })
                .into_any_element(),
        )
    }

    pub(super) fn mount_arrived_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inbox().is_some()
            || self.automations_view().is_some()
            || self.jobs_view().is_some()
            || self.notes.open
        {
            return;
        }
        let Some(id) = self.decks.active_session().map(str::to_owned) else {
            return;
        };
        if unscoped(&id).0.is_none() || self.new_session_draft().is_some() {
            return;
        }
        let live = self.sessions.rows().any(|row| row.id == id)
            && !self.machine_unreachable(unscoped(&id).0.as_deref());
        if self.offline_views.contains(&id) {
            if !live {
                return;
            }
            self.drop_views(vec![id.clone()], cx);
        } else if self.views.contains_key(&id) {
            return;
        }
        let mounted = if live {
            self.mount(&id, window, cx)
        } else {
            self.mount_offline(&id, window, cx)
        };
        if mounted.is_some() {
            self.show_active(window, cx);
        }
    }

    fn mount_offline(
        &mut self,
        row_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<SessionView>> {
        let (env, session_id) = unscoped(row_id);
        let env = env?;
        if self.awaiting(&env) != Awaiting::Pane {
            return None;
        }
        let machines = self.machine.as_ref()?.machines.clone();
        let machine = Machine {
            machines,
            id: MachineId(env.clone()),
        };
        let native_commands = self
            .remote_snapshots
            .get(&env, &session_id)
            .is_some_and(|snapshot| has_native_commands(&snapshot.session.harness));
        let view = self.mount_view(row_id, machine, None, native_commands, window, cx)?;
        self.offline_views.insert(row_id.to_owned());
        Some(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(env: &str, connection: MachineConnection) -> RemoteMachine {
        serde_json::from_value(serde_json::json!({
            "id": format!("machine-{env}"),
            "name": env,
            "ssh": { "target": "demo@gateway" },
            "environmentId": env,
            "target": "linux-x64",
            "createdAt": 0,
            "connection": connection,
        }))
        .expect("a machine row")
    }

    fn refused(env: &str) -> RemoteMachine {
        let mut row = machine(env, MachineConnection::Offline);
        row.problem = serde_json::from_value(serde_json::json!({
            "kind": "auth_refused",
            "message": "SSH refused the login",
        }))
        .expect("a machine problem");
        row
    }

    #[test]
    fn a_remote_tab_waits_on_what_its_machine_list_says() {
        let rows = [
            machine("connected", MachineConnection::Connected),
            machine("offline", MachineConnection::Offline),
            machine("disconnected", MachineConnection::Disconnected),
            refused("refused"),
        ];
        assert_eq!(awaiting(None, "connected"), Awaiting::Connecting);
        assert_eq!(awaiting(None, "removed"), Awaiting::Connecting);
        assert_eq!(awaiting(Some(&rows), "connected"), Awaiting::DetailsMissing);
        assert_eq!(awaiting(Some(&rows), "offline"), Awaiting::Pane);
        assert_eq!(awaiting(Some(&rows), "disconnected"), Awaiting::Pane);
        assert_eq!(awaiting(Some(&rows), "refused"), Awaiting::Pane);
        assert_eq!(awaiting(Some(&rows), "removed"), Awaiting::NotConnected);
    }
}
