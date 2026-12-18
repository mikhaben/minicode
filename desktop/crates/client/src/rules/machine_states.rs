use std::collections::HashMap;

use minicode_protocol::accounts::AccountsSnapshot;
use minicode_protocol::remote::{Machine, MachineConnection, MachineProblemKind};

use super::accounts::login_problem;
use super::machine_status::{
    ConnectionGrace, ConnectionState, LinkState, Offline, Progress, shown_daemon_state,
};

pub fn ssh_state(
    machine: &Machine,
    local: &ConnectionState,
    through: &str,
    grace: impl FnOnce(LinkState) -> ConnectionState,
) -> ConnectionState {
    if machine.connection == MachineConnection::Disconnected {
        return ConnectionState::Disconnected;
    }
    match local {
        ConnectionState::Connected => {}
        ConnectionState::Connecting { progress } => {
            return ConnectionState::Connecting {
                progress: progress.map(|_| Progress::Reconnecting),
            };
        }
        _ => {
            return ConnectionState::Offline(Offline {
                through: Some(through.to_owned()),
                ..Offline::default()
            });
        }
    }
    match machine.problem.as_ref().map(|problem| problem.kind) {
        Some(MachineProblemKind::AuthRefused) => return ConnectionState::NeedsSignIn,
        Some(MachineProblemKind::HostKeyRefused) => return ConnectionState::SignInRefused,
        _ => {}
    }
    let link = if machine.connection == MachineConnection::Connected {
        LinkState::Open
    } else {
        LinkState::Connecting
    };
    match (grace(link), &machine.problem) {
        (ConnectionState::Offline(offline), Some(problem)) => ConnectionState::Offline(Offline {
            message: Some(problem.message.clone()),
            ..offline
        }),
        (state, _) => state,
    }
}

pub fn syncing(state: &ConnectionState, settled: bool) -> bool {
    !settled
        && matches!(
            state,
            ConnectionState::Connected | ConnectionState::Connecting { .. }
        )
}

pub fn ssh_open(machine: &Machine, local_open: bool) -> bool {
    local_open
        && machine.connection == MachineConnection::Connected
        && !matches!(
            machine.problem.as_ref().map(|problem| problem.kind),
            Some(MachineProblemKind::AuthRefused | MachineProblemKind::HostKeyRefused)
        )
}

pub const LOGINS_NEED_ATTENTION: &str = "Logins need attention";

pub fn logins_need_attention<'a>(
    snapshots: impl IntoIterator<Item = &'a AccountsSnapshot>,
    now_ms: i64,
) -> bool {
    snapshots.into_iter().any(|snapshot| {
        snapshot
            .accounts
            .iter()
            .any(|account| login_problem(account.status, account.expires_at, now_ms).is_some())
    })
}

pub fn trouble_note(names: &[&str]) -> Option<String> {
    let (last, rest) = names.split_last()?;
    let list = if rest.is_empty() {
        (*last).to_owned()
    } else {
        format!("{} and {last}", rest.join(", "))
    };
    Some(format!("{LOGINS_NEED_ATTENTION} on {list}"))
}

#[derive(Default)]
pub struct MachineGraces {
    graces: HashMap<String, (ConnectionGrace, LinkState)>,
}

impl MachineGraces {
    pub fn state(&mut self, id: &str, link: LinkState, now_ms: i64) -> ConnectionState {
        let (grace, fed) = self.graces.entry(id.to_owned()).or_insert_with(|| {
            let mut grace = ConnectionGrace::new(link.clone(), true);
            grace.start(now_ms);
            (grace, link.clone())
        });
        if *fed != link {
            grace.update(link.clone(), None, now_ms);
            *fed = link;
        }
        shown_daemon_state(grace.connection())
    }

    pub fn restart(&mut self, id: &str, now_ms: i64) {
        if let Some((grace, _)) = self.graces.get_mut(id) {
            grace.restart(now_ms);
        }
    }

    pub fn keep(&mut self, ids: &[&str]) {
        self.graces.retain(|id, _| ids.contains(&id.as_str()));
    }

    pub fn advance(&mut self, now_ms: i64) -> bool {
        self.graces.values_mut().fold(false, |changed, (grace, _)| {
            grace.advance(now_ms, false) | changed
        })
    }

