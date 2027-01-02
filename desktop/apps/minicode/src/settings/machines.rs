mod allow_agents;
mod capture;
mod capture_data;
#[cfg(test)]
mod control_tests;
mod data;
mod details;
mod dialogs;
pub(crate) mod icons;
mod identity;
mod jobs;
mod monitor;
mod services;
mod settings;
mod setup;
mod topology;
pub(crate) use capture_data::HUB_FIXTURES;
pub use topology::PairRequested;

use gpui::{Context, Entity, Task, prelude::*};
use minicode_app_client::rules::backend_labels;
use minicode_app_core::background::{self, WorkId};
use minicode_connection::local::LocalAction;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::Method;
use minicode_connection::minicode_protocol::auth::{
    AuthDevicesTopic, AuthDevicesUpdate, DeviceUpdateParams, DeviceView,
};
use minicode_connection::minicode_protocol::backend::BackendStatus;
use minicode_connection::minicode_protocol::backend::NoParams;
use minicode_connection::minicode_protocol::backend::{
    BackendDescription, BackendIdentityParams, BackendIdentitySet,
};
use minicode_connection::minicode_protocol::jobs::JobsActiveState;
use minicode_connection::minicode_protocol::monitor::MachineStats;
use minicode_connection::minicode_protocol::projects::HostProject;
use minicode_connection::minicode_protocol::remote::*;
use minicode_connection::minicode_protocol::remote_agents::RemoteAgentStatusResult;
use minicode_ui::popover::AnchorSlot;
use minicode_ui::{Field, FieldKind};

use crate::machine::Machine as Target;

pub struct MachinesPage {
    local: Target,
    services: Option<crate::machine_services::MachineServices>,
    captured: Option<capture_data::Captured>,
    detail: Target,
    description: Option<BackendDescription>,
    descriptions:
        std::collections::HashMap<minicode_connection::machines::MachineId, BackendDescription>,
    hub_description: Option<BackendDescription>,
    status: Option<BackendStatus>,
    jobs_state: Option<JobsActiveState>,
    battery_start: Entity<Field>,
    battery_stop: Entity<Field>,
    battery_loaded_for: Option<minicode_connection::machines::MachineId>,
    remote_agents_status: Option<RemoteAgentStatusResult>,
    remote_agents_load: Option<Task<()>>,
    local_projects: Vec<HostProject>,
    project_machines: std::collections::BTreeMap<String, Vec<String>>,
    project_local_files: std::collections::BTreeMap<String, String>,
    jobs_load: Option<Task<()>>,
    machine_settings: minicode_app_client::rules::settings::MachineSettings,
    settings_loaded: bool,
    settings_feed: Option<Task<()>>,
    stats: Option<MachineStats>,
    monitor_received: bool,
    cpu_samples: Vec<f64>,
    gpu_samples: Vec<f64>,
    detail_feeds: Vec<Task<()>>,
    selected: topology::Selected,
    adding: Option<topology::AddStep>,
    editing_machine: bool,
    editing_app: bool,
    hub_anchor: AnchorSlot,
    wire_since: std::time::Instant,
    node_anchors: std::collections::HashMap<String, AnchorSlot>,
    clock: crate::listing::Clock,
    identity_load: Option<Task<()>>,
    pub machines: Vec<Machine>,
    pub error: Option<String>,
    stream_errors: std::collections::BTreeMap<&'static str, String>,
    pub target: Entity<Field>,
    pub name: Entity<Field>,
    pub port: Entity<Field>,
    pub identity: Entity<Field>,
    pub icon: Entity<Field>,
    devices: Vec<DeviceView>,
    devices_feed: Option<Task<()>>,
    device_name: Entity<Field>,
    device_icon: Entity<Field>,
    editing_device: Option<String>,
    confirm: Option<Removal>,
    busy: bool,
    setup_job: Option<String>,
    setup_state: Option<SshSetupState>,
    setup_reached: usize,
    setup_work: Option<WorkId>,
    jobs: std::collections::HashMap<String, String>,
    job_work: std::collections::HashMap<String, WorkId>,
    _release: gpui::Subscription,
    icon_focus: Vec<gpui::FocusHandle>,
    dialog_focus: minicode_ui::modal::ModalFocus,
    work: Option<Task<()>>,
    feed: Option<Task<()>>,
    _submits: Vec<gpui::Subscription>,
    pub(in crate::settings) reveal: crate::settings::search::Reveal,
}

