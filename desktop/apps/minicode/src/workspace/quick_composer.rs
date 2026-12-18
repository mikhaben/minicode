use std::rc::Rc;

use gpui::{App, Context, Entity, Focusable, Window};

use super::Workspace;
use crate::listing::project_mark;
use crate::project_picker::project_label;
use crate::quick_composer::launch::RefusedLaunch;
use crate::quick_composer::{LAST_PROJECT_KEY, QuickHost, QuickProject, panel};
use crate::settings::runtime::SettingsRuntime;
use minicode_app_client::rules::workspace_tabs::same_project_path;
use minicode_display::paths::looks_like_project;

impl Workspace {
    fn quick_projects(&self) -> Vec<QuickProject> {
        let mut projects: Vec<_> = self
            .sessions
            .projects()
            .iter()
            .filter(|project| project.listed && looks_like_project(&project.cwd))
            .map(|project| QuickProject {
                env: project.env.clone(),
                id: project.id.clone(),
                cwd: project.cwd.clone(),
                label: project_label(&project.cwd),
                mark: project_mark(project),
            })
            .collect();
        projects.sort_by_key(|project: &QuickProject| {
            self.projects
                .pinned
                .iter()
                .chain(&self.projects.order)
                .position(|path| same_project_path(path, &project.cwd))
                .unwrap_or(usize::MAX)
        });
        projects
    }

    fn open_listed(
        &mut self,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(row) = self
            .sessions
            .rows()
            .find(|row| row.id == session_id)
            .cloned()
        else {
            return false;
        };
        self.open(&row, window, cx);
        true
    }

    pub(super) fn restore_refused_launch(
        &mut self,
        refused: RefusedLaunch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = refused.project.clone();
        let tree = refused
            .workspace
            .tree
            .as_ref()
            .filter(|_| refused.created.is_none())
            .map(|tree| tree.path.clone());
        let Some(draft) = self.open_draft_in(
            project.env.clone(),
            Some(&project.id),
            project.cwd.clone(),
            tree,
            None,
            window,
            cx,
        ) else {
            if let Some(error) = refused.error {
                self.report(error);
                cx.notify();
            }
            return;
        };
        draft.update(cx, |draft, cx| match refused.created.clone() {
            Some(created) => draft.resume_draft(created, refused, cx),
            None => draft.resume_launch(refused, cx),
        });
        let composer = draft.read(cx).composer().clone();
        window.focus(&composer.focus_handle(cx), cx);
    }

    pub(super) fn reveal_listed(
        &mut self,
        session_id: String,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if activate {
            cx.activate(true);
            window.activate_window();
        }
        if self.open_listed(&session_id, window, cx) {
            self.pending_reveal = None;
            return;
        }
        let this = cx.entity();
        self.pending_reveal =
            Some(
                cx.observe_in(&this, window, move |workspace, _, window, cx| {
                    if workspace.open_listed(&session_id, window, cx) {
                        workspace.pending_reveal = None;
                    }
                }),
            );
    }
}

type CurrentWorkspace = Rc<dyn Fn(&App) -> Option<Entity<Workspace>>>;

fn quick_host(workspace: &Entity<Workspace>) -> QuickHost {
    let first = workspace.downgrade();
    let (revealing, restoring) = (first.clone(), first.clone());
    let current: CurrentWorkspace = Rc::new(move |cx| {
        crate::window::current(cx)
            .map(|(_, workspace)| workspace)
            .or_else(|| first.upgrade())
    });
    let (listed, machines, remembering, picking, undoing, holding, noticing) = (
        current.clone(),
        current.clone(),
        current.clone(),
        current.clone(),
        current.clone(),
        current.clone(),
        current.clone(),
    );
    QuickHost {
        worktree_check: Rc::new(move |path, cx| {
            let workspace =
                current(cx).ok_or_else(|| "The workspace is no longer available.".to_owned())?;
            workspace.update(cx, |workspace, cx| {
                if workspace.worktree_held(path, cx) {
                    Err(minicode_app_client::rules::worktree_reservations::REMOVING_MESSAGE.into())
                } else {
                    Ok(())
                }
            })
        }),
        projects: Rc::new(move |cx| {
            listed(cx).map_or_else(Vec::new, |workspace| workspace.read(cx).quick_projects())
        }),
        machine: Rc::new(move |env, cx| machines(cx)?.read(cx).machine_of(env)),
        reveal: Rc::new(move |session_id, cx| {
            crate::window::in_current(Some(&revealing), cx, |workspace, window, cx| {
                workspace.reveal_listed(session_id, true, window, cx)
            })
        }),
        remember: Rc::new(move |cwd, cx| {
            let Some(runtime) = cx.try_global::<SettingsRuntime>().cloned() else {
                return;
            };
            let saved = runtime.store.borrow_mut().set(LAST_PROJECT_KEY, cwd);
            if let Err(error) = saved
                && let Some(workspace) = remembering(cx)
            {
                workspace.update(cx, |workspace, cx| {
                    workspace.report(format!(
                        "Could not remember the quick composer's project: {error}"
                    ));
                    cx.notify();
                });
            }
        }),
        last_project: Rc::new(|cx| {
            let runtime = cx.try_global::<SettingsRuntime>()?;
            let store = runtime.store.borrow();
            store.get(LAST_PROJECT_KEY).map(str::to_owned)
        }),
        capture: Rc::new(panel::capture_screen),
        remember_model: Rc::new(move |choice, cx| {
            if let Some(workspace) = picking(cx) {
                workspace.update(cx, |workspace, cx| workspace.model_picked(choice, cx));
            }
        }),
        undo_window: Rc::new(move |cx| undoing(cx)?.read(cx).undo_window()),
        hold_created: Rc::new(move |create, cx| {
            if let Some(workspace) = holding(cx) {
                workspace.update(cx, |workspace, cx| workspace.hold_created(create, cx));
            }
        }),
        refused: Rc::new(move |refused, cx| {
            crate::window::in_current(Some(&restoring), cx, |workspace, window, cx| {
                workspace.restore_refused_launch(refused, window, cx)
            })
        }),
        send_notice: Rc::new(move |notice, cx| {
            if let Some(workspace) = noticing(cx) {
                workspace.update(cx, |workspace, cx| workspace.show_send_notice(&notice, cx));
            }
        }),
    }
}