    pub fn next_deadline_ms(&self) -> Option<i64> {
        self.graces
            .values()
            .filter_map(|(grace, _)| grace.next_deadline_ms())
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::machine_status::{CONNECTING_SHOWN_AFTER_MS, RECONNECT_GRACE_MS};

    const THROUGH: &str = "This Mac";

    #[test]
    fn a_reachable_machine_syncs_until_its_lists_settle_and_an_unreachable_one_never_does() {
        let connecting = ConnectionState::Connecting {
            progress: Some(Progress::Reconnecting),
        };
        assert!(syncing(&ConnectionState::Connected, false));
        assert!(syncing(&connecting, false));
        assert!(!syncing(&ConnectionState::Connected, true));
        assert!(!syncing(&connecting, true));
        assert!(!syncing(&ConnectionState::Disconnected, false));
        assert!(!syncing(&ConnectionState::NeedsSignIn, false));
        assert!(!syncing(
            &ConnectionState::Offline(Offline::default()),
            false
        ));
    }

    fn accounts(status: &str, expires_at: Option<i64>) -> AccountsSnapshot {
        serde_json::from_value(serde_json::json!({
            "places": [],
            "accounts": [{
                "id": "login", "provider": "claude", "kind": "oauth", "identityKey": "a/b",
                "placeIds": [], "createdAt": 0, "pooled": false, "status": status,
                "expiresAt": expires_at,
            }],
            "manager": { "status": "managing" },
        }))
        .expect("an accounts snapshot")
    }

    #[test]
    fn a_login_needs_the_owner_when_it_must_sign_in_again_or_has_expired() {
        let fine = accounts("ok", Some(11));
        assert!(!logins_need_attention([&fine], 10));
        assert!(logins_need_attention([&fine], 11));
        assert!(logins_need_attention(
            [&fine, &accounts("reconnect", None)],
            10
        ));
        assert!(!logins_need_attention([], 10));
    }

    #[test]
    fn the_note_names_every_machine_whose_logins_need_the_owner() {
        assert_eq!(trouble_note(&[]), None);
        assert_eq!(
            trouble_note(&["netcup"]).as_deref(),
            Some("Logins need attention on netcup")
        );
        assert_eq!(
            trouble_note(&["netcup", "M1", "Pi"]).as_deref(),
            Some("Logins need attention on netcup, M1 and Pi")
        );
    }

    fn machine(connection: &str, problem: Option<&str>) -> Machine {
        let mut row = serde_json::json!({
            "id": "machine-gateway",
            "name": "Gateway server",
            "ssh": { "target": "demo@gateway" },
            "environmentId": "mock-remote",
            "target": "linux-x64",
            "createdAt": 0,
            "connection": connection,
        });
        if let Some(kind) = problem {
            row["problem"] = serde_json::json!({ "kind": kind, "message": "SSH said no" });
        }
        serde_json::from_value(row).expect("a machine row")
    }

    fn settled(link: LinkState) -> ConnectionState {
        match link {
            LinkState::Open => ConnectionState::Connected,
            _ => ConnectionState::Offline(Offline::default()),
        }
    }

    #[test]
    fn a_machine_follows_this_computer_before_its_own_bridge_or_problem() {
        let refused = machine("offline", Some("auth_refused"));
        let unread = |_| panic!("the bridge's grace is not read");
        assert_eq!(
            ssh_state(
                &machine("disconnected", None),
                &ConnectionState::Offline(Offline::default()),
                THROUGH,
                unread
            ),
            ConnectionState::Disconnected
        );
        assert_eq!(
            ssh_state(
                &refused,
                &ConnectionState::Offline(Offline::default()),
                THROUGH,
                unread
            ),
            ConnectionState::Offline(Offline {
                through: Some(THROUGH.into()),
                ..Offline::default()
            })
        );
        assert_eq!(
            ssh_state(
                &refused,
                &ConnectionState::Connecting {
                    progress: Some(Progress::Connecting)
                },
                THROUGH,
                unread
            ),
            ConnectionState::Connecting {
                progress: Some(Progress::Reconnecting)
            }
        );
        assert_eq!(
            ssh_state(
                &refused,
                &ConnectionState::Connecting { progress: None },
                THROUGH,
                unread
            ),
            ConnectionState::Connecting { progress: None }
        );
        assert_eq!(
            ssh_state(&refused, &ConnectionState::Connected, THROUGH, unread),
            ConnectionState::NeedsSignIn
        );
        assert_eq!(
            ssh_state(
                &machine("offline", Some("host_key_refused")),
                &ConnectionState::Connected,
                THROUGH,
                unread
            ),
            ConnectionState::SignInRefused
        );
    }

    #[test]
    fn a_machine_is_open_exactly_when_its_unheld_state_reads_connected() {
        for local_open in [true, false] {
            let local = if local_open {
                ConnectionState::Connected
            } else {
                ConnectionState::Offline(Offline::default())
            };
            for connection in ["connected", "offline", "disconnected"] {
                for problem in [None, Some("auth_refused"), Some("host_key_refused")] {
                    let row = machine(connection, problem);
                    assert_eq!(
                        ssh_open(&row, local_open),
                        ssh_state(&row, &local, THROUGH, settled) == ConnectionState::Connected,
                        "{connection} {problem:?} with this computer open {local_open}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_reachable_machine_reads_its_bridge_and_an_offline_one_carries_its_problem() {
        let connected = &ConnectionState::Connected;
        assert_eq!(
            ssh_state(&machine("connected", None), connected, THROUGH, settled),
            ConnectionState::Connected
        );
        assert_eq!(
            ssh_state(&machine("offline", None), connected, THROUGH, settled),
            ConnectionState::Offline(Offline::default())
        );
        assert_eq!(
            ssh_state(
                &machine("offline", Some("protocol_mismatch")),
                connected,
                THROUGH,
                settled
            ),
            ConnectionState::Offline(Offline {
                message: Some("SSH said no".into()),
                ..Offline::default()
            })
        );
    }

    #[test]
    fn a_dialing_machine_is_quiet_then_connecting_then_offline_and_retry_starts_a_fresh_grace() {
        let mut graces = MachineGraces::default();
        let quiet = ConnectionState::Connecting { progress: None };
        assert_eq!(graces.state("a", LinkState::Connecting, 0), quiet);
        assert_eq!(graces.next_deadline_ms(), Some(CONNECTING_SHOWN_AFTER_MS));
        assert!(graces.advance(CONNECTING_SHOWN_AFTER_MS));
        assert_eq!(
            graces.state("a", LinkState::Connecting, CONNECTING_SHOWN_AFTER_MS),
            ConnectionState::Connecting {
                progress: Some(Progress::Connecting)
            }
        );
        assert!(graces.advance(RECONNECT_GRACE_MS));
        assert_eq!(
            graces.state("a", LinkState::Connecting, RECONNECT_GRACE_MS),
            ConnectionState::Offline(Offline::default())
        );
        assert_eq!(graces.next_deadline_ms(), None);
        graces.restart("a", 20_000);
        assert_eq!(graces.state("a", LinkState::Connecting, 20_000), quiet);
        assert_eq!(
            graces.state("a", LinkState::Open, 20_500),
            ConnectionState::Connected
        );
    }

    #[test]
    fn a_dropped_bridge_reconnects_inside_a_grace_and_an_unlisted_machine_forgets_its_own() {
        let mut graces = MachineGraces::default();
        assert_eq!(
            graces.state("a", LinkState::Open, 0),
            ConnectionState::Connected
        );
        assert_eq!(
            graces.state("a", LinkState::Connecting, 100),
            ConnectionState::Connecting { progress: None }
        );
        assert_eq!(
            graces.state("b", LinkState::Open, 100),
            ConnectionState::Connected
        );
        graces.keep(&["b"]);
        assert_eq!(graces.next_deadline_ms(), None);
        assert_eq!(
            graces.state("a", LinkState::Connecting, 200),
            ConnectionState::Connecting { progress: None }
        );
        assert_eq!(
            graces.next_deadline_ms(),
            Some(200 + CONNECTING_SHOWN_AFTER_MS)
        );
    }
}
