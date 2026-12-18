use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Approvals {
    Allow,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Workload {
    EditorOpen(EditorOpen),
    SwitchSend(SwitchSend),
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditorOpen {
    pub kind: EditorOpenKind,
    pub file_bytes: usize,
    pub timeout_s: f64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub enum EditorOpenKind {
    #[serde(rename = "editor-open")]
    EditorOpen,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchSend {
    pub sessions: usize,
    pub switch_every_s: f64,
    pub send_every_s: f64,
    pub warmup_min: f64,
    pub measured_min: f64,
    pub close_sessions_at_end: bool,
    pub recovery_s: f64,
    pub approvals: Approvals,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Switch { index: usize },
    Send { number: usize },
    MeasureStart,
    CloseSessions,
    Exit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub at: Duration,
    pub action: Action,
}

fn seconds(name: &str, value: f64, positive: bool) -> Result<Duration, String> {
    let admitted = value.is_finite() && if positive { value > 0. } else { value >= 0. };
    if !admitted {
        let bound = if positive { "above 0" } else { "0 or more" };
        return Err(format!("{name} is {value}; it must be a number {bound}"));
    }
    Ok(Duration::from_secs_f64(value))
}

impl Workload {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let workload: Self = serde_json::from_str(&text)
            .map_err(|error| format!("{} is not a workload: {error}", path.display()))?;
        match &workload {
            Workload::SwitchSend(workload) => {
                workload.plan(workload.sessions)?;
            }
            Workload::EditorOpen(workload) => {
                if workload.file_bytes == 0 {
                    return Err("editor-open file_bytes must be above 0".into());
                }
                seconds("editor-open timeout_s", workload.timeout_s, true)?;
            }
        }
        Ok(workload)
    }

    pub fn prepare_device(&self, data_root: &Path) -> Result<(), String> {
        match self {
            Workload::SwitchSend(_) => crate::device::DeviceSettings::load(data_root)
                .set(crate::device::UNDO_SEND, "0")
                .map_err(String::from),
            Workload::EditorOpen(_) => Ok(()),
        }
    }
}

impl SwitchSend {
    pub fn plan(&self, available_sessions: usize) -> Result<Vec<Step>, String> {
        if self.sessions == 0 {
            return Err("sessions is 0; the workload needs at least one session".to_owned());
        }
        if available_sessions < self.sessions {
            return Err(format!(
                "the workload cycles {} sessions but the rail lists {available_sessions}",
                self.sessions
            ));
        }
        let switch_every = seconds("switch_every_s", self.switch_every_s, true)?;
        let send_every = seconds("send_every_s", self.send_every_s, true)?;
        let warmup = seconds("warmup_min", self.warmup_min * 60., false)?;
        let run = warmup + seconds("measured_min", self.measured_min * 60., false)?;
        let recovery = seconds("recovery_s", self.recovery_s, false)?;
        let mut steps = vec![Step {
            at: Duration::ZERO,
            action: Action::Switch { index: 0 },
        }];
        let mut switches = (1..)
            .map(|count: u32| (switch_every * count, count as usize))
            .take_while(|(at, _)| *at < run)
            .map(|(at, count)| Step {
                at,
                action: Action::Switch {
                    index: count % self.sessions,
                },
            })
            .collect::<Vec<_>>();
        let mut sends = (1..)
            .map(|count: u32| (send_every * count, count as usize))
            .take_while(|(at, _)| *at < run)
            .map(|(at, number)| Step {
                at,
                action: Action::Send { number },
            })
            .collect::<Vec<_>>();
        steps.append(&mut switches);
        steps.append(&mut sends);
        steps.push(Step {
            at: warmup,
            action: Action::MeasureStart,
        });
        steps.sort_by_key(|step| step.at);
        if self.close_sessions_at_end {
            steps.push(Step {
                at: run,
                action: Action::CloseSessions,
            });
        }
        steps.push(Step {
            at: run + recovery,
            action: Action::Exit,
        });
        Ok(steps)
    }
}

pub fn log_line(elapsed: Duration, action: &str, detail: &str) -> String {
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    let elapsed_ms = elapsed.as_millis();
    if detail.is_empty() {
        format!("drive unix_ms={unix_ms} elapsed_ms={elapsed_ms} action={action}")
    } else {
        format!("drive unix_ms={unix_ms} elapsed_ms={elapsed_ms} action={action} {detail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SWITCH_SEND: &str = r#"{ "sessions": 8, "switch_every_s": 20, "send_every_s": 2, "warmup_min": 2, "measured_min": 10, "close_sessions_at_end": true, "recovery_s": 60, "approvals": "allow" }"#;

    fn workload(text: &str) -> SwitchSend {
        serde_json::from_str(text).expect("workload")
    }

    fn count(steps: &[Step], matches: impl Fn(&Action) -> bool) -> usize {
        steps.iter().filter(|step| matches(&step.action)).count()
    }

    #[test]
    fn the_switch_send_workload_cycles_eight_sessions_for_twelve_minutes_then_recovers() {
        let steps = workload(SWITCH_SEND).plan(11).expect("plan");
        let run = Duration::from_secs(12 * 60);
        assert_eq!(
            count(&steps, |action| matches!(action, Action::Switch { .. })),
            36
        );
        assert_eq!(
            count(&steps, |action| matches!(action, Action::Send { .. })),
            359
        );
        let switched = steps
            .iter()
            .filter_map(|step| match step.action {
                Action::Switch { index } => Some(index),
                _ => None,
            })
            .take(10)
            .collect::<Vec<_>>();
        assert_eq!(switched, [0, 1, 2, 3, 4, 5, 6, 7, 0, 1]);
        assert!(steps.contains(&Step {
            at: Duration::from_secs(120),
            action: Action::MeasureStart
        }));
        assert!(steps.windows(2).all(|pair| pair[0].at <= pair[1].at));
        assert_eq!(
            steps[steps.len() - 2..],
            [
                Step {
                    at: run,
                    action: Action::CloseSessions
                },
                Step {
                    at: run + Duration::from_secs(60),
                    action: Action::Exit
                }
            ]
        );
    }

    #[test]
    fn a_rail_shorter_than_the_workload_is_refused_not_silently_shrunk() {
        let error = workload(SWITCH_SEND).plan(5).expect_err("too few");
        assert!(
            error.contains("8 sessions") && error.contains("lists 5"),
            "{error}"
        );
    }

    #[test]
    fn bad_numbers_unknown_fields_and_other_approval_policies_are_refused() {
        let zero = SWITCH_SEND.replace(r#""send_every_s": 2"#, r#""send_every_s": 0"#);
        assert!(
            workload(&zero)
                .plan(8)
                .expect_err("zero")
                .contains("send_every_s")
        );
        let extra = SWITCH_SEND.replace(r#""approvals""#, r#""typo": 1, "approvals""#);
        assert!(serde_json::from_str::<Workload>(&extra).is_err());
        let deny = SWITCH_SEND.replace(r#""allow""#, r#""deny""#);
        assert!(serde_json::from_str::<Workload>(&deny).is_err());
    }

    #[test]
    fn switch_send_turns_undo_send_off_as_the_react_harness_does_and_editor_open_leaves_it() {
        let root = tempfile::tempdir().expect("a temporary data root");
        let switch_send = Workload::SwitchSend(workload(SWITCH_SEND));
        switch_send.prepare_device(root.path()).expect("prepared");
        assert!(!crate::device::DeviceSettings::load(root.path()).undo_send());

        let untouched = tempfile::tempdir().expect("a temporary data root");
        let editor_open = Workload::EditorOpen(EditorOpen {
            kind: EditorOpenKind::EditorOpen,
            file_bytes: 1,
            timeout_s: 1.,
        });
        editor_open
            .prepare_device(untouched.path())
            .expect("prepared");
        assert!(crate::device::DeviceSettings::load(untouched.path()).undo_send());
    }

    #[test]
    fn without_closing_the_run_ends_with_recovery_only() {
        let open = SWITCH_SEND.replace(
            r#""close_sessions_at_end": true"#,
            r#""close_sessions_at_end": false"#,
        );
        let steps = workload(&open).plan(8).expect("plan");
        assert_eq!(count(&steps, |action| *action == Action::CloseSessions), 0);
        assert_eq!(steps.last().map(|step| &step.action), Some(&Action::Exit));
    }
}
