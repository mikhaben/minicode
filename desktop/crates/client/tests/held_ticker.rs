use minicode_app_client::rules::held_ticker::{HeldTicker, WORK_HOLD_MS, WORK_TICK_MS};

#[derive(Clone, Debug, PartialEq)]
struct Status {
    key: &'static str,
    live: bool,
}

fn status(key: &'static str) -> Status {
    Status { key, live: true }
}

fn settled(key: &'static str) -> Status {
    Status { key, live: false }
}

fn status_ticker(first: Status) -> HeldTicker<Status> {
    HeldTicker::new(first, |status| status.live, 0)
}

fn shown(ticker: &HeldTicker<Status>) -> (&'static str, Option<&'static str>, u64) {
    let frame = ticker.frame();
    (
        frame.current.key,
        frame.previous.as_ref().map(|previous| previous.key),
        frame.sequence,
    )
}

mod held_ticker {
    use super::*;

    #[test]
    fn a_live_status_holds_then_the_latest_ticks_in_and_the_old_leaves_after_a_tick() {
        let mut ticker = status_ticker(status("a"));
        assert!(!ticker.push(status("b"), false, 100));
        assert!(!ticker.push(status("c"), false, 100));
        assert_eq!(ticker.next_deadline_ms(), Some(WORK_HOLD_MS));
        assert!(!ticker.advance(WORK_HOLD_MS - 1));
        assert_eq!(shown(&ticker), ("a", None, 0));
        assert!(ticker.advance(WORK_HOLD_MS));
        assert_eq!(shown(&ticker), ("c", Some("a"), 1));
        assert!(ticker.advance(WORK_HOLD_MS + WORK_TICK_MS));
        assert_eq!(shown(&ticker), ("c", None, 1));
        assert_eq!(ticker.next_deadline_ms(), None);
    }

    #[test]
    fn a_settled_summary_waits_only_for_the_moving_tick() {
        let mut ticker = status_ticker(status("a"));
        assert!(ticker.push(status("b"), false, WORK_HOLD_MS));
        assert_eq!(shown(&ticker), ("b", Some("a"), 1));
        ticker.push(settled("summary"), false, WORK_HOLD_MS + 100);
        ticker.advance(WORK_HOLD_MS + WORK_TICK_MS - 1);
        assert_eq!(shown(&ticker).0, "b");
        ticker.advance(WORK_HOLD_MS + WORK_TICK_MS);
        assert_eq!(shown(&ticker), ("summary", Some("b"), 2));
    }

    #[test]
    fn a_pending_value_the_shown_one_catches_up_with_is_dropped() {
        let mut ticker = status_ticker(status("a"));
        ticker.push(status("b"), false, 0);
        ticker.push(status("a"), false, 0);
        assert!(!ticker.advance(WORK_HOLD_MS * 2));
        assert_eq!(shown(&ticker), ("a", None, 0));
    }

    #[test]
    fn reduced_motion_swaps_at_once_and_pushes_nothing_out() {
        let mut ticker = status_ticker(status("a"));
        assert!(ticker.push(status("b"), true, 0));
        assert_eq!(shown(&ticker), ("b", None, 1));
        assert_eq!(ticker.next_deadline_ms(), None);
    }

    #[test]
    fn held_ids_coalesce_a_burst_into_its_latest_set() {
        let mut held = HeldTicker::new(vec!["a", "b", "c"], HeldTicker::always_held, 0);
        held.push(vec!["d", "a", "b"], false, WORK_HOLD_MS);
        assert_eq!(held.frame().current, ["d", "a", "b"]);
        held.push(vec!["e", "d", "a"], false, WORK_HOLD_MS + 100);
        held.push(vec!["f", "d", "a"], false, WORK_HOLD_MS + 100);
        held.advance(2 * WORK_HOLD_MS - 1);
        assert_eq!(held.frame().current, ["d", "a", "b"]);
        held.advance(2 * WORK_HOLD_MS);
        assert_eq!(held.frame().current, ["f", "d", "a"]);
        held.push(vec!["f", "d", "a"], false, 2 * WORK_HOLD_MS + 1);
        assert_eq!(held.frame().sequence, 2);
    }

    #[test]
    fn stop_cancels_the_wait_and_clears_the_pushed_out_value() {
        let mut ticker = status_ticker(status("a"));
        ticker.push(status("b"), false, WORK_HOLD_MS);
        ticker.push(status("c"), false, WORK_HOLD_MS + 1);
        assert!(ticker.stop());
        assert_eq!(shown(&ticker), ("b", None, 1));
        assert_eq!(ticker.next_deadline_ms(), None);
        assert!(!ticker.advance(10 * WORK_HOLD_MS));
    }
}
