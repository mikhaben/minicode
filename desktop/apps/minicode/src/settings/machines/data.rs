use gpui::{Context, Task};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_peer_store::refuse_reserved;
use minicode_connection::minicode_protocol::Topic;
use minicode_connection::minicode_protocol::backend::{
    BackendDescribe, BackendStatusTopic, NoParams,
};
use minicode_connection::minicode_protocol::monitor::MonitorStatsTopic;
use minicode_connection::minicode_protocol::remote::{
    Machine as RemoteMachine, MachineConnection, MachineProblem, MachineProblemKind,
};

use super::{MachinesPage, topology::Selected};
use crate::machine::Machine;

impl MachinesPage {
    pub(super) fn set_machines(&mut self, mut rows: Vec<RemoteMachine>) {
        for row in &mut rows {
            let Err(refused) = refuse_reserved(&row.environment_id) else {
                continue;
            };
            row.problem = Some(MachineProblem {
                kind: MachineProblemKind::Unknown,
                message: refused.to_string(),
            });
            if row.connection != MachineConnection::Disconnected {
                row.connection = MachineConnection::Offline;
            }
        }
        self.machines = rows;
    }

    pub(super) fn select_node(&mut self, selected: Selected, cx: &mut Context<Self>) {
        match &selected {
            Selected::Hub => self.select_target(self.local.clone(), selected, cx),
            Selected::Device(_) => {
                self.selected = selected;
                self.detail_feeds.clear();
                self.identity_load = None;
                for key in ["Machine details", "Backend status", "Monitor"] {
                    self.stream_errors.remove(key);
                }
                cx.notify();
            }
            Selected::Ssh(id) => {
                let Some(row) = self.machines.iter().find(|row| &row.id == id) else {
                    return;
                };
                let id = MachineId(format!("settings-ssh:{}", row.id));
                let env = row.environment_id.clone();
                let bridged = self.local.machines.update(cx, |machines, cx| {
                    machines.bridge(
                        id.clone(),
                        minicode_connection::machines::Bridge {
                            via: self.local.id.clone(),
                            env,
                        },
                        cx,
                    )
                });
                let target = Machine {
                    machines: self.local.machines.clone(),
                    id,
                };
                match bridged {
                    Ok(()) => self.select_target(target, selected, cx),
                    Err(_) => self.show_target(target, selected, cx),
                }
            }
            Selected::Peer(env) => {
                self.select_target(
                    Machine {
                        machines: self.local.machines.clone(),
                        id: MachineId(env.clone()),
                    },
                    selected,
                    cx,
                );
            }
        }
    }

    fn show_target(&mut self, target: Machine, selected: Selected, cx: &mut Context<Self>) {
        self.selected = selected;
        self.detail = target;
        self.identity_load = None;
        self.description = None;
        self.status = None;
        self.jobs_state = None;
        self.battery_loaded_for = None;
        self.remote_agents_status = None;
        self.remote_agents_load = None;
        self.stats = None;
        self.monitor_received = false;
        self.cpu_samples.clear();
        self.gpu_samples.clear();
        self.detail_feeds.clear();
        self.stream_errors.remove("Machine details");
        self.stream_errors.remove("Backend status");
        self.stream_errors.remove("Monitor");
        self.stream_errors.remove("Jobs");
        self.editing_machine = false;
        self.editing_device = None;
        cx.notify();
    }

