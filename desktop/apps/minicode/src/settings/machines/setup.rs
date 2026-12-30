use gpui::Context;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::remote::{
    MachineJobParams, MachinesReconnect, MachinesUpdate, SshSetupRun, SshSetupRunParams,
    SshSetupTopic, SshSetupTopicParams,
};

use super::{MachinesPage, topology::AddStep};

pub const SSH_JOB_STARTED: &str = "Connecting through SSH…";

impl MachinesPage {
    pub(super) fn run_job(&mut self, id: &str, update: bool, cx: &mut Context<Self>) {
        if self.jobs.contains_key(id) {
            return;
        }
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
        let job = id.to_owned();
        let follow = cx.spawn(async move |page, cx| {
            let Ok(mut feed) = progress else {
                return;
            };
            while let Some(Ok(Step::Snapshot { data, .. } | Step::Event { data, .. })) =
                feed.next().await
            {
                let shown = page.update(cx, |page, cx| {
                    if let Some(message) = page.jobs.get_mut(&job) {
                        *message = data.message;
                        cx.notify();
                    }
                });
                if shown.is_err() {
                    return;
                }
            }
        });
        let id = id.to_owned();
        let ended = id.clone();
        let run = cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.jobs.remove(&ended);
                page.job_work.remove(&ended);
                if let Err(error) = result {
                    page.error = Some(error.to_string());
                }
                cx.notify();
            });
        });
        self.job_work.insert(id, vec![follow, run]);
        cx.notify();
    }

    pub(super) fn run_setup(&mut self, params: SshSetupRunParams, cx: &mut Context<Self>) {
        self.busy = true;
        self.setup_state = None;
        let job_id = params.job_id.clone();
        let request = self.local.request::<SshSetupRun>(params, cx);
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(added) => {
                        page.error = None;
                        page.setup_job = None;
                        page.setup_feed = None;
                        page.setup_state = None;
                        page.adding = Some(AddStep::AllowAgents {
                            machine_id: added.machine_id,
                        });
                    }
                    Err(error) => page.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        self.follow_setup(job_id, cx);
        cx.notify();
    }

    fn follow_setup(&mut self, job_id: String, cx: &mut Context<Self>) {
        self.setup_job = Some(job_id.clone());
        self.setup_reached = 0;
        let subscribed = self
            .local
            .subscribe::<SshSetupTopic>(SshSetupTopicParams { job_id }, cx);
        self.setup_feed = Some(cx.spawn(async move |page, cx| {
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
                if page
                    .update(cx, |page, cx| {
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
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    pub(super) fn cancel_setup(&mut self, cx: &mut Context<Self>) {
        let Some(job_id) = self.setup_job.take() else {
            return;
        };
        self.work = None;
        self.setup_feed = None;
        self.busy = false;
        self.adding = None;
        self.setup_state = None;
        self.error = None;
        if let Some(prompts) = crate::settings::runtime::prompts(cx) {
            prompts.update(cx, |prompts, cx| prompts.cancel_job(&job_id, cx));
        }
        cx.notify();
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
}
