use minicode_app_client::rules::labels::app_label;
use minicode_app_client::rules::monitor::{
    MeterTone, format_bytes, format_disk_bytes, meter_tone, running_summary, used_percent,
};
use minicode_protocol::auth::DeviceView;
use minicode_protocol::backend::RunningWork;
use minicode_protocol::monitor::MachineStats;

pub const CPU_BARS: usize = 36;

pub fn cpu_bars(samples: &[f64]) -> Vec<Option<f64>> {
    let recent = &samples[samples.len().saturating_sub(CPU_BARS)..];
    std::iter::repeat_n(None, CPU_BARS - recent.len())
        .chain(recent.iter().map(|value| Some(value.clamp(0., 100.))))
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct MachineMeter {
    pub label: &'static str,
    pub percent: Option<f64>,
    pub foot: String,
    pub tone: MeterTone,
}

fn meter(label: &'static str, foot: String, percent: Option<f64>) -> MachineMeter {
    MachineMeter {
        label,
        foot,
        percent,
        tone: percent.map_or(MeterTone::Normal, meter_tone),
    }
}

pub fn machine_meters(stats: &MachineStats) -> Vec<MachineMeter> {
    let memory = &stats.memory;
    stats
        .gpus
        .iter()
        .map(|gpu| meter("GPU", gpu.name.clone(), gpu.usage_percent.map(f64::from)))
        .chain(std::iter::once(meter(
            "Memory",
            format!(
                "{} of {}",
                format_bytes(memory.used_bytes),
                format_bytes(memory.total_bytes)
            ),
            Some(used_percent(memory.used_bytes, memory.total_bytes)),
        )))
        .chain(stats.disk.iter().map(|disk| {
            meter(
                "Disk",
                format!(
                    "{} free of {}",
                    format_disk_bytes(disk.total_bytes.saturating_sub(disk.used_bytes)),
                    format_disk_bytes(disk.total_bytes)
                ),
                Some(used_percent(disk.used_bytes, disk.total_bytes)),
            )
        }))
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MachineService {
    pub installed: bool,
    pub state: String,
    pub candidate: Option<String>,
    pub busy: Option<String>,
    pub detail: Option<String>,
    pub compared: bool,
    pub protocol_changes: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalServiceInfo {
    pub installed: bool,
    pub state: String,
    pub state_detail: Option<String>,
    pub candidate: String,
    pub detail: Option<String>,
    pub installed_protocol: Option<u32>,
    pub candidate_protocol: Option<u32>,
}

pub fn machine_service(
    info: Option<&LocalServiceInfo>,
    busy: Option<&str>,
) -> Option<MachineService> {
    let info = info?;
    let detail = info
        .state_detail
        .clone()
        .filter(|detail| !detail.is_empty() && Some(detail) != info.detail.as_ref());
    let compared = info.installed_protocol.is_some() && info.candidate_protocol.is_some();
    Some(MachineService {
        installed: info.installed,
        state: info.state.clone(),
        candidate: Some(info.candidate.clone()),
        busy: busy.map(str::to_owned),
        detail,
        compared,
        protocol_changes: compared && info.installed_protocol != info.candidate_protocol,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MachineNotice {
    UpdateReady { waiting: bool },
    UpdateAvailable,
    AppOutdated,
    UpdateFailed { detail: String },
}

const HELD_BY_WORK: &str = "running work holds the update";

pub fn machine_notice(
    service: Option<&MachineService>,
    refusal: Option<&str>,
) -> Option<MachineNotice> {
    let candidate = service
        .filter(|service| service.compared)
        .and_then(|service| service.candidate.as_deref());
    if refusal == Some("app_outdated") || candidate == Some("older") {
        return Some(MachineNotice::AppOutdated);
    }
    let service = service.filter(|service| service.installed)?;
    if service.state == "update_pending"
        && service
            .detail
            .as_deref()
            .is_none_or(|detail| detail.starts_with(HELD_BY_WORK))
    {
        return Some(MachineNotice::UpdateReady { waiting: true });
    }
    if service.state == "failed" || !matches!(candidate, Some("newer" | "unordered")) {
        return None;
    }
    if let Some(detail) = &service.detail {
        return Some(MachineNotice::UpdateFailed {
            detail: detail.clone(),
        });
    }
    Some(if candidate == Some("newer") {
        MachineNotice::UpdateReady { waiting: false }
    } else {
        MachineNotice::UpdateAvailable
    })
}

pub fn machine_notice_line(notice: &MachineNotice, service: Option<&MachineService>) -> String {
    let line = match notice {
        MachineNotice::UpdateReady { waiting: true } => {
            "Update ready, waiting for running work".to_owned()
        }
        MachineNotice::UpdateReady { waiting: false } => "Update ready".to_owned(),
        MachineNotice::UpdateAvailable => {
            "Update available: this app bundles a different build".to_owned()
        }
        MachineNotice::AppOutdated => {
            "This app is older than its backend. Install the latest MiniBot.".to_owned()
        }
        MachineNotice::UpdateFailed { detail } => format!("Update not installed: {detail}"),
    };
    match service {
        Some(service) if service.state != "running" && service.state != "update_pending" => {
            format!("{} · {line}", machine_state(true, false, Some(service)))
        }
        _ => line,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineUpdatePlan {
    pub force: bool,
    pub confirm: bool,
    pub stops: Option<String>,
}

pub fn machine_update_plan(
    service: Option<&MachineService>,
    running: Option<&RunningWork>,
) -> MachineUpdatePlan {
    let Some(service) =
        service.filter(|service| service.state == "running" || service.state == "update_pending")
    else {
        return MachineUpdatePlan {
            force: true,
            confirm: false,
            stops: None,
        };
    };
    let stops = match running {
        Some(running) => running_summary(Some(running)),
        None => Some("any running work".to_owned()),
    };
    let force = stops.is_some()
        || service.candidate.as_deref() == Some("unordered")
        || service.protocol_changes
        || matches!(
            machine_notice(Some(service), None),
            Some(MachineNotice::UpdateFailed { .. })
        );
    MachineUpdatePlan {
        force,
        confirm: force,
        stops,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MachineControl {
    Disconnect,
    Start,
    Restart,
    Stop,
    Update,
    Refresh,
}

impl MachineControl {
    pub fn as_str(self) -> &'static str {
        match self {
            MachineControl::Disconnect => "disconnect",
            MachineControl::Start => "start",
            MachineControl::Restart => "restart",
            MachineControl::Stop => "stop",
            MachineControl::Update => "update",
            MachineControl::Refresh => "refresh",
        }
    }
}

pub fn machine_controls(local: bool, service: Option<&MachineService>) -> Vec<MachineControl> {
    if !local {
        return vec![MachineControl::Disconnect];
    }
    let Some(service) = service else {
        return vec![MachineControl::Refresh];
    };
    if !service.installed {
        return vec![MachineControl::Start];
    }
    match service.state.as_str() {
        "starting" => return Vec::new(),
        "starting_overdue" => return vec![MachineControl::Restart],
        _ => {}
    }
    let mut controls = Vec::new();
    if matches!(service.candidate.as_deref(), Some("newer" | "unordered")) {
        controls.push(MachineControl::Update);
    }
    if service.state == "running" || service.state == "update_pending" {
        controls.extend([MachineControl::Restart, MachineControl::Stop]);
    } else {
        controls.push(MachineControl::Start);
        if service.state == "failed" {
            controls.push(MachineControl::Refresh);
        }
    }
    controls
}

pub fn machine_state(local: bool, online: bool, service: Option<&MachineService>) -> String {
    if !local {
        return if online { "Online" } else { "Offline" }.to_owned();
    }
    let Some(service) = service else {
        return "Checking…".to_owned();
    };
    if let Some(busy) = service.busy.as_deref().filter(|busy| !busy.is_empty()) {
        let mut letters = busy.chars();
        let first = letters.next().map(|first| first.to_uppercase().to_string());
        return format!("{}{}…", first.unwrap_or_default(), letters.as_str());
    }
    if !service.installed {
        return "Not installed".to_owned();
    }
    if service.state == "running" && service.detail.is_none() {
        match service.candidate.as_deref() {
            Some("newer") => return "Update ready".to_owned(),
            Some("unordered") => return "Update available".to_owned(),
            _ => {}
        }
    }
    match service.state.as_str() {
        "running" => "Running",
        "update_pending" => "Update pending",
        "stopped" => "Stopped",
        "starting" | "starting_overdue" => "Starting…",
        "failed" => "Failed",
        _ => "Unknown",
    }
    .to_owned()
}

pub fn can_rename_device(local: bool, own: Option<&str>, device: &DeviceView) -> bool {
    local || own == Some(device.device_id.as_str())
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceGroup<'d> {
    pub app: String,
    pub label: String,
    pub devices: Vec<&'d DeviceView>,
}

pub fn device_groups(devices: &[DeviceView]) -> Vec<DeviceGroup<'_>> {
    let mut groups: Vec<DeviceGroup> = Vec::new();
    for device in devices {
        let app = device.app.as_str();
        match groups.iter_mut().find(|group| group.app == app) {
            Some(group) => group.devices.push(device),
            None => groups.push(DeviceGroup {
                app: app.to_owned(),
                label: if app == "minibot" {
                    "MiniBot".to_owned()
                } else {
                    app_label(app).to_owned()
                },
                devices: vec![device],
            }),
        }
    }
    groups
}

pub fn device_count_label(count: Option<usize>) -> String {
    match count {
        None => "Loading devices…".to_owned(),
        Some(1) => "1 device".to_owned(),
        Some(count) => format!("{count} devices"),
    }
}