#[derive(Clone)]
enum Removal {
    Machine(String),
    DisconnectMachine(String),
    Device(String),
    Peer(minicode_connection::machines::MachineId),
    Service(LocalAction),
}

pub fn parse_port(value: &str) -> Result<Option<u16>, String> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    value
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .map(Some)
        .ok_or_else(|| "SSH port must be between 1 and 65535".into())
}

impl MachinesPage {
    pub fn new(local: Target, cx: &mut Context<Self>) -> Self {
        let detail = local.clone();
        let mut field = |label: &'static str| {
            cx.new(|cx| {
                let mut field = Field::new(FieldKind::SingleLine, cx);
                field.set_label(label);
                field.set_placeholder(label, cx);
                field
            })
        };
        let target = field("SSH target");
        let name = field("Machine name");
        let port = field("SSH port");
        let identity = field("Machine name");
        let icon = field("Machine icon");
        let device_name = field("Device name");
        let device_icon = field("Device icon");
        let battery_start = field("Start %");
        let battery_stop = field("Stop %");
        let services = cx
            .try_global::<crate::machine_services::MachineServices>()
            .cloned();
        if let Some(services) = &services {
            cx.observe(&services.local, |_, _, cx| cx.notify()).detach();
            cx.observe(&services.peers, |_, _, cx| cx.notify()).detach();
        }
        let mut page = Self {
            local,
            services,
            captured: None,
            detail,
            description: None,
            descriptions: Default::default(),
            hub_description: None,
            status: None,
            jobs_state: None,
            battery_start,
            battery_stop,
            battery_loaded_for: None,
            remote_agents_status: None,
            remote_agents_load: None,
            local_projects: Vec::new(),
            project_machines: std::collections::BTreeMap::new(),
            project_local_files: std::collections::BTreeMap::new(),
            jobs_load: None,
            machine_settings: Default::default(),
            settings_loaded: false,
            settings_feed: None,
            stats: None,
            monitor_received: false,
            cpu_samples: Vec::new(),
            gpu_samples: Vec::new(),
            detail_feeds: Vec::new(),
            selected: topology::Selected::Hub,
            adding: None,
            editing_machine: false,
            editing_app: false,
            hub_anchor: AnchorSlot::default(),
            wire_since: cx.background_executor().now(),
            node_anchors: Default::default(),
            clock: crate::listing::Clock::system(),
            identity_load: None,
            machines: Vec::new(),
            error: None,
            stream_errors: Default::default(),
            target,
            name,
            port,
            identity,
            icon,
            devices: Vec::new(),
            devices_feed: None,
            device_name,
            device_icon,
            editing_device: None,
            confirm: None,
            busy: false,
            setup_job: None,
            setup_state: None,
            setup_reached: 0,
            setup_work: None,
            jobs: Default::default(),
            job_work: Default::default(),
            _release: cx.on_release(|page: &mut Self, cx| {
                for work in page
                    .setup_work
                    .take()
                    .into_iter()
                    .chain(page.job_work.drain().map(|(_, work)| work))
                {
                    background::reveal(work, cx);
                }
            }),
            icon_focus: (0..minicode_app_client::rules::machines::MACHINE_ICONS.len())
                .map(|_| cx.focus_handle())
                .collect(),
            dialog_focus: minicode_ui::modal::ModalFocus::new(cx),
            work: None,
            feed: None,
            _submits: Vec::new(),
            reveal: Default::default(),
        };
        page._submits = [
            &page.target,
            &page.name,
            &page.port,
            &page.identity,
            &page.device_name,
            &page.battery_start,
            &page.battery_stop,
        ]
        .into_iter()
        .map(|field| {
            cx.subscribe(
                field,
                |page: &mut Self, field, event: &minicode_ui::field::FieldEvent, cx| {
                    if *event == minicode_ui::field::FieldEvent::Submit {
                        page.submit_field(&field, cx);
                    }
                },
            )
        })
        .collect();
        let subscribed = page.local.subscribe::<MachinesTopic>(NoParams {}, cx);
        page.feed = Some(cx.spawn(async move |page, cx| {
            let mut feed = match subscribed {
                Ok(feed) => feed,
                Err(error) => {
                    let _ = page.update(cx, |page, cx| {
                        page.stream_errors.insert("Machines", error.to_string());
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
                                page.set_machines(data);
                                page.stream_errors.remove("Machines");
                            }
                            Ok(_) => {
                                page.stream_errors.insert(
                                    "Machines",
                                    "Machines stream ended; reopen Machines to reconnect".into(),
                                );
                            }
                            Err(error) => {
                                page.stream_errors.insert("Machines", error.to_string());
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
        page.select_target(page.local.clone(), topology::Selected::Hub, cx);
        page.follow_hub_settings(cx);
        let subscribed = page.local.subscribe::<AuthDevicesTopic>(NoParams {}, cx);
        page.devices_feed = Some(cx.spawn(async move |page, cx| {
            let mut feed = match subscribed {
                Ok(feed) => feed,
                Err(error) => {
                    let _ = page.update(cx, |page, cx| {
                        page.stream_errors.insert("Devices", error.to_string());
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
                                page.devices = data.devices;
                                page.stream_errors.remove("Devices");
                            }
                            Err(error) => {
                                page.stream_errors.insert("Devices", error.to_string());
                            }
                            Ok(_) => {
                                page.stream_errors.insert(
                                    "Devices",
                                    "Devices stream ended; reopen Machines to reconnect".into(),
                                );
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
        page
    }

    fn run<M: Method>(&mut self, params: M::Params, cx: &mut Context<Self>) {
        self.run_on::<M>(self.local.clone(), params, cx);
    }

    fn run_on<M: Method>(&mut self, target: Target, params: M::Params, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let request = target.request::<M>(params, cx);
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                page.error = result.err().map(|error| error.to_string());
                if page.error.is_none() {
                    page.editing_device = None;
                    page.editing_machine = false;
                    if M::NAME == "backend.identity.set" {
                        page.select_target(page.detail.clone(), page.selected.clone(), cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn add(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let port = match parse_port(self.port.read(cx).text()) {
            Ok(port) => port,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let target = self.target.read(cx).text().trim().to_owned();
        if target.is_empty() {
            self.error = Some("Enter an SSH target".into());
            cx.notify();
            return;
        }
        let name = self.name.read(cx).text().trim().to_owned();
        self.run_setup(
            SshSetupRunParams {
                job_id: uuid::Uuid::new_v4().to_string(),
                target,
                port,
                name: (!name.is_empty()).then_some(name),
            },
            cx,
        );
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        let name = self.identity.read(cx).text().trim().to_owned();
        if let Some(problem) = minicode_app_client::rules::machines::machine_name_problem(&name) {
            self.error = Some(problem);
            cx.notify();
            return;
        }
        let icon = self.icon.read(cx).text().trim().to_owned();
        self.run_on::<BackendIdentitySet>(
            self.detail.clone(),
            BackendIdentityParams {
                name: (!name.is_empty()).then_some(name.clone()),
                clear_name: name.is_empty(),
                icon: (!icon.is_empty()).then_some(icon),
                clear_icon: false,
            },
            cx,
        );
    }

    #[cfg(test)]
    pub(crate) fn set_capture_jobs_state(
        &mut self,
        state: JobsActiveState,
        remote_agents: RemoteAgentStatusResult,
        cx: &mut Context<Self>,
    ) {
        self.capture_topology(cx);
        let start_text = state
            .battery_start_floor
            .map(|n| n.to_string())
            .unwrap_or_default();
        let stop_text = state
            .battery_stop_floor
            .map(|n| n.to_string())
            .unwrap_or_default();
        self.battery_start
            .update(cx, |field, cx| field.set_text(start_text, cx));
        self.battery_stop
            .update(cx, |field, cx| field.set_text(stop_text, cx));
        self.jobs_state = Some(state);
        self.remote_agents_status = Some(remote_agents);
        cx.notify();
    }

    fn save_device(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.editing_device.clone() else {
            return;
        };
        let name = self.device_name.read(cx).text().trim().to_owned();
        if let Some(problem) = minicode_app_client::rules::machines::device_name_problem(&name) {
            self.error = Some(problem);
            cx.notify();
            return;
        }
        let icon = self.device_icon.read(cx).text().trim().to_owned();
        self.run_on::<AuthDevicesUpdate>(
            self.local.clone(),
            DeviceUpdateParams {
                device_id: id,
                name: Some(name),
                icon: (!icon.is_empty()).then_some(icon),
            },
            cx,
        );
    }
}
pub fn app_build() -> Option<String> {
    backend_labels::build_label(
        Some(&minicode_release::app_release(env!("CARGO_PKG_VERSION"))),
        None,
    )
}
