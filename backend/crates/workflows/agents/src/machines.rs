use std::collections::BTreeSet;

use minicode_protocol::backend::{MachineStorage, StorageLevel};
use minicode_protocol::jobs::{Job, JobsActiveState};
use minicode_protocol::monitor::MachineStats;
use minicode_protocol::remote::{MachineConnection, SshTarget};
use minicode_sessions::agents::grants::TurnGrant;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::AgentCaller;
use crate::actions::from_backend;
use crate::contract::AgentFailure;
use crate::service::AgentService;
use minicode_kernel::SessionId;

pub const REMOTE_DISK_MIN_FREE_BYTES: u64 = 25 * 1024 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct MachineProblemInput<'a> {
    pub local: bool,
    pub connection: MachineConnection,
    pub storage: Option<&'a MachineStorage>,
    pub stats: Option<&'a MachineStats>,
    pub jobs: Option<&'a JobsActiveState>,
}

pub fn ssh_command(ssh: &SshTarget) -> String {
    match ssh.port {
        Some(port) => format!("ssh -p {port} {}", ssh.target),
        None => format!("ssh {}", ssh.target),
    }
}

pub fn value_or_unknown<T: Serialize>(value: Option<T>) -> Value {
    match value {
        Some(value) => serde_json::to_value(value).unwrap_or_else(|_| json!("unknown")),
        None => json!("unknown"),
    }
}

pub fn build_problems(input: &MachineProblemInput<'_>) -> Vec<String> {
    let mut problems = Vec::new();
    if !input.local && input.connection != MachineConnection::Connected {
        problems.push(
            "Machine is offline: remote jobs and subagents cannot start until it reconnects."
                .to_owned(),
        );
    }
    if let Some(storage) = input.storage {
        match storage.level {
            StorageLevel::Critical => {
                problems.push(
                    "Disk is critically low: new worktrees, remote jobs and uploads are refused."
                        .to_owned(),
                );
            }
            StorageLevel::Low => {
                problems.push("Disk is low: remote jobs are refused below 25 GB free.".to_owned());
            }
            StorageLevel::Ok | StorageLevel::Unknown => {
                if storage.available_bytes < REMOTE_DISK_MIN_FREE_BYTES {
                    problems
                        .push("Disk is low: remote jobs are refused below 25 GB free.".to_owned());
                }
            }
        }
    } else if let Some(disk) = input.stats.and_then(|stats| stats.disk.as_ref()) {
        let free = disk.total_bytes.saturating_sub(disk.used_bytes);
        if free < REMOTE_DISK_MIN_FREE_BYTES {
            problems.push("Disk is low: remote jobs are refused below 25 GB free.".to_owned());
        }
    }
    if let Some(jobs) = input.jobs {
        if jobs.paused {
            problems.push(
                "Job admission is paused: queued jobs wait until slots are raised above 0."
                    .to_owned(),
            );
        }
        if let Some(reason) = &jobs.battery_blocked {
            problems.push(format!(
                "Battery hold is active ({reason}): local job admission waits for power."
            ));
        }
        if jobs.update_reserved {
            problems.push(
                "Update is reserved: new jobs wait until the update finishes or is released."
                    .to_owned(),
            );
        }
        if !input.local && !jobs.accept_remote {
            problems.push(
                "Remote jobs are turned off on this machine: enable Accept jobs in Settings > Machines to send work here."
                    .to_owned(),
            );
        }
    }
    problems
}

pub fn filter_jobs_for_session(
    jobs: &[Job],
    allowed_sessions: &BTreeSet<String>,
) -> (Vec<Value>, u32) {
    let mut own = Vec::new();
    let mut other = 0_u32;
    for job in jobs {
        let visible = job
            .session_id
            .as_ref()
            .is_some_and(|sid| allowed_sessions.contains(sid));
        if visible {
            own.push(json!({
                "id": job.id,
                "title": job.title,
                "status": job.status,
                "queuePosition": job.queue_position,
                "sessionId": job.session_id,
                "locks": job.locks,
                "startedAt": job.started_at,
            }));
        } else {
            other += 1;
        }
    }
    (own, other)
}

impl AgentService {
    pub(crate) async fn machines_list(&self, grant: &TurnGrant) -> Result<Value, AgentFailure> {
        self.guard(grant)?;
        let caller = AgentCaller {
            app: grant.app,
            session: SessionId(grant.session_id.clone()),
            mode: grant.mode,
        };
        let result = self.machines.list(&caller).await.map_err(from_backend)?;
        self.guard(grant)?;
        Ok(result)
    }

