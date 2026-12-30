use gpui::{App, Context, Task};
use minicode_connection::machines::{Bridge, MachineId};
use minicode_connection::minicode_peer_store::ReservedEnvironment;
use minicode_connection::minicode_protocol::jobs::{
    JobProjectGetParams, JobProjectSetParams, JobsProjectGet, JobsProjectSet,
};
use minicode_connection::minicode_protocol::projects::{ProjectsList, ProjectsListParams};
use minicode_connection::minicode_protocol::remote::{MachineIdParams, MachinesDescribe};
use minicode_connection::minicode_protocol::settings::{
    SettingKey, SettingsSet, SettingsSetParams,
};

use super::MachinesPage;
use crate::machine::Machine;

pub(super) fn bridge_ssh(
    local: &Machine,
    machine_id: &str,
    env: String,
    cx: &mut App,
) -> (Machine, Result<(), ReservedEnvironment>) {
    let id = MachineId(format!("settings-ssh:{machine_id}"));
    let bridged = local.machines.update(cx, |machines, cx| {
        machines.bridge(
            id.clone(),
            Bridge {
                via: local.id.clone(),
                env,
            },
            cx,
        )
    });
    let target = Machine {
        machines: local.machines.clone(),
        id,
    };
    (target, bridged)
}

impl MachinesPage {
    pub(super) fn added_machine_name(&self, machine_id: &str, cx: &App) -> String {
        if let Some(row) = self.machines.iter().find(|row| row.id == machine_id) {
            return row.name.clone();
        }
        [&self.name, &self.target]
            .into_iter()
            .map(|field| field.read(cx).text().trim().to_owned())
            .find(|text| !text.is_empty())
            .unwrap_or_default()
    }

