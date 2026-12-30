use super::*;

impl SettingsView {
    pub(crate) fn capture_connections(&mut self, fixture: &str, cx: &mut Context<Self>) {
        let kind = fixture.split(',').find(|part| {
            part.starts_with("pair-")
                || *part == "paired"
                || part.starts_with("add-")
                || part.starts_with("confirm-")
                || part.starts_with("edit-")
                || part.starts_with("connect-")
                || *part == "ssh-setup"
                || *part == "allow-agents"
        });
        if let Some(panel) = self.panel.clone()
            && let Ok(page) = panel.downcast::<MachinesPage>()
        {
            page.update(cx, |page, cx| {
                page.capture_topology(cx);
                if let Some(hub) = fixture
                    .split(',')
                    .find(|part| crate::settings::machines::HUB_FIXTURES.contains(part))
                {
                    page.capture_hub(hub, cx);
                }
            });
        }
        let Some(kind) = kind else { return };
        if kind.starts_with("pair-") || kind == "paired" {
            self.select("pair".into(), cx);
            if let Some(dialog) = &self.pair {
                dialog.update(cx, |dialog, cx| dialog.capture_fixture(kind, cx));
            }
        } else if let Some(panel) = self.panel.clone()
            && let Ok(page) = panel.downcast::<MachinesPage>()
        {
            page.update(cx, |page, cx| page.capture_dialog(kind, cx));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    #[ignore = "off-screen Metal capture with a synthetic mock host; SETTINGS_KIT_CAPTURE_OUT names the output directory"]
    fn capture_synthetic_connection_labels() {
        let out = std::path::PathBuf::from(
            std::env::var("SETTINGS_KIT_CAPTURE_OUT").expect("capture output directory"),
        );
        std::fs::create_dir_all(&out).expect("capture directory");
        let (mut capture, view, _root, _server, _runtime) =
            crate::settings::remaining::kit_captures::capture_window(|machine, cx| {
                let runtime = cx
                    .global::<crate::settings::runtime::SettingsRuntime>()
                    .clone();
                SettingsView::new(
                    vec![SettingsTarget {
                        name: "This Mac".into(),
                        machine,
                    }],
                    runtime.store,
                    runtime.shortcuts,
                    cx,
                )
            });
        for (fixture, name) in [
            ("running,mixed,devices", "synthetic-ssh-refused"),
            ("running,mixed,devices,add-ssh", "synthetic-add-ssh"),
            (
                "running,mixed,devices,allow-agents",
                "synthetic-allow-agents",
            ),
            ("running,mixed,devices,paired", "synthetic-paired-device"),
        ] {
            capture.app().update(|cx| {
                view.update(cx, |view, cx| {
                    view.select("machines".into(), cx);
                    view.capture_connections(fixture, cx);
                    if name == "synthetic-ssh-refused" {
                        let page = view
                            .panel
                            .clone()
                            .expect("Connections panel")
                            .downcast::<MachinesPage>()
                            .expect("MachinesPage");
                        page.update(cx, |page, cx| page.capture_refused_ssh(cx));
                    }
                });
            });
            if name != "synthetic-ssh-refused" {
                capture
                    .replay(
                        name,
                        vec![minicode_launch::Action::Wait(
                            minicode_ui::locator::Find::Id("dialog".into()),
                        )],
                    )
                    .expect("sample dialog is drawn");
            }
            capture.save_png(&out.join(format!("{name}.png")));
        }
    }

    #[gpui::test]
    fn the_capture_targets_name_the_filter_and_each_provider_path(cx: &mut TestAppContext) {
        let fixture = crate::settings::flow_tests::Fixture::new(cx);
        cx.update(minicode_ui::locator::start_locating);
        let (view, cx) = cx.add_window_view(|_, cx| {
            let runtime = cx
                .global::<crate::settings::runtime::SettingsRuntime>()
                .clone();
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
        for (page, label) in [
            ("keybindings", "Filter keybindings"),
            ("clis", "Claude Code CLI path"),
        ] {
            view.update(cx, |view, cx| view.select(page.into(), cx));
            cx.run_until_parked();
            assert!(
                minicode_launch::testing::locate(
                    cx,
                    &minicode_ui::locator::Find::Label(label.into()),
                    None
                )
                .is_some(),
                "the {page} target names its actual control"
            );
        }
    }

    #[gpui::test]
    fn connection_fixture_dialogs_mount_their_real_views(cx: &mut TestAppContext) {
        let fixture = crate::settings::flow_tests::Fixture::new(cx);
        cx.update(minicode_ui::locator::start_locating);
        let (view, cx) = cx.add_window_view(|_, cx| {
            let runtime = cx
                .global::<crate::settings::runtime::SettingsRuntime>()
                .clone();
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
        for kind in [
            "pair-address",
            "pair-error",
            "pair-code",
            "pair-expired",
            "paired",
            "add-ssh",
            "ssh-setup",
            "allow-agents",
            "confirm-restart",
            "confirm-stop",
            "confirm-update",
            "confirm-disconnect-device",
            "confirm-disconnect-machine",
            "edit-machine",
            "edit-hub",
            "connect-ssh",
        ] {
            view.update(cx, |view, cx| {
                view.select("machines".into(), cx);
                view.capture_connections(&format!("running,mixed,devices,{kind}"), cx);
            });
            cx.run_until_parked();
            assert!(
                minicode_launch::testing::locate(
                    cx,
                    &minicode_ui::locator::Find::Id("dialog".into()),
                    None
                )
                .is_some(),
                "{kind} has an actual dialog"
            );
        }
    }

    #[gpui::test]
    fn the_mixed_connections_fixture_does_not_require_a_dialog_to_load_its_machines(
        cx: &mut TestAppContext,
    ) {
        let fixture = crate::settings::flow_tests::Fixture::new(cx);
        let view = cx.new(|cx| {
            let runtime = cx
                .global::<crate::settings::runtime::SettingsRuntime>()
                .clone();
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
            view.select("machines".into(), cx);
            view.capture_connections("running,mixed,devices", cx);
        });
        view.read_with(cx, |view, cx| {
            let panel = view
                .panel
                .clone()
                .expect("Connections panel")
                .downcast::<MachinesPage>()
                .expect("MachinesPage");
            let page = panel.read(cx);
            assert_eq!(page.machines.len(), 3);
            let workshop = page
                .machines
                .iter()
                .find(|machine| machine.name == "Workshop server")
                .expect("sample SSH machine");
            assert_eq!(workshop.ssh.target, "alex@192.0.2.40");
            assert!(page.machines.iter().any(|machine| machine.name == "Lab Pi"));
        });
    }
}
