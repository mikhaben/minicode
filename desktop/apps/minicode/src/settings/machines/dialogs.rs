use gpui::{AnyElement, Context, Focusable, IntoElement, div, prelude::*};
use minicode_connection::local::{IDENTITY_CHANGED, LocalAction};
use minicode_connection::minicode_protocol::auth::{AuthDevicesRevoke, DeviceRevokeParams};
use minicode_connection::minicode_protocol::remote::SetupPhase;
use minicode_connection::minicode_protocol::remote::{
    MachineIdParams, MachinesDisconnect, MachinesRemove,
};
use minicode_ui::controls::{Segmented, SegmentedLook};
use minicode_ui::modal::{Modal, Motion, Phase};
use minicode_ui::orb::{Orb, OrbState, orb_family};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::{Button, theme};

use super::{MachinesPage, Removal, topology::AddKind};
use minicode_ui::type_scale::{PX_12, TypeScaled};

const STEP_ORB: f32 = 14.;

pub(super) fn setup_step(phase: SetupPhase) -> Option<usize> {
    match phase {
        SetupPhase::Connecting => Some(0),
        SetupPhase::Uploading => Some(1),
        SetupPhase::Installing => Some(2),
        SetupPhase::Opening => Some(3),
        SetupPhase::Done => Some(4),
        SetupPhase::Failed | SetupPhase::Unknown => None,
    }
}

fn steps_shown(phase: Option<SetupPhase>, reached: usize, stopped: bool) -> (bool, usize) {
    let failed = stopped || phase == Some(SetupPhase::Failed);
    (failed, phase.and_then(setup_step).unwrap_or(reached))
}

fn step_state(index: usize, current: usize, failed: bool) -> Option<OrbState> {
    match index.cmp(&current) {
        std::cmp::Ordering::Less => Some(OrbState::Updated),
        std::cmp::Ordering::Equal if failed => Some(OrbState::UpdateFailed),
        std::cmp::Ordering::Equal => Some(OrbState::Updating),
        std::cmp::Ordering::Greater => None,
    }
}

impl MachinesPage {
    fn frame(
        &self,
        id: &'static str,
        title: impl Into<gpui::SharedString>,
        cx: &Context<Self>,
    ) -> StepDialog {
        let look = *theme(cx);
        let weak = cx.weak_entity();
        let mut dialog_look = DialogLook::minicode(&look, 0.85);
        if id == "connection-confirm" {
            dialog_look.close = None;
        }
        if id.starts_with("edit-") {
            dialog_look.width = gpui::px(420.);
        }
        if id.starts_with("edit-") || id == "add-machine-dialog" {
            dialog_look.top = Some(DialogLook::STEP_FLOW_TOP);
        }
        StepDialog::new(
            id,
            title,
            Vec::new(),
            0,
            dialog_look,
            Modal {
                id: id.into(),
                scrim: look.scrim,
                ease: minicode_theme::MOTION.ease,
                blur: None,
                motion: Motion::Lift,
                phase: Phase::Entering,
                opening: 0,
            },
            &self.dialog_focus,
            move |_, cx| {
                let _ = weak.update(cx, |page, cx| {
                    if page.setup_job.is_some() {
                        page.cancel_setup(cx);
                    } else {
                        page.close_dialogs(cx);
                    }
                });
            },
        )
    }

    fn cancel_button(&self, id: &'static str, cx: &Context<Self>) -> Button {
        Button::ghost(id, "Cancel")
            .disabled(self.busy)
            .on_click(cx.listener(|page, _, _, cx| page.close_dialogs(cx)))
    }

    pub(super) fn close_dialogs(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.adding = None;
        self.editing_machine = false;
        self.editing_app = false;
        self.editing_device = None;
        self.confirm = None;
        self.error = None;
        cx.notify();
    }

