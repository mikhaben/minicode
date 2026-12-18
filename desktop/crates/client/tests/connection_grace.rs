use minicode_app_client::rules::machine_status::{
    CONNECTING_SHOWN_AFTER_MS, CONNECTING_SHOWN_FOR_MS, ConnectionGrace, ConnectionState,
    LinkState, Offline, Progress, RECONNECT_GRACE_MS, connection_shown, connection_word,
    shown_daemon_state, unheld_daemon_state,
};

fn reconnecting() -> LinkState {
    LinkState::Reconnecting {
        attempt: 2,
        message: "Connection closed".into(),
    }
}

fn state(grace: &ConnectionGrace) -> ConnectionState {
    unheld_daemon_state(grace.connection())
}

mod connection_grace {
    use super::*;

    #[test]
    fn a_drop_is_quiet_for_two_seconds_reconnecting_until_the_grace_ends_then_offline() {
        assert_eq!(CONNECTING_SHOWN_AFTER_MS, 2_000);
        let mut grace = ConnectionGrace::new(LinkState::Open, true);
        grace.update(reconnecting(), Some(5_000), 0);
        assert_eq!(
            state(&grace),
            ConnectionState::Connecting { progress: None }
        );
        assert!(!grace.advance(CONNECTING_SHOWN_AFTER_MS - 1, false));
        assert_eq!(
            state(&grace),
            ConnectionState::Connecting { progress: None }
        );
        assert!(grace.advance(CONNECTING_SHOWN_AFTER_MS, false));
        assert_eq!(
            state(&grace),
            ConnectionState::Connecting {
                progress: Some(Progress::Reconnecting)
            }
        );
        assert!(!grace.advance(RECONNECT_GRACE_MS - 1, false));
        assert!(grace.connection().grace);
        assert!(grace.advance(RECONNECT_GRACE_MS, false));
        assert_eq!(
            state(&grace),
            ConnectionState::Offline(Offline {
                attempt: Some(2),
                last_seen: Some(5_000),
                message: Some("Connection closed".into()),
                ..Offline::default()
            })
        );
        assert_eq!(grace.next_deadline_ms(), None);
    }

    #[test]
    fn the_backoffs_retries_after_the_grace_do_not_start_another() {
        let mut grace = ConnectionGrace::new(LinkState::Open, true);
        grace.update(reconnecting(), None, 0);
        grace.advance(RECONNECT_GRACE_MS, false);
        grace.update(LinkState::Connecting, None, RECONNECT_GRACE_MS + 1);
        grace.update(reconnecting(), None, RECONNECT_GRACE_MS + 2);
        assert!(!grace.connection().grace);
    }

    #[test]
    fn start_opens_a_grace_once_and_only_for_a_dial() {
        let mut grace = ConnectionGrace::new(LinkState::Connecting, true);
        assert!(grace.start(0));
        assert!(!grace.start(RECONNECT_GRACE_MS / 2));
        grace.advance(RECONNECT_GRACE_MS, false);
        assert_eq!(state(&grace), ConnectionState::Offline(Offline::default()));
        assert!(!ConnectionGrace::new(LinkState::Open, true).start(0));
    }

    #[test]
    fn a_held_grace_stays_on_past_its_deadline_and_restart_gives_a_fresh_one() {
        let mut grace = ConnectionGrace::new(LinkState::Open, true);
        grace.update(reconnecting(), None, 0);
        grace.advance(RECONNECT_GRACE_MS * 2, true);
        assert!(grace.connection().grace);
        let restarted = RECONNECT_GRACE_MS * 2;
        assert!(grace.restart(restarted));
        grace.advance(restarted + RECONNECT_GRACE_MS - 1, false);
        assert!(grace.connection().grace);
        grace.advance(restarted + RECONNECT_GRACE_MS, false);
        assert!(!grace.connection().grace);
    }

    #[test]
    fn without_network_the_offline_state_says_so() {
        let mut grace = ConnectionGrace::new(LinkState::Open, true);
        grace.set_network(false);
        grace.update(reconnecting(), None, 0);
        assert!(matches!(state(&grace), ConnectionState::Offline(offline) if offline.network_down));
    }

    #[test]
    fn stop_clears_its_deadlines() {
        let mut grace = ConnectionGrace::new(LinkState::Open, true);
        grace.update(reconnecting(), None, 0);
        grace.stop();
        assert_eq!(grace.next_deadline_ms(), None);
        assert!(!grace.advance(RECONNECT_GRACE_MS, false));
    }

    #[test]
    fn a_drop_without_a_last_heard_time_was_last_seen_at_the_drop() {
        let mut grace = ConnectionGrace::new(LinkState::Open, true);
        grace.update(reconnecting(), None, 7_000);
        assert_eq!(grace.connection().last_seen, Some(7_000));
    }

