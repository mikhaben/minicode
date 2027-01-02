use std::cell::Cell;
use std::rc::Rc;

use gpui::{App, Context, WeakEntity};
use minicode_app_core::background::{self, Progress, Work, WorkId};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::remote::{
    MachineJobParams, MachinesReconnect, MachinesUpdate, SshSetupRun, SshSetupRunParams,
    SshSetupState, SshSetupTopic, SshSetupTopicParams,
};

use crate::machine::Machine;

use super::{MachinesPage, dialogs::SETUP_STEPS, topology::AddStep};

pub const SSH_JOB_STARTED: &str = "Connecting through SSH…";

fn step_of(state: &SshSetupState) -> Option<Progress> {
    super::dialogs::setup_step(state.phase).map(setup_progress)
}

fn setup_progress(step: usize) -> Progress {
    let index = step.min(SETUP_STEPS.len() - 1);
    Progress::Step {
        label: SETUP_STEPS[index].into(),
        index,
        total: SETUP_STEPS.len(),
    }
}

fn job_target(id: &str) -> String {
    format!("ssh-machine:{id}")
}

impl MachinesPage {
    pub(super) fn job_message(&self, id: &str, cx: &App) -> Option<&str> {
        self.jobs
            .get(id)
            .map(String::as_str)
            .or_else(|| background::works_on(&job_target(id), cx).then_some(SSH_JOB_STARTED))
    }

    pub(super) fn run_job(&mut self, id: &str, update: bool, cx: &mut Context<Self>) {
        if self.job_message(id, cx).is_some() {
            return;
        }
        let name = self
            .machines
            .iter()
            .find(|machine| machine.id == id)
            .map_or_else(|| id.to_owned(), |machine| machine.name.clone());
        let job_id = uuid::Uuid::new_v4().to_string();
        let params = MachineJobParams {
            id: id.to_owned(),
            job_id: job_id.clone(),
        };
        let request = if update {
            self.local.request::<MachinesUpdate>(params, cx)
        } else {
            self.local.request::<MachinesReconnect>(params, cx)
        };
        let progress = self
            .local
            .subscribe::<SshSetupTopic>(SshSetupTopicParams { job_id }, cx);
        self.jobs.insert(id.to_owned(), SSH_JOB_STARTED.to_owned());
        let (doing, done, failed) = match update {
            true => ("Updating", "is up to date", "Couldn’t update"),
            false => ("Reconnecting", "is connected", "Couldn’t reconnect"),
        };
        let work = background::start(
            Work::new(format!("{doing} {name}"))
                .in_dialog()
                .targets([job_target(id)]),
            cx,
        );
        self.job_work.insert(id.to_owned(), work);
        let job = id.to_owned();
        let follow = cx.spawn(async move |page, cx| {
            let Ok(mut feed) = progress else {
                return;
            };
            while let Some(Ok(Step::Snapshot { data, .. } | Step::Event { data, .. })) =
                feed.next().await
            {
                if let Some(step) = step_of(&data) {
                    cx.update(|cx| background::progress(work, step, cx));
                }
                let _ = page.update(cx, |page, cx| {
                    if let Some(message) = page.jobs.get_mut(&job) {
                        *message = data.message;
                        cx.notify();
                    }
                });
            }
        });
        let ended = id.to_owned();
        let run = cx.spawn(async move |page, cx| {
            let result = request.await.map(drop).map_err(|error| error.to_string());
            cx.update(|cx| match &result {
                Ok(()) => background::finish(work, format!("{name} {done}"), cx),
                Err(error) => background::fail(work, format!("{failed} {name}"), error.clone(), cx),
            });
            let _ = page.update(cx, |page, cx| {
                page.jobs.remove(&ended);
                page.job_work.remove(&ended);
                if let Err(error) = result {
                    page.error = Some(error);
                }
                cx.notify();
            });
        });
        background::hold(work, vec![follow, run], cx);
        cx.notify();
    }

    pub(super) fn run_setup(&mut self, params: SshSetupRunParams, cx: &mut Context<Self>) {
        self.busy = true;
        self.setup_state = None;
        self.setup_reached = 0;
        let typed = self.name.read(cx).text().trim().to_owned();
        let name = match typed.is_empty() {
            true => self.target.read(cx).text().trim().to_owned(),
            false => typed,
        };
        self.setup_job = Some(params.job_id.clone());
        self.setup_work = Some(set_up(
            self.local.clone(),
            params,
            name,
            true,
            cx.weak_entity(),
            cx,
        ));
        cx.notify();
    }