pub fn install_quick_composer(workspace: &Entity<Workspace>, global_hotkey: bool, cx: &mut App) {
    panel::install(quick_host(workspace), global_hotkey, cx);
    let Some(store) = cx
        .try_global::<SettingsRuntime>()
        .map(|runtime| runtime.store.clone())
    else {
        return;
    };
    if let Err(problem) = panel::apply_settings(&store, cx) {
        workspace.update(cx, |workspace, cx| {
            workspace.report(problem);
            cx.notify();
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use gpui::{AppContext, TestAppContext, VisualTestContext};
    use minicode_connection::link::ConnectInfo;
    use minicode_connection::machines::Machines;

    use super::*;
    use crate::device::DeviceSettings;
    use crate::machine::Machine;
    use crate::support::serve;

    fn until<T>(
        cx: &mut VisualTestContext,
        label: &str,
        mut probe: impl FnMut(&mut VisualTestContext) -> Option<T>,
    ) -> T {
        let started = Instant::now();
        loop {
            cx.run_until_parked();
            if let Some(found) = probe(cx) {
                return found;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "{label} did not happen"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[gpui::test]
    fn a_session_started_and_opened_from_the_composer_becomes_the_active_tab(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let server = serve("demo");
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        let data = tempfile::tempdir().expect("a temporary data root");
        let settings = DeviceSettings::load(data.path());
        let handle = runtime.handle().clone();
        let (workspace, cx) = cx.add_window_view(|_, cx| {
            let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
            let machine = Machine::local(machines, source, cx);
            Workspace::new(Some(machine), settings, None, None, false, cx)
        });
        let listed = until(cx, "the projects load", |cx| {
            let projects = workspace.read_with(cx, |workspace, _| workspace.quick_projects());
            (!projects.is_empty()).then_some(projects)
        });
        let pinned = listed.last().expect("a listed project").cwd.clone();
        workspace.update(cx, |workspace, _| {
            workspace.projects.pinned = vec![pinned.clone()];
            workspace.projects.order = vec![listed[0].cwd.clone()];
        });
        let listed = workspace.read_with(cx, |workspace, _| workspace.quick_projects());
        assert_eq!(
            listed[0].cwd, pinned,
            "Quick Composer follows pinned projects before rail order"
        );
        cx.update(|_, cx| install_quick_composer(&workspace, false, cx));
        assert!(
            !cx.update(|_, cx| panel::has_hotkey(cx)),
            "a test run never takes the global shortcut"
        );
        cx.update(|_, cx| panel::show(cx));
        let composer = cx
            .update(|_, cx| panel::composer(cx))
            .expect("the installed composer");
        assert!(cx.update(|_, cx| panel::is_shown(cx)));
        assert_eq!(
            composer.read_with(cx, |composer, _| composer.cwd().map(str::to_owned)),
            Some(listed[0].cwd.clone()),
            "the composer offers the workspace's own projects"
        );
        until(cx, "the model loads", |cx| {
            composer.read_with(cx, |composer, _| composer.is_ready().then_some(()))
        });
        let before: Vec<String> = workspace.read_with(cx, |workspace, _| {
            workspace
                .sessions
                .rows()
                .map(|row| row.id.clone())
                .collect()
        });
        composer.update(cx, |composer, cx| {
            composer
                .prompt()
                .update(cx, |field, cx| field.set_text("Fix the flaky test", cx));
            composer.submit(true, cx);
        });
        let active = until(cx, "the new session opens", |cx| {
            workspace.read_with(cx, |workspace, _| {
                workspace
                    .decks
                    .active_session()
                    .filter(|id| !before.iter().any(|known| known == id))
                    .map(str::to_owned)
            })
        });
        assert!(!active.is_empty());
        assert!(
            !cx.update(|_, cx| panel::is_shown(cx)),
            "starting closes the panel"
        );
    }
}