    pub(super) fn check_link(&mut self, cx: &mut Context<Self>) {
        match minicode_app_client::rules::pairing_link::parse_pairing_link(
            self.link.read(cx).text(),
        ) {
            Ok(_) => {
                self.adding = Some(AddKind::ConfirmLink);
                self.error = None;
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        cx.notify();
    }

    pub(super) fn submit_field(
        &mut self,
        field: &gpui::Entity<minicode_ui::Field>,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        if self.editing_device.is_some() && *field == self.device_name {
            self.save_device(cx);
        } else if self.editing_app && *field == self.device_name {
            self.save_app_identity(cx);
        } else if self.editing_machine && *field == self.identity {
            self.rename(cx);
        } else if self.adding == Some(AddKind::Link) && *field == self.link {
            self.check_link(cx);
        } else if *field == self.battery_start || *field == self.battery_stop {
            self.save_battery_floors(cx);
        } else if self.adding == Some(AddKind::Ssh)
            && self.setup_job.is_none()
            && [&self.target, &self.name, &self.port].contains(&field)
        {
            self.add(cx);
        }
    }

    pub(super) fn render_dialogs(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let look = *theme(cx);
        let mut dialogs = Vec::new();
        if let Some(kind) = self.adding {
            let weak = cx.weak_entity();
            let mut dialog = self.frame(
                "add-machine-dialog",
                if self.setup_job.is_some() {
                    format!("Setting up {}", self.name.read(cx).text().trim())
                        .trim_end()
                        .to_owned()
                } else {
                    "Add a machine".into()
                },
                cx,
            );
            if self.setup_job.is_some() {
                let phase = self.setup_state.as_ref().map(|state| state.phase);
                let stopped = !self.busy && self.error.is_some();
                let (failed, current) = steps_shown(phase, self.setup_reached, stopped);
                dialog = dialog.child(
                    div()
                        .font_family(minicode_ui::font::mono_family(cx))
                        .child(self.target.read(cx).text().to_owned()),
                );
                for (index, label) in [
                    "Connecting",
                    "Uploading the backend",
                    "Installing the service",
                    "Opening the connection",
                ]
                .into_iter()
                .enumerate()
                {
                    dialog = dialog.child(
                        div()
                            .id(format!("setup-step-{index}"))
                            .debug_selector(move || format!("setup-step-{index}"))
                            .flex()
                            .items_center()
                            .gap_3()
                            .py_2()
                            .text_color(if failed || index != current {
                                look.text_tertiary
                            } else {
                                look.text
                            })
                            .child(
                                div()
                                    .w(gpui::px(STEP_ORB))
                                    .flex()
                                    .flex_none()
                                    .justify_center()
                                    .child(match step_state(index, current, failed) {
                                        Some(state) => Orb::new(format!("setup-step-orb-{index}"))
                                            .family(orb_family(cx))
                                            .state(state)
                                            .flat()
                                            .size(gpui::px(STEP_ORB))
                                            .into_any_element(),
                                        None => "○".into_any_element(),
                                    }),
                            )
                            .child(label),
                    );
                }
                dialog = dialog
                    .children(
                        self.setup_state
                            .as_ref()
                            .filter(|state| state.phase == SetupPhase::Failed)
                            .map(|state| {
                                div()
                                    .text_step(PX_12)
                                    .text_color(look.failed)
                                    .child(state.message.clone())
                            }),
                    )
                    .back(
                        Button::secondary("cancel-ssh-setup", "Cancel setup")
                            .danger(true)
                            .on_click(cx.listener(|page, _, _, cx| page.cancel_setup(cx))),
                    );
            } else if kind == AddKind::ConfirmLink {
                let address = minicode_app_client::rules::pairing_link::parse_pairing_link(
                    self.link.read(cx).text(),
                )
                .map(|link| link.base_url)
                .unwrap_or_else(|error| error.to_string());
                dialog = dialog.child(div().child("Address").child(address)).child(format!("{} gets full access to that machine’s backend. Only pair with machines you own.", self.hub_name())).back(Button::secondary("pair-link-back", "Back").disabled(self.busy).on_click(cx.listener(|page, _, _, cx| { page.adding = Some(AddKind::Link); cx.notify(); }))).next(Button::primary("confirm-pair-machine", if self.busy { "Pairing…" } else { "Pair" }).disabled(self.busy).on_click(cx.listener(|page, _, _, cx| page.pair_peer(cx))));
            } else {
                dialog = dialog.child(
                    Segmented::new(
                        "add-machine-kind",
                        "Connect with",
                        vec![
                            (AddKind::Ssh, "SSH".into()),
                            (AddKind::Link, "Pairing link".into()),
                        ],
                        kind,
                        SegmentedLook::minicode(&look),
                    )
                    .on_change(move |kind, window, cx| {
                        let _ = weak.update(cx, |page, cx| {
                            page.adding = Some(*kind);
                            page.error = None;
                            let field = if *kind == AddKind::Ssh {
                                &page.target
                            } else {
                                &page.link
                            };
                            window.focus(&field.focus_handle(cx), cx);
                            cx.notify();
                        });
                    }),
                );
                if kind == AddKind::Ssh {
                    dialog = dialog
                        .child(self.target.clone())
                        .child(self.name.clone())
                        .child(self.port.clone())
                        .child(minicode_ui::Note::new(
                            "ssh-setup-harness-note",
                            minicode_ui::NoteTone::Plain,
                            "Install and sign in to harnesses on that machine yourself. Minicode copies no login, skill or setting; a remote child uses that machine's own.",
                        ))
                        .children(
                            self.setup_state
                                .as_ref()
                                .map(|state| div().child(state.message.clone())),
                        )
                        .back(self.cancel_button("cancel-add-machine", cx))
                        .next(
                            Button::primary("setup-ssh-machine", "Set up")
                                .disabled(self.busy)
                                .on_click(cx.listener(|page, _, _, cx| page.add(cx))),
                        );
                } else {
                    dialog = dialog
                        .child(self.link.clone())
                        .back(self.cancel_button("cancel-add-machine", cx))
                        .next(
                            Button::primary("check-pairing-link", "Continue")
                                .disabled(self.busy)
                                .on_click(cx.listener(|page, _, _, cx| page.check_link(cx))),
                        );
                }
            }
            dialogs.push(
                dialog
                    .children(
                        self.error
                            .clone()
                            .map(|error| div().text_color(look.failed).child(error)),
                    )
                    .into_any_element(),
            );
        }
        if self.editing_machine {
            dialogs.push(
                self.frame("edit-machine-dialog", "Edit machine", cx)
                    .child(self.identity.clone())
                    .child(self.icon_picker(&self.icon, cx))
                    .back(self.cancel_button("cancel-save-machine-identity", cx))
                    .next(
                        Button::primary("save-machine-identity", "Save")
                            .disabled(self.busy || self.description.is_none())
                            .on_click(cx.listener(|page, _, _, cx| page.rename(cx))),
                    )
                    .children(
                        self.error
                            .clone()
                            .map(|error| div().text_color(look.failed).child(error)),
                    )
                    .into_any_element(),
            );
        }
        if self.editing_device.is_some() {
            dialogs.push(
                self.frame("edit-device-dialog", "Edit device", cx)
                    .child(self.device_name.clone())
                    .child(self.icon_picker(&self.device_icon, cx))
                    .back(self.cancel_button("cancel-save-device-edit", cx))
                    .next(
                        Button::primary("save-device-edit", "Save")
                            .disabled(self.busy)
                            .on_click(cx.listener(|page, _, _, cx| page.save_device(cx))),
                    )
                    .children(
                        self.error
                            .clone()
                            .map(|error| div().text_color(look.failed).child(error)),
                    )
                    .into_any_element(),
            );
        }
        if self.editing_app {
            dialogs.push(
                self.frame("edit-app-dialog", "Edit app", cx)
                    .child(self.device_name.clone())
                    .child(self.icon_picker(&self.device_icon, cx))
                    .back(self.cancel_button("cancel-save-app-identity", cx))
                    .next(
                        Button::primary("save-app-identity", "Save")
                            .disabled(self.busy)
                            .on_click(cx.listener(|page, _, _, cx| page.save_app_identity(cx))),
                    )
                    .children(
                        self.error
                            .clone()
                            .map(|error| div().text_color(look.failed).child(error)),
                    )
                    .into_any_element(),
            );
        }
        if let Some(removal) = self.confirm.clone() {
            let (title, label, text) = match &removal {
                Removal::Service(LocalAction::Stop) => (
                    "Stop the backend?",
                    "Stop",
                    "Agents, SSH machines and paired devices lose access until it starts.",
                ),
                Removal::Service(LocalAction::Update { .. }) => (
                    "Update the backend?",
                    "Update",
                    "Updating restarts it and interrupts its running work.",
                ),
                Removal::Service(_) => (
                    "Restart the backend?",
                    "Restart",
                    "Restarting interrupts its running work.",
                ),
                Removal::Machine(_) => (
                    "Remove this machine?",
                    "Remove",
                    "Its saved SSH connection is removed from this machine.",
                ),
                _ => (
                    "Disconnect?",
                    "Disconnect",
                    "This connection loses access. A paired device needs a new code to pair again.",
                ),
            };
            let identity_changed = matches!(removal, Removal::Service(LocalAction::Update { .. }))
                && self
                    .services
                    .as_ref()
                    .is_some_and(|services| services.local.read(cx).identity_changed());
            let text = match identity_changed {
                true => format!("{text} {IDENTITY_CHANGED}"),
                false => text.to_owned(),
            };
            dialogs.push(
                self.frame("connection-confirm", title, cx)
                    .child(text)
                    .when(matches!(removal, Removal::Service(_)), |dialog| {
                        let Some(status) = self
                            .status
                            .as_ref()
                            .filter(|_| !self.stream_errors.contains_key("Backend status"))
                        else {
                            return dialog.child(
                                div()
                                    .id("service-running-unavailable")
                                    .debug_selector(|| "service-running-unavailable".into())
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .text_color(look.needs)
                                    .child("Running work is unavailable.")
                                    .child(
                                        self.stream_errors
                                            .get("Backend status")
                                            .cloned()
                                            .unwrap_or_else(|| {
                                                "Running work has not been read yet.".into()
                                            }),
                                    )
                                    .child("This action may interrupt active agents or terminals."),
                            );
                        };
                        let running = minicode_app_client::rules::backend_labels::running_items(
                            &status.running,
                        );
                        dialog.child(if running.is_empty() {
                            "Nothing is running right now.".into()
                        } else {
                            format!(
                                "This interrupts {}.",
                                running
                                    .iter()
                                    .map(|item| format!("{} {}", item.count, item.label))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        })
                    })
                    .back(
                        Button::secondary("cancel-connection-action", "Cancel")
                            .disabled(self.busy)
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.confirm = None;
                                cx.notify();
                            })),
                    )
                    .next(
                        Button::primary("confirm-connection-action", label)
                            .danger(!matches!(
                                removal,
                                Removal::Service(LocalAction::Restart | LocalAction::Update { .. })
                            ))
                            .disabled(self.busy)
                            .on_click(cx.listener(move |page, _, _, cx| {
                                match &removal {
                                    Removal::Machine(id) => page.run::<MachinesRemove>(
                                        MachineIdParams { id: id.clone() },
                                        cx,
                                    ),
                                    Removal::DisconnectMachine(id) => page
                                        .run::<MachinesDisconnect>(
                                            MachineIdParams { id: id.clone() },
                                            cx,
                                        ),
                                    Removal::Device(id) => page.run_on::<AuthDevicesRevoke>(
                                        page.local.clone(),
                                        DeviceRevokeParams {
                                            device_id: id.clone(),
                                        },
                                        cx,
                                    ),
                                    Removal::Peer(id) => page.disconnect_peer(id, cx),
                                    Removal::Service(action) => page.service_action(*action, cx),
                                }
                                page.confirm = None;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        dialogs
    }
}

#[cfg(test)]
mod tests {
    use crate::settings::flow_tests::Fixture;
    use gpui::{AppContext, TestAppContext};
    use minicode_connection::minicode_protocol::backend::{
        BackendState, BackendStatus, RunningWork,
    };
    use minicode_ui::orb::OrbState;

    fn orbs(
        phase: Option<super::SetupPhase>,
        reached: usize,
        stopped: bool,
    ) -> Vec<Option<OrbState>> {
        let (failed, current) = super::steps_shown(phase, reached, stopped);
        (0..4)
            .map(|index| super::step_state(index, current, failed))
            .collect()
    }

    #[test]
    fn setup_steps_check_what_finished_cross_where_it_stopped_and_keep_their_place() {
        use super::SetupPhase as P;
        let (done, now, failed) = (
            Some(OrbState::Updated),
            Some(OrbState::Updating),
            Some(OrbState::UpdateFailed),
        );
        assert_eq!(orbs(Some(P::Installing), 2, false), [done, done, now, None]);
        assert_eq!(orbs(Some(P::Failed), 2, false), [done, done, failed, None]);
        assert_eq!(orbs(None, 0, true), [failed, None, None, None]);
        assert_eq!(orbs(Some(P::Opening), 3, true), [done, done, done, failed]);
        assert_eq!(orbs(Some(P::Unknown), 3, false), [done, done, done, now]);
        assert_eq!(orbs(Some(P::Done), 4, false), [done, done, done, done]);
    }

    #[gpui::test]
    fn the_machine_modal_lift_settles_and_restarts(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let page = cx.new(|cx| super::MachinesPage::new(fixture.machine.clone(), cx));
        page.update(cx, |page, cx| {
            page.confirm = Some(super::Removal::Service(super::LocalAction::Restart));
            cx.notify();
        });
        crate::objective_editor::tests::assert_owner_lift(page, "connection-confirm", 0.85, cx);
    }

    #[gpui::test]
    fn service_confirmation_does_not_call_unread_or_failed_status_idle(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let (page, cx) =
            cx.add_window_view(|_, cx| super::MachinesPage::new(fixture.machine.clone(), cx));
        page.update(cx, |page, cx| {
            page.detail_feeds.clear();
            page.confirm = Some(super::Removal::Service(super::LocalAction::Restart));
            page.status = None;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("service-running-unavailable").is_some());
        page.update(cx, |page, cx| {
            page.status = Some(BackendStatus {
                state: BackendState::Running,
                boot_id: "synthetic".into(),
                started_at: 0,
                running: RunningWork::default(),
                update_reserved: false,
                name: None,
                icon: None,
                storage: None,
            });
            page.stream_errors.remove("Backend status");
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("service-running-unavailable").is_none());
        page.update(cx, |page, cx| {
            page.stream_errors
                .insert("Backend status", "Synthetic read failure".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("service-running-unavailable").is_some());
    }
}
