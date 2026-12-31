use gpui::{AppContext, Context, Focusable, Window};

use crate::settings::runtime::SettingsRuntime;
use crate::settings::view::{Dismiss, SettingsTarget, SettingsView};
use crate::shortcuts::Invoke;

use super::Workspace;
use super::tabs::ComposerKeys;
#[cfg(test)]
#[path = "settings_history_tests.rs"]
mod history_tests;
#[path = "../settings/remaining/workspace.rs"]
mod remaining;

impl Workspace {
    pub(super) fn settings_requests(&mut self, cx: &mut Context<Self>) {
        if let Some(problem) = cx
            .try_global::<SettingsRuntime>()
            .and_then(|runtime| runtime.problem.clone())
        {
            self.problems.push(problem);
            cx.notify();
        }
        let (Some(machine), Some(runtime)) = (
            self.machine.clone(),
            cx.try_global::<SettingsRuntime>().cloned(),
        ) else {
            return;
        };
        let prompts = runtime.prompts.downgrade();
        let id = machine.id.clone();
        machine.machines.update(cx, |machines, cx| {
            machines
                .on_client_request::<minicode_connection::minicode_protocol::remote::SshPrompt>(
                    id,
                    move |params, context, cx| {
                        let question = crate::settings::ssh_prompts::SshQuestion {
                            request_id: context.request_id,
                            params,
                        };
                        match prompts.update(cx, |prompts, cx| {
                            prompts.ask(question, context.expires_at, cx)
                        }) {
                            Ok(receiver) => cx.spawn(async move |_| {
                                receiver.await.unwrap_or_else(|_| {
                                    Err(minicode_connection::minicode_protocol::WireError::new(
                                    minicode_connection::minicode_protocol::ErrorCode::Cancelled,
                                    "SSH dialog closed",
                                ))
                                })
                            }),
                            Err(_) => gpui::Task::ready(Err(
                                minicode_connection::minicode_protocol::WireError::new(
                                    minicode_connection::minicode_protocol::ErrorCode::Cancelled,
                                    "SSH window closed",
                                ),
                            )),
                        }
                    },
                    cx,
                )
                .detach();
        });
    }

    pub fn open_settings_page(
        &mut self,
        page: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings(window, cx);
        if let Some(view) = &self.settings_view {
            view.update(cx, |view, cx| view.select(page.into(), cx));
        }
    }

    fn settings_project(
        &self,
        cx: &gpui::App,
    ) -> Option<(minicode_connection::machines::MachineId, String)> {
        self.tree_root(cx).map(|path| {
            let (env, cwd) = crate::scope::host_path(&path);
            (
                env.map(minicode_connection::machines::MachineId)
                    .unwrap_or_else(minicode_connection::machines::MachineId::local),
                cwd,
            )
        })
    }

    fn settings_targets(&self) -> Vec<SettingsTarget> {
        let mut targets = Vec::new();
        if let Some(machine) = self.machine.clone() {
            targets.push(SettingsTarget {
                name: self.local_name.clone().unwrap_or_else(|| "This Mac".into()),
                machine,
            });
        }
        for row in &self.machine_rows {
            let machine = self
                .remotes
                .get(&row.environment_id)
                .map(|remote| remote.machine.clone())
                .or_else(|| {
                    self.machine.as_ref().map(|local| crate::machine::Machine {
                        machines: local.machines.clone(),
                        id: minicode_connection::machines::MachineId(row.environment_id.clone()),
                    })
                });
            if let Some(machine) = machine {
                targets.push(SettingsTarget {
                    name: self.identity_name(Some(&row.environment_id), &row.name, false),
                    machine,
                });
            }
        }
        targets
    }

