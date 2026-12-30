use gpui::{App, AppContext, Context, Window};
use minicode_launch::{Screenshot, capture_when_sized, parity_state, replay_then};
use minicode_ui::screenshot;

use super::{Restore, Workspace, capture_failed, snapshot};

fn desktop_ports(cx: &mut gpui::App) {
    use std::sync::Arc;
    cx.set_global(minicode_files::desktop_os::DesktopOs {
        copy_file: Arc::new(|_| {
            Err("Screenshot fixtures cannot copy files to the clipboard".into())
        }),
        list_editors: Arc::new(Vec::new),
        open_editor: Arc::new(|_, _| {
            Err("Screenshot fixtures cannot launch external editors".into())
        }),
    });
}

fn parameter<'a>(url: &'a str, name: &str) -> Option<&'a str> {
    url.split(['?', '&']).find_map(|part| {
        part.split_once('=')
            .filter(|(key, _)| *key == name)
            .map(|(_, value)| value)
    })
}

fn settings_page(view: &str) -> Option<&'static str> {
    Some(
        match view
            .strip_prefix("settings-")
            .and_then(|page| page.strip_suffix("-demo"))
            .unwrap_or(view)
        {
            "general" => "general",
            "permissions" => "permissions",
            "appearance" => "appearance",
            "keybindings" => "keybindings",
            "chat" => "chat",
            "accounts" | "accounts-demo" => "accounts",
            "providers" => "clis",
            "connections" | "connections-demo" | "machines-offline-stress" => "machines",
            "mcp" | "mcp-demo" => "mcp",
            "skills" | "skills-demo" => "skills",
            "inbox" => "inbox",
            "archive" => "archive",
            "worktrees" | "worktrees-demo" => "worktrees",
            _ => return None,
        },
    )
}

pub(super) type Staged = Box<dyn FnOnce(&mut Window, &mut App)>;

impl Workspace {
    pub fn replay_session(
        &self,
        cx: &App,
    ) -> Option<minicode_connection::minicode_protocol::sessions::HostSession> {
        self.decks
            .active_session()
            .and_then(|id| self.views.get(id))
            .and_then(|view| view.0.read(cx).live().value())
            .cloned()
    }

    pub fn replay_can_send(&self, cx: &App) -> bool {
        if let Some(draft) = self.new_session_draft() {
            return draft.read(cx).start().is_some();
        }
        self.decks
            .active_session()
            .and_then(|id| self.views.get(id))
            .is_some_and(|view| {
                let composer = view.0.read(cx).composer().read(cx);
                !composer.locked()
                    && composer.primary_action(cx)
                        == minicode_app_client::rules::composer_action::ComposerPrimaryAction::Send
            })
    }

    pub fn replay_list_ready(&self) -> bool {
        self.sessions.is_loaded() && self.restore == Restore::Applied
    }

    pub fn when_staged(&mut self, then: impl FnOnce(&mut Window, &mut App) + 'static) {
        self.staged = Some(Box::new(then));
    }

    pub(super) fn capture_document(&mut self, value: &serde_json::Value) {
        if self.capture.is_none() {
            return;
        }
        let encoded = value.to_string();
        let Some(parsed) = snapshot::parse(&encoded) else {
            return;
        };
        if let Err(error) = self.settings.set(snapshot::KEY, &encoded) {
            capture_failed(&format!(
                "cannot stage the mock workspace document: {error}"
            ));
        }
        let restored = snapshot::from_snapshot(parsed);
        if restored.decks.active_id().is_some() {
            self.decks = restored.decks;
        }
        self.saved_tabs = restored.saved_tabs;
        self.pending_stubs = restored.stubs;
    }

