use gpui::{AppContext, Context, Window};

use super::Workspace;
use crate::project_appearance::background::{BackgroundDialog, Close};

impl Workspace {
    pub(super) fn project_identity_requests(&self, cx: &mut Context<Self>) {
        let writes = crate::project_appearance::metadata::writes(cx);
        let subscription = cx.subscribe(
            &writes,
            |workspace, _, result: &crate::project_appearance::metadata::WriteResult, cx| {
                if let Err(error) = &result.result {
                    workspace.report(format!(
                        "{} (machine {}, project {})",
                        error, result.machine, result.project_id
                    ));
                    cx.notify();
                }
            },
        );
        cx.on_release(move |_, _| drop(subscription)).detach();
    }

    pub fn open_project_background(
        &mut self,
        project: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = cx.new(|cx| BackgroundDialog::new(project, name, cx));
        let overlays = self.overlays.clone();
        let subscription = cx.subscribe(&dialog, move |_, _, _: &Close, cx| {
            overlays.update(cx, |overlays, cx| {
                overlays.dismiss_top(cx);
            });
        });
        dialog.update(cx, |_, cx| {
            cx.on_release(move |_, _| drop(subscription)).detach()
        });
        dialog.update(cx, |dialog, cx| dialog.focus(window, cx));
        self.overlays
            .update(cx, |overlays, cx| overlays.push(dialog.into(), cx));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn a_failed_project_appearance_write_is_reported_with_its_machine_and_project(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("isolated project menu");
        let runtime = minicode_connection::runtime().expect("disconnected test connection");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let (workspace, cx) = cx.add_window_view(|_, cx| {
            let machines = cx.new(|_| {
                minicode_connection::machines::Machines::new(
                    runtime.handle().clone(),
                    crate::app::client_options(),
                )
            });
            Workspace::new(
                Some(crate::machine::Machine {
                    machines,
                    id: minicode_connection::machines::MachineId::local(),
                }),
                crate::device::DeviceSettings::load(root.path()),
                None,
                None,
                false,
                cx,
            )
        });
        cx.run_until_parked();
        workspace.update(cx, |workspace, cx| {
            let writes = crate::project_appearance::metadata::writes(cx);
            writes.update(cx, |writes, cx| {
                writes.save(
                    workspace.machine.clone().expect("local target"),
                    crate::project_appearance::metadata::rename("p".into(), "Renamed"),
                    cx,
                )
            });
        });
        cx.run_until_parked();
        assert!(
            workspace.read_with(cx, |workspace, _| workspace.problems.iter().any(
                |problem| problem.starts_with("Saving project appearance failed:")
                    && problem.contains("project p")
            ))
        );
    }
}
