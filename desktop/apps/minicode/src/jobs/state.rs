use std::collections::{HashMap, VecDeque};

use gpui::SharedString;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::jobs::{
    Job, JobOutcome, JobRole, JobStatus, JobStopBy, JobStopResult, JobsActiveState,
    RemoteMachineJobsStatus,
};
use minicode_connection::minicode_protocol::remote::{Machine as RemoteMachine, MachineConnection};
use minicode_connection::minicode_protocol::remote_agents::{RemoteAgentLink, RemoteChildState};
use minicode_ui::badge::BadgeTone;
use minicode_ui::list::Row;

pub const LOG_VIEW_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const LOG_LINE_MAX_BYTES: usize = 4 * 1024;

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

pub fn is_job_machine_offline(
    job: &Job,
    remote_machines: &[RemoteMachineJobsStatus],
    machines: &[RemoteMachine],
) -> bool {
    if job.role != JobRole::Origin {
        return false;
    }
    let Some(env_id) = job.machine_id.as_deref() else {
        return false;
    };
    if let Some(remote) = remote_machines.iter().find(|m| m.environment_id == env_id) {
        return !remote.online;
    }
    machines
        .iter()
        .find(|m| m.environment_id == env_id)
        .is_some_and(|m| m.connection != MachineConnection::Connected)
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
    job.status != JobStatus::Ended && job.stop_requested.is_none()
}

pub fn job_machine(job: &Job) -> Option<&str> {
    (job.role == JobRole::Origin)
        .then_some(job.machine_id.as_deref())
        .flatten()
}

pub fn stop_label(job: &Job) -> &'static str {
    if job.status == JobStatus::Queued {
        "Unqueue"
    } else {
        "Stop"
    }
}

pub fn queue_removed(job: &Job) -> bool {
    job.started_at.is_none()
        && job.queued_at.is_some()
        && matches!(
            job.outcome,
            Some(JobOutcome::Stopped {
                by: JobStopBy::User
            })
        )
}

enum StopRequest {
    Pending,
    Accepted(Box<Job>),
    Failed(String),
}

#[derive(Default)]
pub struct StopRequests(HashMap<String, StopRequest>);

impl StopRequests {
    pub fn start(&mut self, job: &Job) -> bool {
        if !self.can_request(job) {
            return false;
        }
        self.0.insert(job.id.clone(), StopRequest::Pending);
        true
    }

    pub fn can_request(&self, job: &Job) -> bool {
        can_stop(job)
            && !matches!(
                self.0.get(&job.id),
                Some(StopRequest::Pending | StopRequest::Accepted(_))
            )
    }

    pub fn pending(&self, job: &Job) -> bool {
        can_stop(job) && matches!(self.0.get(&job.id), Some(StopRequest::Pending))
    }

    pub fn error(&self, job: &Job) -> Option<&str> {
        match self.0.get(&job.id) {
            Some(StopRequest::Failed(error)) => Some(error),
            _ => None,
        }
    }

    pub fn finish(&mut self, id: String, label: &str, result: Result<JobStopResult, CommandError>) {
        let Some(request @ StopRequest::Pending) = self.0.get_mut(&id) else {
            return;
        };
        *request = match result {
            Ok(result) if !can_stop(&result.job) => StopRequest::Accepted(Box::new(result.job)),
            Ok(_) => StopRequest::Failed(format!("{label} was not confirmed. Try again.")),
            Err(error) => StopRequest::Failed(format!("{label} failed. {error}")),
        };
    }

    pub fn job<'a>(&'a self, observed: &'a Job) -> &'a Job {
        match self.0.get(&observed.id) {
            Some(StopRequest::Accepted(job)) if can_stop(observed) => job,
            _ => observed,
        }
    }

    pub fn reconcile<'a>(&mut self, jobs: impl IntoIterator<Item = &'a Job>) {
        let known: HashMap<_, _> = jobs.into_iter().map(|job| (job.id.as_str(), job)).collect();
        self.0
            .retain(|id, _| known.get(id.as_str()).is_some_and(|job| can_stop(job)));
    }
}

pub fn local_output_notice(job: &Job) -> Option<&'static str> {
    (job.role == JobRole::Local).then_some(if job.session_id.is_some() {
        "Check the session that started this job for its output."
    } else {
        "Check the terminal that started this job for its output."
    })
}

