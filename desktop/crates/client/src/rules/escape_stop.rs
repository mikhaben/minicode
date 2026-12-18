use std::time::Duration;

pub const ESCAPE_STOP_WINDOW: Duration = Duration::from_millis(1000);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EscapeStopTarget {
    pub session_id: String,
    pub run_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscapeStopDecision {
    Arm,
    Stop,
}

pub fn same_escape_stop_turn(a: &EscapeStopTarget, b: &EscapeStopTarget) -> bool {
    a.session_id == b.session_id
        && match (&a.run_id, &b.run_id) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        }
}

pub fn escape_stop_decision<T: PartialOrd>(
    armed: Option<(&EscapeStopTarget, T)>,
    target: &EscapeStopTarget,
    now: T,
) -> EscapeStopDecision {
    match armed {
        Some((armed, until)) if same_escape_stop_turn(armed, target) && now < until => {
            EscapeStopDecision::Stop
        }
        _ => EscapeStopDecision::Arm,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(session: &str, run: Option<&str>) -> EscapeStopTarget {
        EscapeStopTarget {
            session_id: session.into(),
            run_id: run.map(str::to_owned),
        }
    }

    #[test]
    fn a_first_escape_only_arms() {
        assert_eq!(
            escape_stop_decision(None, &turn("s", Some("r")), 0),
            EscapeStopDecision::Arm
        );
    }

    #[test]
    fn a_second_escape_inside_the_window_stops_and_one_at_its_end_arms_again() {
        let armed = turn("s", Some("r"));
        assert_eq!(
            escape_stop_decision(Some((&armed, 1000)), &armed, 999),
            EscapeStopDecision::Stop
        );
        assert_eq!(
            escape_stop_decision(Some((&armed, 1000)), &armed, 1000),
            EscapeStopDecision::Arm
        );
    }

    #[test]
    fn an_escape_for_another_session_or_run_arms_instead_of_stopping() {
        let armed = turn("s", Some("r"));
        assert_eq!(
            escape_stop_decision(Some((&armed, 1000)), &turn("other", Some("r")), 1),
            EscapeStopDecision::Arm
        );
        assert_eq!(
            escape_stop_decision(Some((&armed, 1000)), &turn("s", Some("r2")), 1),
            EscapeStopDecision::Arm
        );
    }

    #[test]
    fn a_turn_the_daemon_has_not_named_matches_any_run_of_its_session() {
        assert!(same_escape_stop_turn(
            &turn("s", None),
            &turn("s", Some("r"))
        ));
        assert!(same_escape_stop_turn(
            &turn("s", Some("r")),
            &turn("s", None)
        ));
        assert!(!same_escape_stop_turn(&turn("s", None), &turn("t", None)));
    }
}