    pub(super) fn allow_agents(&mut self, machine_id: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let allow = allow_agents_on(self.local.clone(), machine_id, cx);
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = allow.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(()) => page.adding = None,
                    Err(error) => page.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn allow_agents_on(local: Machine, machine_id: String, cx: &mut App) -> Task<Result<(), String>> {
    cx.spawn(async move |cx| {
        let describe = cx.update(|cx| {
            local.request::<MachinesDescribe>(
                MachineIdParams {
                    id: machine_id.clone(),
                },
                cx,
            )
        });
        let env = describe
            .await
            .map_err(|error| error.to_string())?
            .machine
            .environment_id;
        let (remote, bridged) = cx.update(|cx| bridge_ssh(&local, &machine_id, env.clone(), cx));
        bridged.map_err(|error| error.to_string())?;
        for key in [SettingKey::JobsAcceptRemote, SettingKey::AgentsAcceptRemote] {
            let accept = cx.update(|cx| {
                remote.request::<SettingsSet>(
                    SettingsSetParams {
                        key,
                        value: serde_json::json!(true),
                    },
                    cx,
                )
            });
            accept.await.map_err(|error| error.to_string())?;
        }
        let list =
            cx.update(|cx| local.request::<ProjectsList>(ProjectsListParams { app: None }, cx));
        let projects = list.await.map_err(|error| error.to_string())?;
        for project in projects
            .into_iter()
            .filter(|project| !project.cwd.starts_with("remote://"))
        {
            let read = cx.update(|cx| {
                local.request::<JobsProjectGet>(
                    JobProjectGetParams {
                        app: None,
                        project_id: project.id.clone(),
                    },
                    cx,
                )
            });
            let mut machines = read.await.map_err(|error| error.to_string())?.machines;
            if machines.contains(&env) {
                continue;
            }
            machines.push(env.clone());
            let save = cx.update(|cx| {
                local.request::<JobsProjectSet>(
                    JobProjectSetParams {
                        app: None,
                        project_id: project.id,
                        machines,
                    },
                    cx,
                )
            });
            save.await.map_err(|error| error.to_string())?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::super::topology::AddStep;
    use super::MachinesPage;
    use crate::settings::flow_tests::{Fixture, until};
    use crate::settings::view::control_tests::click;
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use minicode_connection::minicode_protocol::Method;
    use minicode_connection::minicode_protocol::jobs::{JobProjectSetParams, JobsProjectSet};
    use minicode_connection::minicode_protocol::projects::{ProjectsList, ProjectsListParams};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn answer<M: Method>(
        fixture: &Fixture,
        params: M::Params,
        cx: &mut VisualTestContext,
    ) -> M::Result {
        let answered = Rc::new(RefCell::new(None));
        let saved = answered.clone();
        let _work = cx.update(|_, cx| {
            let request = fixture.machine.request::<M>(params, cx);
            cx.spawn(async move |_| *saved.borrow_mut() = Some(request.await))
        });
        until(cx, M::NAME, |_| answered.borrow().is_some());
        answered
            .take()
            .expect("an answer")
            .unwrap_or_else(|error| panic!("{}: {error}", M::NAME))
    }

    fn added(cx: &mut TestAppContext) -> (Fixture, Entity<MachinesPage>, &mut VisualTestContext) {
        let fixture = Fixture::new(cx);
        cx.update(minicode_ui::locator::start_locating);
        let (page, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let mut page = MachinesPage::new(fixture.machine.clone(), cx);
            page.target
                .update(cx, |field, cx| field.set_text("demo@synthetic-host", cx));
            page.name
                .update(cx, |field, cx| field.set_text("Synthetic box", cx));
            page.adding = Some(AddStep::Ssh);
            page
        });
        cx.simulate_a11y_activation();
        click(cx, "Set up");
        let prompts = cx
            .update(|_, cx| crate::settings::runtime::prompts(cx).expect("the SSH prompt entity"));
        until(cx, "the setup asks for a password", |cx| {
            prompts.read(cx).has_prompt()
        });
        prompts.update(cx, |prompts, cx| {
            prompts.answer(Some("synthetic-password".into()), cx);
        });
        until(cx, "the finished setup asks about agents", |cx| {
            matches!(page.read(cx).adding, Some(AddStep::AllowAgents { .. }))
        });
        minicode_launch::testing::render_frame(cx);
        (fixture, page, cx)
    }

    #[gpui::test]
    fn yes_lets_every_local_project_use_the_added_machine_and_a_refusal_can_be_retried(
        cx: &mut TestAppContext,
    ) {
        let (fixture, page, cx) = added(cx);
        let machine_id = page.read_with(cx, |page, _| match &page.adding {
            Some(AddStep::AllowAgents { machine_id }) => machine_id.clone(),
            other => panic!("expected the question, found {other:?}"),
        });
        until(cx, "the added machine is listed", |cx| {
            page.read(cx)
                .machines
                .iter()
                .any(|row| row.id == machine_id)
        });
        let env = page.read_with(cx, |page, _| {
            page.machines
                .iter()
                .find(|row| row.id == machine_id)
                .expect("the added machine")
                .environment_id
                .clone()
        });
        let projects: Vec<String> =
            answer::<ProjectsList>(&fixture, ProjectsListParams { app: None }, cx)
                .into_iter()
                .filter(|project| !project.cwd.starts_with("remote://"))
                .map(|project| project.id)
                .collect();
        assert!(projects.len() > 1, "{projects:?}");
        answer::<JobsProjectSet>(
            &fixture,
            JobProjectSetParams {
                app: None,
                project_id: projects[0].clone(),
                machines: vec!["earlier-machine".into()],
            },
            cx,
        );
        fixture.faults().send(serde_json::json!({
            "action": "fail", "method": "jobs.project.set", "times": 1,
            "error": crate::support::mock_fault::wire_error("bad_request", "Synthetic refusal"),
        }));

        click(cx, "Yes");
        until(cx, "the refusal is shown", |cx| {
            !page.read(cx).busy && page.read(cx).error.is_some()
        });
        assert!(page.read_with(cx, |page, _| page.adding.is_some()));
        click(cx, "Yes");
        until(cx, "the retry closes the dialog", |cx| {
            page.read(cx).adding.is_none()
        });

        assert!(page.read_with(cx, |page, _| page.error.is_none()));
        for key in ["jobs.acceptRemote", "agents.acceptRemote"] {
            assert!(
                fixture.calls("settings.set").iter().any(|call| {
                    call["env"] == env.as_str()
                        && call["params"]["key"] == key
                        && call["params"]["value"] == true
                }),
                "{key} is turned on for the added machine: {:?}",
                fixture.calls("settings.set")
            );
        }
        let saved = fixture.calls("jobs.project.set");
        for project in &projects {
            assert!(
                saved.iter().any(|call| {
                    call["params"]["projectId"] == project.as_str()
                        && call["params"]["machines"]
                            .as_array()
                            .is_some_and(|machines| machines.iter().any(|id| id == env.as_str()))
                }),
                "{project} may use the added machine"
            );
        }
        let first = saved
            .iter()
            .rfind(|call| call["params"]["projectId"] == projects[0].as_str())
            .expect("the first project's permission");
        assert_eq!(
            first["params"]["machines"],
            serde_json::json!(["earlier-machine", env]),
            "a machine allowed earlier stays allowed"
        );
    }

    #[gpui::test]
    fn no_changes_nothing_on_either_machine(cx: &mut TestAppContext) {
        let (fixture, page, cx) = added(cx);
        click(cx, "No");
        assert!(page.read_with(cx, |page, _| page.adding.is_none()));
        cx.run_until_parked();
        assert!(fixture.calls("settings.set").is_empty());
        assert!(fixture.calls("jobs.project.set").is_empty());
    }
}