pub fn remote_child_state_label(state: RemoteChildState) -> &'static str {
    match state {
        RemoteChildState::Preparing => "Starting",
        RemoteChildState::Running => "Running",
        RemoteChildState::WaitingForUser => "Waiting for you",
        RemoteChildState::Idle => "Idle",
        RemoteChildState::Offline => "Offline",
        RemoteChildState::Stopped => "Stopped",
        RemoteChildState::Failed => "Failed",
        RemoteChildState::Archiving => "Archiving",
        RemoteChildState::Archived => "Archived",
        RemoteChildState::Unknown => "Unknown",
    }
}

pub fn is_discarding_checkout(child: &RemoteAgentLink) -> bool {
    child.kept_on_remote && child.state == RemoteChildState::Archiving
}

pub fn can_discard_checkout(child: &RemoteAgentLink) -> bool {
    child.kept_on_remote && child.state != RemoteChildState::Archiving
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
pub struct LogLine {
    pub id: u64,
    raw: Vec<u8>,
    pub text: SharedString,
    pub signature: u64,
    ended_with_newline: bool,
    sealed: bool,
}

impl LogLine {
    fn new(id: u64, raw: Vec<u8>, ended_with_newline: bool, sealed: bool, signature: u64) -> Self {
        let text = decode_line_text(&raw, ended_with_newline);
        Self {
            id,
            raw,
            text,
            signature,
            ended_with_newline,
            sealed,
        }
    }

    fn append(&mut self, bytes: &[u8], ended_with_newline: bool, sealed: bool, signature: u64) {
        self.raw.extend_from_slice(bytes);
        self.ended_with_newline = ended_with_newline;
        self.sealed = sealed;
        self.text = decode_line_text(&self.raw, self.ended_with_newline);
        self.signature = signature;
    }

    fn trim_front(&mut self, drop: usize, signature: u64) {
        self.raw.drain(..drop);
        self.text = decode_line_text(&self.raw, self.ended_with_newline);
        self.signature = signature;
    }
}

fn utf8_safe_prefix_len(slice: &[u8], max_len: usize) -> usize {
    if slice.len() <= max_len {
        return slice.len();
    }
    let mut end = max_len;
    while end > 0 && (slice[end] & 0b1100_0000) == 0b1000_0000 {
        end -= 1;
    }
    end
}

fn decode_line_text(raw: &[u8], ended_with_newline: bool) -> SharedString {
    let mut slice = trim_leading_utf8_continuation(raw);
    if ended_with_newline && slice.last() == Some(&b'\n') {
        slice = &slice[..slice.len() - 1];
    }
    if slice.last() == Some(&b'\r') {
        slice = &slice[..slice.len() - 1];
    }
    SharedString::from(String::from_utf8_lossy(slice).into_owned())
}

fn trailing_incomplete_utf8_len(bytes: &[u8]) -> usize {
    let min_start = bytes.len().saturating_sub(3);
    for start in (min_start..bytes.len()).rev() {
        let b = bytes[start];
        if (b & 0b1100_0000) != 0b1000_0000 {
            return match std::str::from_utf8(&bytes[start..]) {
                Err(error) if error.error_len().is_none() => bytes.len() - start,
                _ => 0,
            };
        }
    }
    0
}

#[derive(Debug, Clone)]
pub struct LogBuffer {
    max_bytes: usize,
    lines: VecDeque<LogLine>,
    pending_utf8: Vec<u8>,
    total_bytes: usize,
    start_offset: u64,
    next_offset: u64,
    initialized: bool,
    next_line_id: u64,
    next_rev: u64,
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
            lines: VecDeque::new(),
            pending_utf8: Vec::new(),
            total_bytes: 0,
            start_offset: 0,
            next_offset: 0,
            initialized: false,
            next_line_id: 1,
            next_rev: 1,
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.pending_utf8.clear();
        self.total_bytes = 0;
        self.start_offset = 0;
        self.next_offset = 0;
        self.initialized = false;
    }

    pub fn append_chunk(&mut self, offset: u64, dropped_before: u64, chunk: &[u8]) -> bool {
        if !self.initialized {
            self.initialized = true;
            self.start_offset = offset.max(dropped_before);
            self.next_offset = offset;
        }
        let slice = if offset < self.next_offset {
            let overlap = (self.next_offset - offset) as usize;
            if overlap >= chunk.len() {
                return false;
            }
            &chunk[overlap..]
        } else {
            if offset > self.next_offset {
                self.lines.clear();
                self.pending_utf8.clear();
                self.total_bytes = 0;
                self.start_offset = offset.max(dropped_before);
            }
            chunk
        };
        let end_offset = offset.saturating_add(chunk.len() as u64);
        self.next_offset = end_offset;
        if slice.is_empty() {
            return false;
        }
        let mut combined = std::mem::take(&mut self.pending_utf8);
        combined.extend_from_slice(slice);
        let hold = trailing_incomplete_utf8_len(&combined);
        let ready_len = combined.len() - hold;
        if hold > 0 {
            self.pending_utf8.extend_from_slice(&combined[ready_len..]);
        }
        if ready_len > 0 {
            self.push_bytes(&combined[..ready_len]);
        }
        true
    }

    pub fn finish_stream(&mut self) -> bool {
        if self.pending_utf8.is_empty() {
            return false;
        }
        let pending = std::mem::take(&mut self.pending_utf8);
        self.push_bytes(&pending);
        true
    }

    fn push_bytes(&mut self, data: &[u8]) {
        let mut cursor = 0;
        while cursor < data.len() {
            let rel_nl = data[cursor..].iter().position(|&b| b == b'\n');
            let (segment, seg_has_nl) = match rel_nl {
                Some(pos) => (&data[cursor..cursor + pos + 1], true),
                None => (&data[cursor..], false),
            };
            let open_space = self
                .lines
                .back()
                .filter(|line| !line.sealed)
                .map(|line| LOG_LINE_MAX_BYTES.saturating_sub(line.raw.len()));
            let (mut can_append, mut limit) = match open_space {
                Some(space) if space > 0 => (true, space),
                _ => (false, LOG_LINE_MAX_BYTES),
            };
            let mut take = utf8_safe_prefix_len(segment, limit);
            if take == 0 {
                if can_append && let Some(last) = self.lines.back_mut() {
                    last.sealed = true;
                }
                can_append = false;
                limit = LOG_LINE_MAX_BYTES;
                take = utf8_safe_prefix_len(segment, limit);
                if take == 0 {
                    take = limit.min(segment.len());
                }
            }
            let piece = &segment[..take];
            let ended = seg_has_nl && take == segment.len();
            let sealed = ended || take < segment.len() || piece.len() >= limit;
            cursor += take;
            self.total_bytes = self.total_bytes.saturating_add(take);
            let rev = self.bump_rev();
            if can_append && let Some(last) = self.lines.back_mut() {
                last.append(piece, ended, sealed, rev);
            } else {
                let id = self.next_line_id;
                self.next_line_id += 1;
                self.lines
                    .push_back(LogLine::new(id, piece.to_vec(), ended, sealed, rev));
            }
        }
        self.evict_to_budget();
    }

    fn evict_to_budget(&mut self) {
        while self.total_bytes > self.max_bytes {
            let excess = self.total_bytes - self.max_bytes;
            if self.lines.len() > 1 {
                let Some(front) = self.lines.pop_front() else {
                    break;
                };
                let len = front.raw.len();
                self.total_bytes = self.total_bytes.saturating_sub(len);
                self.start_offset = self.start_offset.saturating_add(len as u64);
            } else if let Some(only) = self.lines.front_mut() {
                let drop = excess.min(only.raw.len());
                let rev = self.next_rev;
                self.next_rev += 1;
                only.trim_front(drop, rev);
                self.total_bytes = self.total_bytes.saturating_sub(drop);
                self.start_offset = self.start_offset.saturating_add(drop as u64);
                break;
            } else {
                break;
            }
        }
    }

    fn bump_rev(&mut self) -> u64 {
        let rev = self.next_rev;
        self.next_rev += 1;
        rev
    }

    pub fn rows(&self) -> Vec<Row<u64>> {
        self.lines
            .iter()
            .map(|line| Row {
                key: line.id,
                signature: line.signature,
            })
            .collect()
    }

    pub fn matching_lines(&self, query: &str) -> Vec<(usize, u64)> {
        let query = query.to_lowercase();
        self.lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.text.to_lowercase().contains(&query))
            .map(|(index, line)| (index, line.id))
            .collect()
    }

    pub fn line(&self, ix: usize) -> Option<&LogLine> {
        self.lines.get(ix)
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn bytes_len(&self) -> usize {
        self.total_bytes + self.pending_utf8.len()
    }

    pub fn dropped_bytes(&self) -> u64 {
        self.start_offset
    }

    pub fn next_offset(&self) -> u64 {
        self.next_offset
    }

    pub fn text(&self) -> String {
        let mut raw = Vec::with_capacity(self.total_bytes + self.pending_utf8.len());
        for line in &self.lines {
            raw.extend_from_slice(&line.raw);
        }
        raw.extend_from_slice(&self.pending_utf8);
        let slice = trim_leading_utf8_continuation(&raw);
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