    #[test]
    fn a_machine_not_yet_heard_from_shows_no_word_while_its_first_dial_is_quiet() {
        let mut grace = ConnectionGrace::new(LinkState::Connecting, true);
        grace.start(0);
        grace.advance(CONNECTING_SHOWN_AFTER_MS - 1, false);
        assert!(!connection_shown(&shown_daemon_state(grace.connection())));
        grace.update(LinkState::Open, None, CONNECTING_SHOWN_AFTER_MS - 1);
        assert_eq!(
            shown_daemon_state(grace.connection()),
            ConnectionState::Connected
        );
        assert_eq!(grace.next_deadline_ms(), None);
    }

    #[test]
    fn a_shown_reconnecting_notice_stays_two_seconds_past_the_open_while_the_link_counts_as_connected()
     {
        assert_eq!(CONNECTING_SHOWN_FOR_MS, 2_000);
        let mut grace = ConnectionGrace::new(LinkState::Open, true);
        grace.update(reconnecting(), Some(5_000), 0);
        assert!(grace.advance(CONNECTING_SHOWN_AFTER_MS, false));
        let opened = CONNECTING_SHOWN_AFTER_MS + 500;
        grace.update(LinkState::Open, None, opened);
        assert_eq!(state(&grace), ConnectionState::Connected);
        let held = ConnectionState::Connecting {
            progress: Some(Progress::Reconnecting),
        };
        assert_eq!(shown_daemon_state(grace.connection()), held);
        let ends = CONNECTING_SHOWN_AFTER_MS + CONNECTING_SHOWN_FOR_MS;
        assert_eq!(grace.next_deadline_ms(), Some(ends));
        assert!(!grace.advance(ends - 1, false));
        assert_eq!(shown_daemon_state(grace.connection()), held);
        assert!(grace.advance(ends, false));
        assert_eq!(
            shown_daemon_state(grace.connection()),
            ConnectionState::Connected
        );
    }

    #[test]
    fn a_notice_shown_two_seconds_or_more_ends_with_the_open() {
        let mut grace = ConnectionGrace::new(LinkState::Connecting, true);
        grace.start(0);
        grace.advance(CONNECTING_SHOWN_AFTER_MS, false);
        assert_eq!(
            shown_daemon_state(grace.connection()),
            ConnectionState::Connecting {
                progress: Some(Progress::Connecting)
            }
        );
        grace.update(
            LinkState::Open,
            None,
            CONNECTING_SHOWN_AFTER_MS + CONNECTING_SHOWN_FOR_MS,
        );
        assert_eq!(
            shown_daemon_state(grace.connection()),
            ConnectionState::Connected
        );
    }

    #[test]
    fn an_open_socket_under_a_probe_is_quiet_for_two_seconds_then_checking_until_any_answer() {
        let mut grace = ConnectionGrace::new(LinkState::Open, true);
        assert!(!grace.set_probing(true, 0));
        assert_eq!(grace.next_deadline_ms(), Some(CONNECTING_SHOWN_AFTER_MS));
        assert!(!grace.advance(CONNECTING_SHOWN_AFTER_MS - 1, false));
        assert_eq!(
            shown_daemon_state(grace.connection()),
            ConnectionState::Connected
        );
        assert!(grace.advance(CONNECTING_SHOWN_AFTER_MS, false));
        let checking = shown_daemon_state(grace.connection());
        assert_eq!(
            checking,
            ConnectionState::Connecting {
                progress: Some(Progress::Checking)
            }
        );
        assert_eq!(connection_word(&checking), "Checking connection…");
        grace.update(LinkState::Open, None, 5_000);
        assert!(
            grace.connection().checking,
            "an unchanged open status keeps the check"
        );
        assert!(grace.set_probing(false, 5_500));
        assert_eq!(
            shown_daemon_state(grace.connection()),
            ConnectionState::Connected
        );
        assert_eq!(grace.next_deadline_ms(), None);
    }

    #[test]
    fn a_probe_answered_within_two_seconds_never_shows_and_one_that_drops_the_socket_shows_reconnecting_at_once()
     {
        let mut grace = ConnectionGrace::new(LinkState::Open, true);
        grace.set_probing(true, 0);
        assert!(!grace.set_probing(false, 1_999));
        assert!(!grace.advance(CONNECTING_SHOWN_AFTER_MS, false));
        assert_eq!(
            shown_daemon_state(grace.connection()),
            ConnectionState::Connected
        );
        grace.set_probing(true, 10_000);
        grace.advance(10_000 + CONNECTING_SHOWN_AFTER_MS, false);
        grace.update(reconnecting(), None, 16_000);
        assert!(!grace.connection().checking);
        assert_eq!(
            shown_daemon_state(grace.connection()),
            ConnectionState::Connecting {
                progress: Some(Progress::Reconnecting)
            }
        );
    }
}