    pub(super) fn capture_when_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sessions.is_loaded() || self.restore != Restore::Applied {
            return;
        }
        let Some(shot) = self.capture.take() else {
            return;
        };
        cx.defer_in(window, move |workspace, window, cx| {
            workspace.capture_stage(shot, window, cx)
        });
    }

    fn capture_stage(&mut self, shot: Screenshot, window: &mut Window, cx: &mut Context<Self>) {
        desktop_ports(cx);
        let Screenshot {
            state,
            out,
            actions,
        } = shot;
        let plan = parity_state(&state).unwrap_or_else(|error| capture_failed(&error));
        if plan.actions.iter().any(|action| {
            matches!(action,
            minicode_launch::parity::Action::Click(minicode_ui::locator::Find::Label(label))
            if label.starts_with("Project "))
        }) {
            self.narrow.sort = minicode_app_client::rules::navigator::SessionSort::Project;
            self.layout.rail_open = true;
        }
        let view = parameter(&plan.url, "view").unwrap_or_default();
        if plan.url.starts_with("/quick-composer.html") {
            self.capture_quick(&plan.url, window, cx);
        } else if let Some(page) = settings_page(view) {
            self.open_settings_page(page, window, cx);
            if page == "machines"
                && let Some(fixture) = parameter(&plan.url, "fixture")
                && let Some(settings) = &self.settings_view
            {
                settings.update(cx, |settings, cx| settings.capture_connections(fixture, cx));
            }
        } else {
            match view {
                "remote-session-demo" => {
                    let row = self
                        .sessions
                        .projects()
                        .iter()
                        .find(|project| project.env.is_some())
                        .and_then(|project| project.rows.first())
                        .cloned()
                        .unwrap_or_else(|| {
                            capture_failed("the remote capture needs its mock session index")
                        });
                    self.open(&row, window, cx);
                }
                "notes-demo" => self.open_notes(window, cx),
                "automations-demo" => self.open_automations(None, window, cx),
                "inbox-demo" | "inbox-item-demo" | "inbox-errors-stress" => {
                    self.open_inbox(window, cx)
                }
                "rail-icons" | "rail-icons-demo" | "home-draft-demo" => {
                    self.layout.rail_open = false
                }
                "sidebar-explorer-demo"
                | "files-tree-demo"
                | "files-editor-demo"
                | "files-stress" => self.show_panel(crate::rail::Sidebar::Explorer, window, cx),
                "sidebar-changes-demo" | "git-changes-demo" | "git-diff-demo" => {
                    self.show_panel(crate::rail::Sidebar::Changes, window, cx)
                }
                "git-history-demo" => self.show_panel(crate::rail::Sidebar::History, window, cx),
                _ => {}
            }
        }
        cx.notify();
        let staged = self.staged.take();
        window.defer(cx, move |window, cx| {
            replay_then(window, cx, state, actions, move |result, window, cx| {
                if let Err(failure) = result {
                    minicode_launch::capture_replay_failure(window, cx, &out, failure);
                }
                match staged {
                    Some(staged) => staged(window, cx),
                    None => {
                        capture_when_sized(window, move |window, cx| {
                            match screenshot::save_png(window, &out) {
                                Ok(()) => cx.quit(),
                                Err(error) => capture_failed(&error.to_string()),
                            }
                        })
                    }
                }
            });
        });
    }

    fn capture_quick(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if parameter(url, "popup") == Some("git") {
            let machine = self
                .machine
                .clone()
                .unwrap_or_else(|| capture_failed("the git popup fixture needs its mock machine"));
            let cwd = self
                .sessions
                .projects()
                .iter()
                .find(|project| project.env.is_none())
                .map(|project| project.cwd.clone())
                .unwrap_or_else(|| capture_failed("the git popup fixture needs a demo project"));
            let popup = cx.new(|cx| {
                crate::quick_composer::git_popup::QuickGit::new(
                    crate::quick_composer::workspace::GitKind::Workspace,
                    machine,
                    cwd,
                    crate::quick_composer::workspace::QuickWorkspace::default(),
                    window,
                    cx,
                )
            });
            self.capture_surface = Some(popup.into());
        } else {
            let composer = crate::quick_composer::panel::composer(cx).unwrap_or_else(|| {
                capture_failed("the Quick Composer was not installed for this window")
            });
            let showing = composer.clone();
            cx.defer(move |cx| showing.update(cx, |composer, cx| composer.shown(cx)));
            let focused = composer.clone();
            window.defer(cx, move |window, cx| {
                focused.update(cx, |composer, cx| composer.focus_prompt(window, cx))
            });
            self.capture_surface = Some(composer.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_remote_capture_opens_the_remote_world_instead_of_the_home_draft(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::scope::Scope;
        use crate::sessions::{ProjectLook, ProjectRef};
        use minicode_connection::minicode_protocol::sessions::SessionsListSnapshot;
        let (workspace, cx, _root) = super::super::narrow::tests::open(cx);
        let remote = Scope {
            env: Some("mock-remote".into()),
        };
        let id = workspace.update(cx, |workspace, _| {
            let local = workspace.sessions.rows().next().expect("local row").clone();
            let row = remote.summary(local);
            let id = row.id.clone();
            workspace.sessions.set_projects(
                Some("mock-remote"),
                vec![ProjectRef {
                    id: row.project_id.clone(),
                    cwd: row.cwd.clone(),
                    listed: true,
                    look: ProjectLook::default(),
                }],
            );
            workspace
                .sessions
                .apply_snapshot(
                    &row.project_id.clone(),
                    SessionsListSnapshot::List(vec![row]),
                )
                .expect("remote list");
            id
        });
        workspace.update_in(cx, |workspace, window, cx| {
            for state in [
                "minicode-view-session-demo",
                "minicode-view-remote-session-demo",
            ] {
                workspace.when_staged(|_, _| {});
                workspace.capture_stage(
                    Screenshot {
                        state: state.into(),
                        out: std::path::PathBuf::new(),
                        actions: Vec::new(),
                    },
                    window,
                    cx,
                );
                if state == "minicode-view-session-demo" {
                    assert_ne!(
                        workspace.decks.active_session(),
                        Some(id.as_str()),
                        "a local scene must not activate the remote session"
                    );
                }
            }
            assert_eq!(
                workspace.decks.active_session(),
                Some(id.as_str()),
                "the remote scene must activate its real listed session"
            );
        });
    }

    #[gpui::test]
    fn screenshot_desktop_ports_are_the_browser_fixture_not_native_discovery(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            desktop_ports(cx);
            let ports = minicode_files::desktop_os::DesktopOs::of(cx);
            assert!((ports.list_editors)().is_empty());
            assert!((ports.copy_file)(std::path::Path::new("/synthetic/file")).is_err());
            assert!(
                (ports.open_editor)("zed", std::path::Path::new("/synthetic/project")).is_err()
            );
        });
    }

    #[gpui::test]
    fn a_clicked_project_opens_its_context_menu_from_the_keyboard(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            minicode_ui::locator::start_locating(cx);
            cx.set_global(minicode_files::desktop_os::DesktopOs {
                copy_file: std::sync::Arc::new(|_| panic!("the capture test never copies a file")),
                list_editors: std::sync::Arc::new(Vec::new),
                open_editor: std::sync::Arc::new(|_, _| {
                    panic!("the capture test never opens an editor")
                }),
            });
        });
        let (workspace, cx, _root) = super::super::narrow::tests::open_explorer(cx);
        workspace.update(cx, |workspace, cx| {
            workspace.narrow.sort = minicode_app_client::rules::navigator::SessionSort::Project;
            cx.notify();
        });
        cx.run_until_parked();
        let row = cx
            .read(|cx| {
                minicode_ui::locator::find(
                    minicode_ui::locator::located(cx),
                    &minicode_ui::locator::Find::Label("Project p".into()),
                    Some(minicode_ui::locator::Target::Press),
                )
                .cloned()
            })
            .expect("the synthetic project card");
        cx.update(|window, cx| minicode_ui::locator::press(&row, window, cx));
        cx.simulate_keystrokes("shift-f10");
        cx.run_until_parked();
        assert!(workspace.read_with(cx, |workspace, _| matches!(
            workspace.projects_ui.menu,
            Some(super::super::project_rail::RailMenu::Project { .. })
        )));
    }

    #[gpui::test]
    fn the_standalone_composer_reads_its_workspace_after_staging_finishes(
        cx: &mut gpui::TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("isolated composer capture");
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
        cx.update(|_, cx| {
            super::super::quick_composer::install_quick_composer(&workspace, false, cx)
        });
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.capture_quick("/quick-composer.html", window, cx)
        });
        cx.run_until_parked();
        assert!(workspace.read_with(cx, |workspace, _| workspace.capture_surface.is_some()));
        assert!(cx.read(|cx| crate::quick_composer::panel::composer(cx).is_some()));
    }

    #[test]
    fn react_boot_settings_sections_use_the_native_page_ids() {
        assert_eq!(settings_page("settings-providers-demo"), Some("clis"));
        assert_eq!(settings_page("settings-connections-demo"), Some("machines"));
        assert_eq!(settings_page("connections-demo"), Some("machines"));
        assert_eq!(settings_page("inbox-demo"), None);
        assert_eq!(settings_page("settings-inbox-demo"), Some("inbox"));
        assert_eq!(
            parameter("/?scenario=demo&view=notes-demo", "view"),
            Some("notes-demo")
        );
    }
}
