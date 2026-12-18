use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use minicode_notifications::ActivityReporter;

fn reporter() -> (ActivityReporter, Rc<Cell<u32>>) {
    let sends = Rc::new(Cell::new(0));
    let counted = sends.clone();
    (
        ActivityReporter::new(move || counted.set(counted.get() + 1)),
        sends,
    )
}

#[test]
fn focus_without_input_never_reports() {
    let (_reporter, sends) = reporter();
    assert_eq!(sends.get(), 0);
}

#[test]
fn input_reports_at_most_once_per_thirty_seconds() {
    let (mut reporter, sends) = reporter();
    let start = Instant::now() + Duration::from_secs(150);
    reporter.input(start, true);
    assert_eq!(sends.get(), 1);
    reporter.input(start + Duration::from_millis(29_999), true);
    assert_eq!(sends.get(), 1);
    reporter.input(start + Duration::from_secs(30), true);
    assert_eq!(sends.get(), 2);
}

#[test]
fn blurred_or_disposed_input_reports_nothing() {
    let (mut reporter, sends) = reporter();
    let start = Instant::now();
    reporter.input(start, false);
    assert_eq!(sends.get(), 0);
    reporter.dispose();
    reporter.input(start + Duration::from_secs(60), true);
    assert_eq!(sends.get(), 0);
}