    pub(super) fn open_settings_with(
        &mut self,
        targets: Vec<SettingsTarget>,
        select_machine: bool,
        configure: impl FnOnce(&mut SettingsView, &mut Context<SettingsView>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = self.settings_project(cx);
        if let Some(view) = &self.settings_view {
            view.update(cx, |view, cx| {
                view.set_project(project, cx);
                configure(view, cx);
            });
            window.focus(&view.focus_handle(cx), cx);
            return;
        }
        let Some(runtime) = cx.try_global::<SettingsRuntime>().cloned() else {
            self.problems
                .push("Settings were not initialized for this window".into());
            cx.notify();
            return;
        };
        let history = cx.weak_entity();
        let glass = self.glass;
        let view = cx.new(|cx| {
            let mut view = SettingsView::new(targets, runtime.store, runtime.shortcuts, cx);
            view.set_history(history);
            view.glass = glass;
            view.set_project(project, cx);
            configure(&mut view, cx);
            view
        });
        self.configure_remaining(&view, select_machine, cx);
        let return_focus = window.focused(cx);
        cx.subscribe_in(
            &view,
            window,
            move |workspace, _, _: &Dismiss, window, cx| {
                workspace.settings_view = None;
                workspace.sync_jobs_preview_visibility(cx);
                if let Some(focus) = &return_focus {
                    window.focus(focus, cx);
                } else if let Some(view) = &workspace.open {
                    window.focus(&view.read(cx).composer().focus_handle(cx), cx);
                }
                cx.notify();
            },
        )
        .detach();
        window.focus(&view.focus_handle(cx), cx);
        self.settings_view = Some(view);
        self.sync_jobs_preview_visibility(cx);
        cx.notify();
        if let Some(problem) = runtime.problem {
            self.problems.push(problem);
        }
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.settings_targets();
        self.open_settings_with(targets, true, |_, _| {}, window, cx);
    }

    pub(super) fn settings_shortcut(
        &mut self,
        action: &Invoke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action.command.as_str() {
            command if command.starts_with("Tab: Activate ") && command != "Tab: Activate Last" => {
                if let Some(index) = command
                    .strip_prefix("Tab: Activate ")
                    .and_then(|digit| digit.parse::<usize>().ok())
                    .and_then(|digit| digit.checked_sub(1))
                    && let Some(id) = self.strip_tabs().get(index).map(|tab| tab.id.clone())
                {
                    self.select_tab(&id, window, cx);
                }
            }
            "App: Search" => self.toggle_search(window, cx),
            "Session: Archive"
            | "Session: Previous in Current Tab"
            | "Session: Next in Current Tab"
            | "Project: Previous"
            | "Project: Next" => {
                let composer = if action.command == "Session: Archive" {
                    ComposerKeys::Always
                } else {
                    ComposerKeys::WhenEmpty
                };
                if !self.workspace_keys_free(composer, window, cx) {
                    cx.propagate();
                    return;
                }
                match action.command.as_str() {
                    "Session: Archive" => self.archive_focused_session(window, cx),
                    "Session: Previous in Current Tab" => self.step_session(-1, window, cx),
                    "Session: Next in Current Tab" => self.step_session(1, window, cx),
                    "Project: Previous" => self.step_project(-1, window, cx),
                    _ => self.step_project(1, window, cx),
                }
            }
            "App: Go to File" => self.open_palette(crate::palette::Mode::Files, window, cx),
            "App: Command Palette" => self.open_palette(crate::palette::Mode::Commands, window, cx),
            "App: Find in Files" => self.find_in_files(window, cx),
            "Tab: Back" => self.rail_back(window, cx),
            "Tab: Forward" => self.rail_forward(window, cx),
            "Tab: Close" => {
                if let Some(file_id) = self.focused_dock_terminal(window, cx) {
                    self.terminals
                        .update(cx, |terminals, cx| terminals.close(&file_id, window, cx));
                } else if let Some(id) = self.decks.active_id().map(str::to_owned) {
                    self.close_tab(&id, window, cx);
                }
            }
            "Tab: Close All" | "Tab: Close Others" => {
                let all = action.command == "Tab: Close All";
                let ids = self
                    .strip_tabs()
                    .into_iter()
                    .filter(|tab| all || Some(tab.id.as_str()) != self.decks.active_id())
                    .map(|tab| tab.id.clone())
                    .collect();
                self.close_tabs(ids, window, cx);
            }
            "Tab: Next"
            | "Tab: Cycle Next"
            | "Tab: Previous"
            | "Tab: Cycle Previous"
            | "Tab: Activate Last" => {
                let tabs = self.strip_tabs();
                if !tabs.is_empty() {
                    let at = tabs
                        .iter()
                        .position(|tab| Some(tab.id.as_str()) == self.decks.active_id())
                        .unwrap_or(0);
                    let next = if action.command == "Tab: Activate Last" {
                        tabs.len() - 1
                    } else if action.command.contains("Previous") {
                        (at + tabs.len() - 1) % tabs.len()
                    } else {
                        (at + 1) % tabs.len()
                    };
                    let id = tabs[next].id.clone();
                    self.select_tab(&id, window, cx);
                }
            }
            "App: Settings" => self.open_settings(window, cx),
            "App: Open Project" => self.pick_local_projects(window, cx),
            "App: New Session" | "Session: New" => self.new_session(None, window, cx),
            "View: Zoom In" | "View: Zoom Out" | "View: Reset Zoom" => {
                if let Some(runtime) = cx.try_global::<SettingsRuntime>().cloned() {
                    match crate::settings::appearance::Preferences::load(&runtime.store.borrow()) {
                        Ok(mut prefs) => {
                            prefs.ui_scale = match action.command.as_str() {
                                "View: Zoom In" => crate::settings::appearance::normalize_scale(
                                    prefs.ui_scale + 0.1,
                                ),
                                "View: Zoom Out" => crate::settings::appearance::normalize_scale(
                                    prefs.ui_scale - 0.1,
                                ),
                                _ => 1.,
                            };
                            match prefs.save(&mut runtime.store.borrow_mut()) {
                                Ok(()) => prefs.apply(cx),
                                Err(error) => self.problems.push(error),
                            }
                        }
                        Err(error) => self.problems.push(error),
                    }
                }
            }
            "App: Quick Composer" => crate::quick_composer::panel::toggle(cx),
            command if command.starts_with("Editor: ") || command.starts_with("Search: ") => {
                cx.propagate()
            }
            other => {
                self.report(format!("{other} has no handler"));
                cx.notify();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Workspace;
    use gpui::{TestAppContext, px};

    fn check_active_project(cx: &mut TestAppContext, remote: bool) {
        use gpui::AppContext;
        let root = tempfile::tempdir().expect("isolated active-project settings");
        let runtime = minicode_connection::runtime().expect("synthetic connection runtime");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let (workspace, cx) = cx.add_window_view(|_, cx| {
            let machines = cx.new(|_| minicode_connection::machines::Machines::new(runtime.handle().clone(), crate::app::client_options()));
            let mut workspace = Workspace::new(Some(crate::machine::Machine { machines, id: minicode_connection::machines::MachineId::local() }), crate::device::DeviceSettings::load(root.path()), None, None, false, cx);
            let scope = crate::scope::Scope { env: remote.then(|| "remote-env".into()) };
            workspace.sessions.set_projects(scope.env.as_deref(), ["first", "active"].into_iter().map(|name| crate::sessions::ProjectRef { id: scope.id(name), cwd: scope.path(&format!("/synthetic/{name}")), listed: true, look: Default::default() }).collect());
            if remote {
                workspace.machine_rows = serde_json::from_value(serde_json::json!([{ "id": "ssh-1", "name": "Synthetic remote", "ssh": { "target": "synthetic@invalid" }, "environmentId": "remote-env", "target": "linux-x64", "createdAt": 0, "connection": "disconnected" }])).expect("synthetic saved machine");
            }
            let mut file = minicode_app_client::rules::workspace_tabs::new_file_tab("active-file".into(), &scope.path("/synthetic/worktree/file.rs"), &scope.path("/synthetic/worktree"), false, None, None);
            file.project_cwd = Some(scope.path("/synthetic/active"));
            workspace.decks.open_file(file, true);
            workspace
        });
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_settings(window, cx)
        });
        let project = workspace.read_with(cx, |workspace, cx| {
            workspace
                .settings_view
                .as_ref()
                .expect("settings opened")
                .read(cx)
                .project_cwd()
                .map(str::to_owned)
        });
        assert_eq!(project.as_deref(), Some("/synthetic/active"));
    }

    #[gpui::test]
    fn settings_receives_the_active_project_root_instead_of_the_worktree_or_first_project(
        cx: &mut TestAppContext,
    ) {
        check_active_project(cx, false);
    }

    #[gpui::test]
    fn settings_receives_the_active_remote_project_on_its_own_machine(cx: &mut TestAppContext) {
        check_active_project(cx, true);
    }

    #[gpui::test]
    fn every_registered_command_has_a_workspace_handler_or_its_surface(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("isolated command dispatch");
        let (workspace, cx) = cx.add_window_view(|_, cx| {
            Workspace::new(
                None,
                crate::device::DeviceSettings::load(root.path()),
                None,
                None,
                false,
                cx,
            )
        });
        let opens_windows = ["App: New Window", "View: Reload"];
        for command in crate::shortcuts::ACTIONS
            .iter()
            .filter(|command| !opens_windows.contains(command))
        {
            let command = command.replace("1–8", "1");
            workspace.update_in(cx, |workspace, window, cx| {
                workspace.invoke(&crate::shortcuts::Invoke { command }, window, cx)
            });
        }
        cx.run_until_parked();
        let unhandled: Vec<String> = workspace.read_with(cx, |workspace, _| {
            workspace
                .problems
                .iter()
                .filter(|problem| {
                    problem.ends_with("has no handler") || problem.contains("not in this build")
                })
                .cloned()
                .collect()
        });
        assert!(unhandled.is_empty(), "{unhandled:?}");
    }

    #[gpui::test]
    fn settings_replaces_the_workspace_body_instead_of_covering_it_with_a_modal(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("isolated main-surface settings");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let (workspace, cx) = cx.add_window_view(|_, cx| {
            Workspace::new(
                None,
                crate::device::DeviceSettings::load(root.path()),
                None,
                None,
                false,
                cx,
            )
        });
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_settings(window, cx)
        });
        cx.run_until_parked();
        let bounds = cx
            .debug_bounds("settings")
            .expect("the settings main surface");
        assert_eq!(bounds.origin.x, px(0.));
        assert!(bounds.size.width > px(200.));
        let first = workspace.read_with(cx, |workspace, _| {
            workspace
                .settings_view
                .as_ref()
                .expect("settings")
                .entity_id()
        });
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_settings(window, cx)
        });
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace
                .settings_view
                .as_ref()
                .expect("same settings")
                .entity_id()),
            first
        );
    }

    #[gpui::test]
    fn an_ssh_machine_with_the_reserved_environment_never_stands_in_for_this_computer(
        cx: &mut TestAppContext,
    ) {
        let fixture = crate::settings::flow_tests::Fixture::new(cx);
        let row = |environment: &str| {
            serde_json::from_value(serde_json::json!({
                "id": environment, "name": "Namesake", "ssh": { "target": "synthetic@invalid" },
                "environmentId": environment, "target": "linux-x64", "createdAt": 0,
                "connection": "connected"
            }))
            .expect("a synthetic SSH machine")
        };
        let targets = fixture.workspace().update(cx, |workspace, cx| {
            workspace.set_machines(vec![row("local"), row("mock-remote")], cx);
            assert!(workspace.machine_of(Some("local")).is_none());
            workspace.settings_targets()
        });
        let ids: Vec<_> = targets.iter().map(|target| &target.machine.id.0).collect();
        assert_eq!(ids, ["local", "mock-remote"]);
        assert_ne!(targets[0].name, "Namesake");
        fixture.machine.machines.read_with(cx, |machines, _| {
            assert!(machines.leads_to_its_machine(&fixture.machine.id));
            assert!(machines.bridged(&fixture.machine.id).is_none());
        });
    }
}
