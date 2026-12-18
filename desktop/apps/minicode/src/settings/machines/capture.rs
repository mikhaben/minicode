use super::topology::AddKind;
use super::*;

impl MachinesPage {
    pub(crate) fn capture_dialog(&mut self, kind: &str, cx: &mut Context<Self>) {
        self.work = None;
        self.setup_feed = None;
        self.busy = false;
        self.error = None;
        match kind {
            "add-ssh" | "connect-ssh" | "ssh-setup" => {
                self.adding = Some(AddKind::Ssh);
                self.target.update(cx, |field, cx| {
                    field.set_text("alex@build-relay.example.test", cx)
                });
                self.name
                    .update(cx, |field, cx| field.set_text("Build relay", cx));
                self.port.update(cx, |field, cx| field.set_text("22", cx));
                if kind == "ssh-setup" {
                    self.setup_job = Some("capture-setup".into());
                    self.setup_state = Some(SshSetupState {
                        phase: SetupPhase::Installing,
                        message: "Installing the service".into(),
                        machine_id: None,
                        outcome: None,
                        error: None,
                    });
                    self.busy = true;
                }
            }
            "add-link" | "connect-link" | "confirm-link" => {
                self.adding = Some(if kind == "confirm-link" {
                    AddKind::ConfirmLink
                } else {
                    AddKind::Link
                });
                self.link.update(cx, |field, cx| {
                    field.set_text("https://studio-mac.tailnet.example.test/pair#code=Hk2", cx)
                });
            }
            "edit-hub" | "edit-machine" => {
                self.identity_load = None;
                self.editing_machine = true;
                self.identity.update(cx, |field, cx| {
                    field.set_text(
                        if kind == "edit-hub" {
                            "Travel Mac"
                        } else {
                            "Build relay"
                        },
                        cx,
                    )
                });
            }
            "confirm-restart" => self.confirm = Some(Removal::Service(LocalAction::Restart)),
            "confirm-stop" => self.confirm = Some(Removal::Service(LocalAction::Stop)),
            "confirm-update" => {
                self.confirm = Some(Removal::Service(LocalAction::Update { force: false }))
            }
            "confirm-disconnect-device" => self.confirm = Some(Removal::Device("d1".into())),
            "confirm-disconnect-machine" => {
                self.confirm = Some(Removal::DisconnectMachine("m1".into()))
            }
            _ => {}
        }
        cx.notify();
    }
}
