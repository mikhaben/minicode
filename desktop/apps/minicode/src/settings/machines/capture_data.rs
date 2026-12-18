use super::*;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_desktop_service::status::{
    Candidate, CandidateBuild, Fault, LastInstall, Outcome,
};
use minicode_connection::minicode_desktop_service::{Order, ServiceStatus, State};
use minicode_connection::peers::Peer;
use serde_json::json;

pub(super) struct Captured {
    pub service: ServiceStatus,
    pub peers: Vec<Peer>,
    pub order: Vec<topology::Selected>,
}

impl MachinesPage {
    #[cfg(test)]
    pub(crate) fn capture_refused_ssh(&mut self, cx: &mut Context<Self>) {
        self.selected = topology::Selected::Ssh("workshop".into());
        self.description = self
            .descriptions
            .get(&MachineId("settings-ssh:workshop".into()))
            .cloned();
        cx.notify();
    }

    pub(crate) fn capture_topology(&mut self, cx: &mut Context<Self>) {
        self.feed = None;
        self.devices_feed = None;
        self.identity_load = None;
        self.settings_feed = None;
        self.detail_feeds.clear();
        self.stream_errors.clear();
        self.services = None;
        self.selected = topology::Selected::Hub;
        let now = jiff::Timestamp::now().as_millisecond();
        let day = 24 * 60 * 60 * 1000;
        let description: BackendDescription = serde_json::from_value(json!({
            "environmentId":"capture-air", "bootId":"capture", "build":"a3f9c1e",
            "namespace":"dev", "platform":"darwin", "arch":"aarch64", "capabilities":[],
            "homeDir":"/synthetic/home", "defaultCwd":"/synthetic", "hostName":"travel-mac.example.test",
            "name":"Travel Mac", "icon":"laptop", "harnesses":[]
        })).expect("React Connections hub fixture");
        self.hub_description = Some(description.clone());
        self.description = Some(description.clone());
        self.status = Some(serde_json::from_value(json!({
            "state":"running", "bootId":"capture", "startedAt":now - 3 * day - 2 * 60 * 60 * 1000,
            "running":{"kinds":{"session":2,"terminal":1,"automationLaunch":1},"total":4},
            "updateReserved":false, "name":"Travel Mac", "icon":"laptop"
        })).expect("React Connections running fixture"));
        self.settings_loaded = true;
        self.cpu_samples = monitor_history(16., 7);
        self.gpu_samples = monitor_history(7., 8);
        let gb = 1024_u64.pow(3) as f64;
        self.stats = Some(serde_json::from_value(json!({
            "cpu":{"cores":8,"model":"Apple M1","usagePercent":self.cpu_samples.last().copied().expect("CPU fixture") as u8},
            "gpus":[{"name":"Apple M1","usagePercent":self.gpu_samples.last().copied().expect("GPU fixture") as u8}],
            "memory":{"usedBytes":(9.8 * gb) as u64,"totalBytes":16 * 1024_u64.pow(3)},
            "disk":{"usedBytes":(245.1 * gb) as u64,"totalBytes":(494.4 * gb) as u64}
        })).expect("React mixed monitor fixture"));
        self.monitor_received = true;
        self.machines = serde_json::from_value(json!([
            {"id":"relay","name":"Build relay","ssh":{"target":"alex@build-relay.example.test","port":22},"environmentId":"capture-relay","target":"linux-x64","createdAt":now - 2 * day,"connection":"connected"},
            {"id":"workshop","name":"Workshop server","ssh":{"target":"alex@192.0.2.40","port":22},"environmentId":"capture-workshop","target":"linux-x64","createdAt":now - day,"connection":"offline","problem":{"kind":"auth_refused","message":"SSH refused the key for alex@192.0.2.40. Reconnect to sign in with a password."}},
            {"id":"pi","name":"Lab Pi","ssh":{"target":"alex@lab-pi.example.test","port":22},"environmentId":"capture-pi","target":"linux-arm64","createdAt":now - 12 * day,"connection":"offline","problem":{"kind":"protocol_mismatch","message":"Update required"}}
        ])).expect("React Connections mixed SSH fixture");
        for (id, name, icon, arch) in [
            ("relay", "Build relay", "cloud", "x86_64"),
            ("workshop", "Workshop server", "server", "x86_64"),
            ("pi", "Lab Pi", "cpu", "aarch64"),
        ] {
            self.descriptions.insert(
                MachineId(format!("settings-ssh:{id}")),
                BackendDescription {
                    environment_id: format!("capture-{id}"),
                    name: Some(name.into()),
                    icon: Some(icon.into()),
                    platform: minicode_connection::minicode_protocol::backend::Platform::Linux,
                    arch: arch.into(),
                    ..description.clone()
                },
            );
        }
        self.devices = serde_json::from_value(json!([
            {"deviceId":"d1","name":"Alex’s iPhone","kind":"mobile","app":"minibot","createdAt":now - 3 * day,"lastSeenAt":now,"online":true},
            {"deviceId":"d2","name":"Studio desktop","kind":"desktop","app":"minicode","icon":"office","createdAt":now - 2 * day,"lastSeenAt":now - 8 * 60 * 60 * 1000,"online":false,"expiresAt":now + 89 * day},
            {"deviceId":"d3","name":"Workshop browser","kind":"web","app":"minicode","createdAt":now - 2 * day,"lastSeenAt":now - 3 * day,"online":false,"expiresAt":now + 87 * day}
        ])).expect("React Connections device fixture");
        self.captured = Some(Captured {
            service: serde_json::from_value(json!({
                "namespace": "prod", "state": "running", "installed": true, "stopRequested": false,
                "installedBuild": { "buildId": "capture-installed", "version": "0.1.0", "protocol": 1 },
                "runningBuild": { "buildId": "capture-installed", "protocol": 1 },
                "runningWork": 0,
                "candidate": {
                    "build": { "buildId": "capture-installed", "version": "0.1.0", "protocol": 1 },
                    "order": "same", "protocolDiffers": false
                }
            }))
            .expect("Connections hub service fixture"),
            peers: vec![Peer {
                device_id: "capture-m1".into(),
                environment_id: "m1".into(),
                name: "Studio Mac".into(),
                base_url: "https://studio-mac.tailnet.example.test".into(),
                state: "paired".into(),
            }],
            order: vec![
                topology::Selected::Ssh("relay".into()),
                topology::Selected::Peer("m1".into()),
                topology::Selected::Ssh("workshop".into()),
                topology::Selected::Ssh("pi".into()),
            ],
        });
        cx.notify();
    }
}