    pub(super) fn close_setup(&mut self, cx: &mut Context<Self>) {
        if let Some(work) = self.setup_work.take() {
            background::reveal(work, cx);
        }
        self.leave_setup(cx);
    }

    pub(super) fn cancel_setup(&mut self, cx: &mut Context<Self>) {
        let Some(job_id) = self.setup_job.clone() else {
            return;
        };
        if let Some(work) = self.setup_work.take() {
            end_setup(work, &job_id, cx);
        }
        self.leave_setup(cx);
    }

    fn leave_setup(&mut self, cx: &mut Context<Self>) {
        self.setup_job = None;
        self.busy = false;
        self.adding = None;
        self.setup_state = None;
        self.error = None;
        cx.notify();
    }
}

fn set_up(
    local: Machine,
    params: SshSetupRunParams,
    name: String,
    in_dialog: bool,
    page: WeakEntity<MachinesPage>,
    cx: &mut App,
) -> WorkId {
    let job_id = params.job_id.clone();
    let (again, server, asking) = (params.clone(), local.clone(), page.clone());
    let named = name.clone();
    let request = local.request::<SshSetupRun>(params, cx);
    let subscribed = local.subscribe::<SshSetupTopic>(
        SshSetupTopicParams {
            job_id: job_id.clone(),
        },
        cx,
    );
    let slot = Rc::new(Cell::new(None));
    let (cancelled, job) = (slot.clone(), job_id.clone());
    let mut work = Work::new(format!("Setting up {name}"))
        .progress(setup_progress(0))
        .stop(move |cx| {
            if let Some(work) = cancelled.get() {
                end_setup(work, &job, cx);
            }
        })
        .retry(move |cx| {
            let params = SshSetupRunParams {
                job_id: uuid::Uuid::new_v4().to_string(),
                ..again.clone()
            };
            set_up(
                server.clone(),
                params,
                named.clone(),
                false,
                asking.clone(),
                cx,
            );
        });
    if in_dialog {
        work = work.in_dialog();
    }
    let work = background::start(work, cx);
    slot.set(Some(work));
    let job = job_id.clone();
    let shown = page.clone();
    let run = cx.spawn(async move |cx| {
        let result = request.await.map_err(|error| error.to_string());
        cx.update(|cx| match &result {
            Ok(_) => background::finish(work, format!("{name} is set up"), cx),
            Err(error) => {
                background::fail(work, format!("Couldn’t set up {name}"), error.clone(), cx)
            }
        });
        let _ = shown.update(cx, |page, cx| {
            if page.setup_job.as_ref() != Some(&job) {
                return;
            }
            page.busy = false;
            page.setup_work = None;
            match result {
                Ok(added) => {
                    page.error = None;
                    page.setup_job = None;
                    page.setup_state = None;
                    page.adding = Some(AddStep::AllowAgents {
                        machine_id: added.machine_id,
                    });
                }
                Err(error) => page.error = Some(error),
            }
            cx.notify();
        });
    });
    let follow = cx.spawn(async move |cx| {
        let mut feed = match subscribed {
            Ok(feed) => feed,
            Err(error) => {
                let _ = page.update(cx, |page, cx| {
                    page.error = Some(error.to_string());
                    cx.notify();
                });
                return;
            }
        };
        while let Some(step) = feed.next().await {
            if let Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) = &step
                && let Some(progress) = step_of(data)
            {
                cx.update(|cx| background::progress(work, progress, cx));
            }
            let _ = page.update(cx, |page, cx| {
                if page.setup_job.as_ref() != Some(&job_id) {
                    return;
                }
                match step {
                    Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                        if let Some(step) = super::dialogs::setup_step(data.phase) {
                            page.setup_reached = step;
                        }
                        page.setup_state = Some(data)
                    }
                    Err(error) => page.error = Some(error.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        }
    });
    background::hold(work, vec![follow, run], cx);
    work
}

fn end_setup(work: WorkId, job_id: &str, cx: &mut App) {
    background::forget(work, cx);
    if let Some(prompts) = crate::settings::runtime::prompts(cx) {
        prompts.update(cx, |prompts, cx| prompts.cancel_job(job_id, cx));
    }
}

#[cfg(test)]
mod tests {
    use crate::settings::flow_tests::{Fixture, until};
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn setup_has_its_own_progress_surface_and_can_close_while_busy(cx: &mut TestAppContext) {
        let fixture = crate::settings::flow_tests::offline(cx);
        cx.update(minicode_ui::locator::start_locating);
        let (page, cx) =
            cx.add_window_view(|_, cx| super::MachinesPage::new(fixture.machine.clone(), cx));
        page.update(cx, |page, cx| {
            page.adding = Some(super::super::topology::AddStep::Ssh);
            page.setup_job = Some("synthetic-progress".into());
            page.busy = true;
            page.setup_state = Some(
                minicode_connection::minicode_protocol::remote::SshSetupState {
                    phase: minicode_connection::minicode_protocol::remote::SetupPhase::Uploading,
                    message: "Sending the isolated build".into(),
                    machine_id: None,
                    outcome: None,
                    error: None,
                },
            );
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            window.simulate_next_frame(cx);
        });
        assert!(cx.debug_bounds("setup-step-0").is_some());
        assert!(cx.debug_bounds("setup-step-3").is_some());
        let cancel = minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id("cancel-ssh-setup".into()),
            None,
        )
        .expect("Cancel setup remains enabled")
        .bounds;
        cx.simulate_click(cancel.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(page.read_with(cx, |page, _| page.adding.is_none() && !page.busy));
        assert!(cx.debug_bounds("setup-step-0").is_none());
    }

    #[gpui::test]
    fn cancelling_setup_cancels_its_wire_request_not_just_the_spinner(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let page = cx.new(|cx| super::MachinesPage::new(fixture.machine.clone(), cx));
        page.update(cx, |page, cx| {
            page.target
                .update(cx, |field, cx| field.set_text("demo@cancel-host", cx));
            page.add(cx);
        });
        until(cx, "SSH setup is in flight", |cx| {
            page.read(cx).setup_state.is_some()
        });
        let calls = fixture.calls("ssh.setup.run");
        assert_eq!(calls.len(), 1);
        let request_id = calls[0]["id"].clone();
        page.update(cx, |page, cx| page.cancel_setup(cx));
        assert!(page.read_with(cx, |page, _| page.adding.is_none()));
        until(cx, "cancel reaches the server", |_| {
            fixture
                .sent
                .frames
                .lock()
                .expect("wire frames")
                .iter()
                .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
                .any(|frame| frame["t"] == "cancel" && frame["id"] == request_id)
        });
    }

    #[gpui::test]
    fn closing_setup_keeps_its_request_running_and_shows_it_as_a_notice(cx: &mut TestAppContext) {
        use minicode_app_core::background::{self, Background, Progress};
        let fixture = Fixture::new(cx);
        let page = cx.new(|cx| super::MachinesPage::new(fixture.machine.clone(), cx));
        page.update(cx, |page, cx| {
            page.target
                .update(cx, |field, cx| field.set_text("demo@cancel-host", cx));
            page.add(cx);
        });
        until(cx, "SSH setup is in flight", |cx| {
            page.read(cx).setup_state.is_some()
        });
        let shown = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                Background::shared(cx)
                    .read(cx)
                    .shown()
                    .map(|(id, work)| (id, work.title.to_string(), work.progress.clone()))
                    .collect::<Vec<_>>()
            })
        };
        assert!(shown(cx).is_empty(), "the open dialog is the progress");
        page.update(cx, |page, cx| page.close_setup(cx));
        page.read_with(cx, |page, _| {
            assert!(page.adding.is_none() && !page.busy && page.setup_job.is_none())
        });
        drop(page);
        cx.run_until_parked();
        let works = shown(cx);
        assert_eq!(works.len(), 1, "{works:?}");
        assert_eq!(works[0].1, "Setting up demo@cancel-host");
        assert!(matches!(works[0].2, Progress::Step { total: 4, .. }));
        let cancelled = || {
            let id = fixture.calls("ssh.setup.run")[0]["id"].clone();
            fixture
                .sent
                .frames
                .lock()
                .expect("wire frames")
                .iter()
                .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
                .any(|frame| frame["t"] == "cancel" && frame["id"] == id)
        };
        assert!(!cancelled(), "closing the dialog must not cancel the setup");
        cx.update(|cx| background::stop(works[0].0, cx));
        until(cx, "the notice's Stop reaches the server", |_| cancelled());
        assert!(shown(cx).is_empty());
    }
}
