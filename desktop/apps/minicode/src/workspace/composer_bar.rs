use gpui::{Context, Entity, Window};

use super::{HOME_DRAFT_CWD, LOCAL_MACHINE, Workspace};
use crate::composer::ChoiceMachine;
use crate::drafts::DraftKey;
use crate::machine::Machine;
use crate::new_session::NewSession;

impl Workspace {
    pub(super) fn toggle_draft_workspace(&self, window: &gpui::Window, cx: &mut Context<Self>) {
        let Some(composer) = self
            .new_session_draft()
            .map(|draft| draft.read(cx).composer().clone())
            .filter(|composer| {
                gpui::Focusable::focus_handle(composer.read(cx), cx).is_focused(window)
            })
        else {
            cx.propagate();
            return;
        };
        composer.update(cx, |composer, cx| composer.toggle_draft_workspace(cx));
    }

    fn machine_choices(&self, cx: &gpui::App) -> Vec<ChoiceMachine> {
        self.machine_choices_with_states(cx)
            .into_iter()
            .map(|choice| ChoiceMachine {
                environment_id: choice.env.clone().unwrap_or_else(|| {
                    self.environment_id
                        .clone()
                        .unwrap_or_else(|| LOCAL_MACHINE.to_owned())
                }),
                local: choice.env.is_none(),
                icon: self.identity_icon(choice.env.as_deref()),
                line: self.machine_line(&choice.state, cx),
                name: choice.name,
                state: choice.state,
                trouble: choice.trouble,
            })
            .collect()
    }

    pub(super) fn sync_machine_choices(&self, cx: &mut Context<Self>) {
        if let Some(view) = &self.settings_view {
            let targets = std::iter::once((None, self.local_name()))
                .chain(
                    self.machine_choices_with_states(cx)
                        .into_iter()
                        .filter(|choice| choice.env.is_some())
                        .map(|choice| (choice.env, choice.name)),
                )
                .filter_map(|(env, name)| {
                    self.machine_of(env.as_deref())
                        .or_else(|| {
                            self.machine.as_ref().map(|local| Machine {
                                machines: local.machines.clone(),
                                id: env
                                    .as_ref()
                                    .map(|env| {
                                        minicode_connection::machines::MachineId(env.clone())
                                    })
                                    .unwrap_or_else(
                                        minicode_connection::machines::MachineId::local,
                                    ),
                            })
                        })
                        .map(|machine| crate::settings::view::SettingsTarget { name, machine })
                })
                .collect();
            view.update(cx, |view, cx| view.set_machine_targets(targets, cx));
        }
        let machines = self.machine_choices(cx);
        let composers = self
            .views
            .values()
            .map(|(view, _)| view.read(cx).composer().clone())
            .chain(
                self.new_sessions
                    .values()
                    .map(|(draft, _)| draft.read(cx).composer().clone()),
            )
            .collect::<Vec<_>>();
        for composer in composers {
            composer.update(cx, |composer, cx| {
                composer.set_machines(machines.clone(), cx)
            });
        }
    }

    pub(super) fn keep_new_chat_text(
        &mut self,
        env: Option<&str>,
        session_id: &str,
        draft: &Entity<NewSession>,
        cx: &mut Context<Self>,
    ) {
        let Some(environment_id) = env
            .map(str::to_owned)
            .or_else(|| self.environment_id.clone())
        else {
            return;
        };
        if let Some(text) = draft.read(cx).composer().read(cx).draft(cx) {
            let key = DraftKey {
                environment_id,
                session_id: session_id.to_owned(),
            };
            self.drafts.keep(key, Some(text));
        }
    }

    pub(super) fn new_chat_on(
        &mut self,
        environment_id: &str,
        replacing: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let env = self
            .lists_machine(environment_id)
            .then(|| environment_id.to_owned());
        let choices = crate::listing::repositories::projects(&self.sessions);
        let current_path = self
            .new_sessions
            .get(replacing)
            .map(|(draft, _)| draft.read(cx).cwd());
        let current =
            current_path.and_then(|path| choices.iter().find(|project| project.path == path));
        let available = choices
            .iter()
            .enumerate()
            .filter(|(index, _)| self.sessions.projects()[*index].listed)
            .map(|(_, project)| project.clone())
            .collect::<Vec<_>>();
        let picked = minicode_app_client::rules::project_grouping::project_on_machine(
            &available,
            current,
            env.as_deref().unwrap_or_default(),
        );
        let project = picked
            .and_then(|index| {
                self.sessions
                    .projects()
                    .iter()
                    .find(|project| project.cwd == available[index].path)
            })
            .map(|project| (Some(project.id.clone()), project.cwd.clone()))
            .or_else(|| env.is_none().then(|| (None, HOME_DRAFT_CWD.to_owned())));
        let Some((project_id, cwd)) = project else {
            self.open_remote_project(window, cx);
            return;
        };
        let draft = self
            .new_sessions
            .get(replacing)
            .map(|(draft, _)| draft.read(cx).retarget_draft(cx));
        if let Some(fresh) =
            self.open_draft(env, project_id.as_deref(), cwd, Some(replacing), window, cx)
        {
            if let Some(draft) = draft {
                fresh.update(cx, |fresh, cx| fresh.restore_retarget(draft, cx));
            }
            self.new_sessions.remove(replacing);
        }
    }
}
