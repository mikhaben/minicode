use minicode_connection::minicode_protocol::jobs::{
    Job, JobOutcome, JobRole, JobStatus, JobStopBy, JobsActiveState,
};
use minicode_ui::badge::BadgeTone;

pub const LOG_VIEW_MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobDisplayState {
    Waiting { position: Option<u32> },
    SendingSource,
    Running,
    StopPending,
    MachineOffline { last_state: String },
    Passed,
    Failed { code: i32 },
    Signaled { signal: i32 },
    Stopped { by: String },
    NotStarted { message: String },
    Lost { message: String },
}

impl JobDisplayState {
    pub fn label(&self) -> String {
        match self {
            JobDisplayState::Waiting {
                position: Some(pos),
            } => format!("Waiting #{pos}"),
            JobDisplayState::Waiting { position: None } => "Waiting".to_owned(),
            JobDisplayState::SendingSource => "Sending source".to_owned(),
            JobDisplayState::Running => "Running".to_owned(),
            JobDisplayState::StopPending => "Stopping".to_owned(),
            JobDisplayState::MachineOffline { last_state } => {
                format!("Machine offline ({last_state})")
            }
            JobDisplayState::Passed => "Passed".to_owned(),
            JobDisplayState::Failed { code } => format!("Failed (exit {code})"),
            JobDisplayState::Signaled { signal } => format!("Failed (signal {signal})"),
            JobDisplayState::Stopped { by } => format!("Stopped ({by})"),
            JobDisplayState::NotStarted { .. } => "Not started".to_owned(),
            JobDisplayState::Lost { .. } => "Lost".to_owned(),
        }
    }

    pub fn tone(&self) -> BadgeTone {
        match self {
            JobDisplayState::Waiting { .. } | JobDisplayState::SendingSource => BadgeTone::Neutral,
            JobDisplayState::Running | JobDisplayState::Passed => BadgeTone::Ok,
            JobDisplayState::StopPending
            | JobDisplayState::MachineOffline { .. }
            | JobDisplayState::Stopped { .. } => BadgeTone::Warn,
            JobDisplayState::Failed { .. }
            | JobDisplayState::Signaled { .. }
            | JobDisplayState::NotStarted { .. }
            | JobDisplayState::Lost { .. } => BadgeTone::Bad,
        }
    }

    pub fn is_finished(&self) -> bool {
        matches!(
            self,
            JobDisplayState::Passed
                | JobDisplayState::Failed { .. }
                | JobDisplayState::Signaled { .. }
                | JobDisplayState::Stopped { .. }
                | JobDisplayState::NotStarted { .. }
                | JobDisplayState::Lost { .. }
        )
    }
}

pub fn stop_by_label(by: JobStopBy) -> String {
    match by {
        JobStopBy::User => "by user".to_owned(),
        JobStopBy::Agent => "by agent".to_owned(),
        JobStopBy::Timeout => "timeout".to_owned(),
        JobStopBy::Battery => "battery".to_owned(),
        JobStopBy::MaxWait => "max wait".to_owned(),
        JobStopBy::OwnerGone => "caller exited".to_owned(),
        JobStopBy::Unknown => "stopped".to_owned(),
    }
}

fn raw_active_label(job: &Job) -> String {
    if job.stop_requested.is_some() {
        return "stopping".to_owned();
    }
    match job.status {
        JobStatus::Preparing => "sending source".to_owned(),
        JobStatus::Queued => match job.queue_position {
            Some(pos) => format!("waiting #{pos}"),
            None => "waiting".to_owned(),
        },
        JobStatus::Starting | JobStatus::Running => "running".to_owned(),
        JobStatus::Ended | JobStatus::Unknown => "unknown".to_owned(),
    }
}

pub fn classify_job(job: &Job, machine_offline: bool) -> JobDisplayState {
    if job.status != JobStatus::Ended {
        if machine_offline && job.role == JobRole::Origin {
            return JobDisplayState::MachineOffline {
                last_state: raw_active_label(job),
            };
        }
        if job.stop_requested.is_some() {
            return JobDisplayState::StopPending;
        }
        return match job.status {
            JobStatus::Preparing => JobDisplayState::SendingSource,
            JobStatus::Queued => JobDisplayState::Waiting {
                position: job.queue_position,
            },
            JobStatus::Starting | JobStatus::Running | JobStatus::Unknown => {
                JobDisplayState::Running
            }
            JobStatus::Ended => unreachable!(),
        };
    }
    match &job.outcome {
        Some(JobOutcome::Exited { code: 0 }) => JobDisplayState::Passed,
        Some(JobOutcome::Exited { code }) => JobDisplayState::Failed { code: *code },
        Some(JobOutcome::Signaled { signal }) => JobDisplayState::Signaled { signal: *signal },
        Some(JobOutcome::Stopped { by }) => JobDisplayState::Stopped {
            by: stop_by_label(*by),
        },
        Some(JobOutcome::NotStarted { message }) => JobDisplayState::NotStarted {
            message: message.clone(),
        },
        Some(JobOutcome::Lost { message }) => JobDisplayState::Lost {
            message: message.clone(),
        },
        Some(JobOutcome::Unknown) | None => JobDisplayState::Lost {
            message: "ended without an outcome".to_owned(),
        },
    }
}

