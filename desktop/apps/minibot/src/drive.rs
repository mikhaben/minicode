use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Approvals {
    Allow,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct WorkloadFile {
    #[serde(rename = "sessions")]
    _sessions: u32,
    #[serde(rename = "switch_every_s")]
    _switch_every_s: f64,
    send_every_s: f64,
    warmup_min: f64,
    measured_min: f64,
    close_sessions_at_end: bool,
    recovery_s: f64,
    #[serde(rename = "approvals")]
    _approvals: Approvals,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workload {
    pub send_every: Duration,
    pub warmup: Duration,
    pub measured: Duration,
    pub close_at_end: bool,
    pub recovery: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Warmup,
    Measured,
    Done,
}

impl Workload {
    pub fn phase(&self, elapsed: Duration) -> Phase {
        if elapsed < self.warmup {
            Phase::Warmup
        } else if elapsed < self.warmup + self.measured {
            Phase::Measured
        } else {
            Phase::Done
        }
    }
}

fn seconds(name: &str, value: f64, positive: bool) -> Result<Duration, String> {
    let valid = value.is_finite() && if positive { value > 0. } else { value >= 0. };
    if !valid {
        let bound = if positive { "above 0" } else { "0 or more" };
        return Err(format!(
            "workload {name} is {value}; it must be a finite number {bound}"
        ));
    }
    Ok(Duration::from_secs_f64(value))
}

pub fn parse_workload(text: &str) -> Result<Workload, String> {
    let file: WorkloadFile =
        serde_json::from_str(text).map_err(|error| format!("workload does not parse: {error}"))?;
    Ok(Workload {
        send_every: seconds("send_every_s", file.send_every_s, true)?,
        warmup: seconds("warmup_min", file.warmup_min * 60., false)?,
        measured: seconds("measured_min", file.measured_min * 60., true)?,
        close_at_end: file.close_sessions_at_end,
        recovery: seconds("recovery_s", file.recovery_s, false)?,
    })
}

pub fn read_workload(path: &Path) -> Result<Workload, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read the workload {}: {error}", path.display()))?;
    parse_workload(&text).map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = r#"{ "sessions": 8, "switch_every_s": 20, "send_every_s": 2, "warmup_min": 2, "measured_min": 10, "close_sessions_at_end": true, "recovery_s": 60, "approvals": "allow" }"#;

    #[test]
    fn the_plan_workload_reads_as_minibot_cadence_and_phases() {
        let workload = parse_workload(PLAN).expect("plan workload");
        assert_eq!(workload.send_every, Duration::from_secs(2));
        assert_eq!(workload.recovery, Duration::from_secs(60));
        assert!(workload.close_at_end);
        assert_eq!(workload.phase(Duration::from_secs(119)), Phase::Warmup);
        assert_eq!(workload.phase(Duration::from_secs(120)), Phase::Measured);
        assert_eq!(workload.phase(Duration::from_secs(719)), Phase::Measured);
        assert_eq!(workload.phase(Duration::from_secs(720)), Phase::Done);
    }

    #[test]
    fn a_misspelled_field_or_an_unknown_approval_policy_is_refused() {
        let misspelled = PLAN.replace("send_every_s", "send_every");
        assert!(
            parse_workload(&misspelled)
                .expect_err("unknown field")
                .contains("send_every")
        );
        let deny = PLAN.replace("\"allow\"", "\"deny\"");
        assert!(parse_workload(&deny).is_err());
    }

    #[test]
    fn a_zero_send_cadence_is_refused_naming_its_value() {
        let zero = PLAN.replace("\"send_every_s\": 2", "\"send_every_s\": 0");
        let error = parse_workload(&zero).expect_err("zero cadence");
        assert!(error.contains("send_every_s is 0"), "{error}");
    }
}