pub(crate) const HUB_FIXTURES: [&str; 7] = [
    "update-ready",
    "update-available",
    "app-outdated",
    "update-refused",
    "starting",
    "stopped",
    "failed",
];

fn candidate(order: Order) -> Option<Candidate> {
    Some(Candidate {
        build: CandidateBuild {
            build_id: "capture-bundled".into(),
            version: "0.2.0".into(),
            protocol: 1,
        },
        order,
        protocol_differs: false,
    })
}

impl MachinesPage {
    pub(crate) fn capture_hub(&mut self, fixture: &str, cx: &mut Context<Self>) {
        let Some(captured) = self.captured.as_mut() else {
            return;
        };
        let service = &mut captured.service;
        match fixture {
            "update-ready" => {
                service.candidate = candidate(Order::Newer);
                service.running_work = Some(2);
            }
            "update-available" => service.candidate = candidate(Order::Unordered),
            "app-outdated" => service.candidate = candidate(Order::Older),
            "update-refused" => {
                service.candidate = candidate(Order::Newer);
                service.last_install = Some(LastInstall {
                    build_id: "capture-bundled".into(),
                    at: 1,
                    outcome: Outcome::RolledBack,
                    reason: Some("service_not_started".into()),
                    message: Some("schema_changed: this build cannot open /Users/alex/.minicode/minicode.db: the stored schema differs from this build's; the previous build is serving again. Taking this build needs a database reset (DEV.md, Data folders)".into()),
                });
            }
            "starting" => service.state = State::Starting,
            "stopped" => service.state = State::Stopped,
            "failed" => {
                service.state = State::Failed;
                service.fault = Some(Fault {
                    reason: "restart_cap".into(),
                    message: "The service exited 5 times in a row, so launchd stopped restarting it. Last error: port 3785 is already in use.".into(),
                    at: None,
                    build: None,
                });
            }
            _ => return,
        }
        if !matches!(fixture, "starting" | "stopped" | "failed") {
            return cx.notify();
        }
        self.status = None;
        cx.notify();
    }
}

fn monitor_history(base: f64, mut state: i64) -> Vec<f64> {
    let mut random = || {
        state = (state * 16807) % 2147483647;
        state as f64 / 2147483647.
    };
    let mut last = base;
    (0..60)
        .map(|_| {
            let mut value = last + (random() - 0.5) * 14. + (base - last) * 0.25;
            if random() < 0.06 {
                value += 30. + random() * 30.;
            }
            last = value.round().clamp(2., 99.);
            last
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_mixed_capture_has_the_same_live_monitor_samples_as_react(cx: &mut gpui::TestAppContext) {
        let fixture = crate::settings::flow_tests::Fixture::new(cx);
        let page = cx.new(|cx| MachinesPage::new(fixture.machine.clone(), cx));
        page.update(cx, |page, cx| {
            page.capture_topology(cx);
            let stats = page.stats.as_ref().expect("React mixed fixture is live");
            assert!(page.monitor_received);
            assert_eq!(stats.cpu.model, "Apple M1");
            assert_eq!(stats.cpu.usage_percent, 38);
            assert_eq!(stats.gpus[0].usage_percent, Some(29));
            assert_eq!(page.cpu_samples.len(), 60);
            assert_eq!(page.gpu_samples.len(), 60);
        });
    }
}