pub fn can_stop(job: &Job) -> bool {
    job.status != JobStatus::Ended
}

pub fn local_output_notice(job: &Job) -> Option<&'static str> {
    (job.role == JobRole::Local).then_some("Output is in the session that started this job.")
}

pub fn machine_slots_label(state: &JobsActiveState) -> String {
    let running = state
        .running
        .iter()
        .filter(|job| job.role != JobRole::Origin)
        .count() as u32
        + state.other_apps_running;
    let queued = state
        .queued
        .iter()
        .filter(|job| job.role != JobRole::Origin)
        .count() as u32
        + state.other_apps_queued;
    let mut parts = vec![format!("{running}/{} slots", state.slots)];
    if queued > 0 {
        parts.push(format!("{queued} queued"));
    }
    if state.paused {
        parts.push("paused".to_owned());
    }
    if state.battery_blocked.is_some() {
        parts.push("battery hold".to_owned());
    }
    if state.update_reserved {
        parts.push("update pending".to_owned());
    }
    parts.join(" · ")
}

#[derive(Debug, Clone)]
pub struct LogBuffer {
    max_bytes: usize,
    bytes: Vec<u8>,
    dropped_bytes: u64,
    next_offset: u64,
}

impl Default for LogBuffer {
    fn default() -> Self {
        Self::new(LOG_VIEW_MAX_BYTES)
    }
}

impl LogBuffer {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes: max_bytes.max(1),
            bytes: Vec::new(),
            dropped_bytes: 0,
            next_offset: 0,
        }
    }

    pub fn clear(&mut self) {
        self.bytes.clear();
        self.dropped_bytes = 0;
        self.next_offset = 0;
    }

    pub fn append_chunk(&mut self, offset: u64, dropped_before: u64, chunk: &[u8]) {
        if dropped_before > self.dropped_bytes {
            self.dropped_bytes = dropped_before;
        }
        if offset < self.next_offset {
            let overlap = (self.next_offset - offset) as usize;
            if overlap >= chunk.len() {
                return;
            }
            self.push_bytes(&chunk[overlap..]);
        } else {
            if offset > self.next_offset {
                self.dropped_bytes = self.dropped_bytes.saturating_add(offset - self.next_offset);
            }
            self.push_bytes(chunk);
        }
        self.next_offset = offset.saturating_add(chunk.len() as u64);
    }

    pub fn replace_tail(&mut self, text: &str, dropped_before: u64) {
        self.bytes.clear();
        self.dropped_bytes = dropped_before;
        self.push_bytes(text.as_bytes());
        self.next_offset = dropped_before.saturating_add(text.len() as u64);
    }

    fn push_bytes(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if data.len() >= self.max_bytes {
            let excess = self
                .bytes
                .len()
                .saturating_add(data.len().saturating_sub(self.max_bytes));
            self.dropped_bytes = self.dropped_bytes.saturating_add(excess as u64);
            self.bytes.clear();
            let start = data.len() - self.max_bytes;
            self.bytes.extend_from_slice(&data[start..]);
            return;
        }
        let total = self.bytes.len().saturating_add(data.len());
        if total > self.max_bytes {
            let drop = total - self.max_bytes;
            self.bytes.drain(..drop);
            self.dropped_bytes = self.dropped_bytes.saturating_add(drop as u64);
        }
        self.bytes.extend_from_slice(data);
    }

    pub fn bytes_len(&self) -> usize {
        self.bytes.len()
    }

    pub fn dropped_bytes(&self) -> u64 {
        self.dropped_bytes
    }

    pub fn text(&self) -> String {
        let slice = trim_leading_utf8_continuation(&self.bytes);
        String::from_utf8_lossy(slice).into_owned()
    }
}

fn trim_leading_utf8_continuation(bytes: &[u8]) -> &[u8] {
    let mut start = 0;
    while start < bytes.len() && (bytes[start] & 0b1100_0000) == 0b1000_0000 {
        start += 1;
    }
    &bytes[start..]
}
