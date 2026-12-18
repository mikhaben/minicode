use super::*;
use minicode_connection::machines::MachineId;

impl SettingsView {
    pub fn set_machine_targets(&mut self, targets: Vec<SettingsTarget>, cx: &mut Context<Self>) {
        let previous = self
            .targets
            .get(self.selected)
            .map(|target| (target.machine.id.clone(), target.name.clone()));
        self.targets = targets;
        self.selected = previous
            .as_ref()
            .and_then(|(id, _)| {
                self.targets
                    .iter()
                    .position(|target| target.machine.id == *id)
            })
            .unwrap_or(0);
        if let Some((id, name)) = previous
            && !self.targets.iter().any(|target| target.machine.id == id)
        {
            self.select(self.page.clone(), cx);
            self.error = Some(format!(
                "{name} is no longer available. Showing {}.",
                self.targets
                    .get(self.selected)
                    .map_or("this computer", |target| target.name.as_str())
            ));
        }
        let mut context = self.remaining_context.clone();
        context.notification_names = self
            .targets
            .iter()
            .filter(|target| target.machine.id != MachineId::local())
            .map(|target| (target.machine.id.0.clone(), target.name.clone()))
            .collect();
        self.configure_remaining(context, false, cx);
    }

    pub fn has_machine_target(&self, machine: &MachineId) -> bool {
        self.targets
            .iter()
            .any(|target| target.machine.id == *machine)
    }

    pub fn select_accounts(&mut self, machine: &MachineId, cx: &mut Context<Self>) {
        let Some(index) = self
            .targets
            .iter()
            .position(|target| target.machine.id == *machine)
        else {
            self.error = Some(format!(
                "Accounts machine {} is no longer available. Select another machine.",
                machine.0
            ));
            cx.notify();
            return;
        };
        self.selected = index;
        self.select("accounts".into(), cx);
    }

    #[cfg(test)]
    pub fn selected_machine(&self) -> Option<&MachineId> {
        self.targets
            .get(self.selected)
            .map(|target| &target.machine.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::runtime::SettingsRuntime;
    use gpui::{AppContext, TestAppContext};
    use minicode_connection::machines::Machines;

    #[gpui::test]
    fn renamed_machine_targets_refresh_notification_origins(cx: &mut TestAppContext) {
        let fixture = crate::settings::flow_tests::Fixture::new(cx);
        let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
        let mut remote = fixture.machine.clone();
        remote.id = MachineId("boreal".into());
        let view = cx.new(|cx| {
            SettingsView::new(
                vec![SettingsTarget {
                    name: "This Mac".into(),
                    machine: fixture.machine.clone(),
                }],
                runtime.store,
                runtime.shortcuts,
                cx,
            )
        });
        view.update(cx, |view, cx| {
            view.set_machine_targets(
                vec![
                    SettingsTarget {
                        name: "This Mac".into(),
                        machine: fixture.machine.clone(),
                    },
                    SettingsTarget {
                        name: "Boreal Studio".into(),
                        machine: remote,
                    },
                ],
                cx,
            );
            assert_eq!(
                view.remaining_context
                    .notification_names
                    .get("boreal")
                    .map(String::as_str),
                Some("Boreal Studio"),
                "an open notification page keeps the renamed machine's origin"
            );
        });
    }

    #[gpui::test]
    fn remote_accounts_keep_the_local_machine_as_the_topology_primary(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("isolated settings data");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let runtime = minicode_connection::runtime().expect("synthetic runtime");
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let settings = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
        let view = cx.new(|cx| {
            SettingsView::new(
                vec![
                    SettingsTarget {
                        name: "This Mac".into(),
                        machine: Machine {
                            machines: machines.clone(),
                            id: MachineId::local(),
                        },
                    },
                    SettingsTarget {
                        name: "Remote".into(),
                        machine: Machine {
                            machines,
                            id: MachineId("remote".into()),
                        },
                    },
                ],
                settings.store,
                settings.shortcuts,
                cx,
            )
        });
        view.update(cx, |view, cx| {
            view.select_accounts(&MachineId("remote".into()), cx);
            assert_eq!(view.targets[0].machine.id, MachineId::local());
            assert_eq!(
                view.targets[view.selected].machine.id,
                MachineId("remote".into())
            );
            assert_eq!(view.page.as_ref(), "accounts");
            assert!(view.panel.is_some());
            view.select_accounts(&MachineId("removed".into()), cx);
            assert_eq!(
                view.targets[view.selected].machine.id,
                MachineId("remote".into())
            );
            assert!(
                view.error
                    .as_deref()
                    .is_some_and(|error| error.contains("removed"))
            );
            let local = view.targets[0].machine.clone();
            view.set_machine_targets(
                vec![SettingsTarget {
                    name: "New local name".into(),
                    machine: local,
                }],
                cx,
            );
            assert_eq!(view.targets[view.selected].machine.id, MachineId::local());
            assert!(
                view.error.as_deref().is_some_and(
                    |error| error.contains("Remote") && error.contains("New local name")
                )
            );
            assert_eq!(view.page.as_ref(), "accounts");
        });
    }
}