    pub(crate) async fn machines_status(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        self.guard(grant)?;
        let caller = AgentCaller {
            app: grant.app,
            session: SessionId(grant.session_id.clone()),
            mode: grant.mode,
        };
        let name = input.get("name").and_then(Value::as_str);
        let result = self
            .machines
            .status(&caller, name)
            .await
            .map_err(from_backend)?;
        self.guard(grant)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_protocol::AppId;
    use minicode_protocol::jobs::{JobRole, JobStatus};

    fn sample_job(id: &str, title: &str, session_id: Option<&str>) -> Job {
        Job {
            id: id.to_owned(),
            seq: 1,
            role: JobRole::Local,
            app: AppId::MINICODE,
            machine_id: None,
            machine_name: None,
            origin_env: None,
            session_id: session_id.map(str::to_owned),
            project_id: None,
            cwd: "/tmp/p".to_owned(),
            rel_dir: None,
            title: title.to_owned(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            commit_sha: None,
            status: JobStatus::Running,
            queue_position: None,
            outcome: None,
            owner: None,
            process: None,
            detached: false,
            stop_requested: None,
            log_bytes: 0,
            files_count: 0,
            files: vec![],
            created_at: 1,
            queued_at: Some(1),
            started_at: Some(1),
            ended_at: None,
            updated_at: 1,
        }
    }

    #[test]
    fn filter_jobs_hides_unrelated_session_titles_behind_counts() {
        let allowed = BTreeSet::from(["parent".to_owned(), "child".to_owned()]);
        let jobs = [
            sample_job("j1", "mine", Some("parent")),
            sample_job("j2", "child-build", Some("child")),
            sample_job("j3", "secret-other-session", Some("stranger")),
            sample_job("j4", "bare-terminal", None),
        ];
        let (own, other) = filter_jobs_for_session(&jobs, &allowed);
        assert_eq!(own.len(), 2);
        assert_eq!(other, 2);
        let serialized = serde_json::to_string(&own).unwrap();
        assert!(!serialized.contains("secret-other-session"));
        assert!(!serialized.contains("bare-terminal"));
    }

    #[test]
    fn problems_describe_disk_offline_pause_and_remote_off() {
        let storage = MachineStorage {
            level: StorageLevel::Low,
            available_bytes: 10 * 1024 * 1024 * 1024,
            total_bytes: 500 * 1024 * 1024 * 1024,
            low_bytes: 30 * 1024 * 1024 * 1024,
            critical_bytes: 5 * 1024 * 1024 * 1024,
        };
        let jobs = JobsActiveState {
            slots: 0,
            slots_configured: Some(0),
            paused: true,
            running: vec![],
            queued: vec![],
            recent: vec![],
            other_apps_running: 0,
            other_apps_queued: 0,
            battery_blocked: Some("battery 12% is below 20%".to_owned()),
            battery_start_floor: Some(20),
            battery_stop_floor: Some(15),
            battery: minicode_protocol::jobs::JobBatteryState::Reading {
                percent: 12,
                charging: false,
            },
            slot_blocked_reason: None,
            update_reserved: false,
            accept_remote: false,
            accept_simulators: false,
            remote_machines: vec![],
        };
        let problems = build_problems(&MachineProblemInput {
            local: false,
            connection: MachineConnection::Offline,
            storage: Some(&storage),
            stats: None,
            jobs: Some(&jobs),
        });
        assert!(problems.iter().any(|p| p.contains("offline")));
        assert!(problems.iter().any(|p| p.contains("25 GB free")));
        assert!(problems.iter().any(|p| p.contains("paused")));
        assert!(problems.iter().any(|p| p.contains("Battery hold")));
        assert!(problems.iter().any(|p| p.contains("Accept jobs")));
    }

    #[test]
    fn ssh_command_includes_port_when_configured() {
        assert_eq!(
            ssh_command(&SshTarget {
                target: "dev@host.local".to_owned(),
                port: None,
            }),
            "ssh dev@host.local"
        );
        assert_eq!(
            ssh_command(&SshTarget {
                target: "dev@host.local".to_owned(),
                port: Some(2222),
            }),
            "ssh -p 2222 dev@host.local"
        );
    }
}