    pub(super) fn select_target(
        &mut self,
        target: Machine,
        selected: Selected,
        cx: &mut Context<Self>,
    ) {
        self.show_target(target.clone(), selected, cx);
        let id = target.id.clone();
        let request = target.request::<BackendDescribe>(NoParams {}, cx);
        self.identity_load = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                if page.detail.id != id {
                    return;
                }
                match result {
                    Ok(description) => {
                        page.descriptions.insert(id.clone(), description.clone());
                        page.identity.update(cx, |field, cx| {
                            field.set_text(description.name.clone().unwrap_or_default(), cx)
                        });
                        page.icon.update(cx, |field, cx| {
                            field.set_text(description.icon.clone().unwrap_or_default(), cx)
                        });
                        if id == MachineId::local() {
                            page.hub_description = Some(description.clone());
                        }
                        page.description = Some(description);
                    }
                    Err(error) => {
                        page.stream_errors
                            .insert("Machine details", error.to_string());
                    }
                }
                cx.notify();
            });
        }));
        self.watch_detail::<BackendStatusTopic>(
            "Backend status",
            |page, status, cx| {
                if let Some(description) = &mut page.description {
                    description.name = status.name.clone();
                    description.icon = status.icon.clone();
                    page.descriptions
                        .insert(page.detail.id.clone(), description.clone());
                    if page.detail.id == MachineId::local() {
                        page.hub_description = Some(description.clone());
                    }
                }
                if !page.editing_machine {
                    page.identity.update(cx, |field, cx| {
                        field.set_text(status.name.clone().unwrap_or_default(), cx)
                    });
                    page.icon.update(cx, |field, cx| {
                        field.set_text(status.icon.clone().unwrap_or_default(), cx)
                    });
                }
                page.status = Some(status);
            },
            cx,
        );
        self.watch_detail::<MonitorStatsTopic>(
            "Monitor",
            |page, stats, _| {
                page.monitor_received = true;
                if let Some(stats) = &stats {
                    append(&mut page.cpu_samples, f64::from(stats.cpu.usage_percent));
                    if let Some(percent) = stats.gpus.first().and_then(|gpu| gpu.usage_percent) {
                        append(&mut page.gpu_samples, f64::from(percent));
                    }
                } else {
                    page.cpu_samples.clear();
                    page.gpu_samples.clear();
                }
                page.stats = stats;
            },
            cx,
        );
        self.watch_jobs_active(cx);
        self.load_remote_agents_status(cx);
        self.load_project_permissions(cx);
        cx.notify();
    }

    fn watch_detail<T>(
        &mut self,
        label: &'static str,
        apply: fn(&mut Self, T::Snapshot, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) where
        T: Topic<Params = NoParams, Event = <T as Topic>::Snapshot>,
    {
        let subscribed = self.detail.subscribe::<T>(NoParams {}, cx);
        let id = self.detail.id.clone();
        let task: Task<()> = cx.spawn(async move |page, cx| {
            let mut feed = match subscribed {
                Ok(feed) => feed,
                Err(error) => { let _ = page.update(cx, |page, cx| { page.stream_errors.insert(label, error.to_string()); cx.notify(); }); return; }
            };
            while let Some(step) = feed.next().await {
                if page.update(cx, |page, cx| {
                    if page.detail.id != id { return; }
                    match step {
                        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => { apply(page, data, cx); page.stream_errors.remove(label); }
                        Err(error) => { page.stream_errors.insert(label, error.to_string()); }
                        Ok(_) => { page.stream_errors.insert(label, format!("{label} stream ended; select the machine again to reconnect")); }
                    }
                    cx.notify();
                }).is_err() { return; }
            }
        });
        self.detail_feeds.push(task);
    }
}

fn append(samples: &mut Vec<f64>, value: f64) {
    if samples.len() == 60 {
        samples.remove(0);
    }
    samples.push(value);
}

#[cfg(test)]
mod tests {
    #[gpui::test]
    fn another_clients_identity_edit_changes_the_connection_detail_and_topology(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::settings::flow_tests::{Fixture, until};
        use gpui::AppContext;
        use minicode_connection::minicode_protocol::backend::{
            BackendIdentityParams, BackendIdentitySet,
        };
        let fixture = Fixture::new(cx);
        let page = cx.new(|cx| super::MachinesPage::new(fixture.machine.clone(), cx));
        until(cx, "machine description and live status", |cx| {
            page.read(cx).hub_description.is_some() && page.read(cx).status.is_some()
        });
        fixture
            .faults()
            .call::<BackendIdentitySet>(BackendIdentityParams {
                name: Some("Live topology name".into()),
                icon: Some("rocket".into()),
                ..Default::default()
            });
        until(cx, "identity event arrives", |cx| {
            page.read(cx)
                .status
                .as_ref()
                .is_some_and(|status| status.name.as_deref() == Some("Live topology name"))
        });
        assert_eq!(
            page.read_with(cx, |page, _| page.hub_name()),
            "Live topology name"
        );
        assert_eq!(
            page.read_with(cx, |page, _| page
                .hub_description
                .as_ref()
                .and_then(|description| description.icon.clone())),
            Some("rocket".into())
        );
    }

    #[test]
    fn monitor_history_keeps_the_newest_two_minutes_in_order() {
        let mut samples = Vec::new();
        for index in 0..65 {
            super::append(&mut samples, f64::from(index));
        }
        assert_eq!(samples.len(), 60);
        assert_eq!(samples.first(), Some(&5.));
        assert_eq!(samples.last(), Some(&64.));
    }
}
