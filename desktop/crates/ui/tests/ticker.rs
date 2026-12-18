use std::time::Duration;

use gpui::{Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext, Window, div};
use minicode_app_client::rules::held_ticker::{HeldTicker, WORK_TICK_MS};
use minicode_ui::motion::CubicBezier;
use minicode_ui::screenshot::enter_capture_mode;
use minicode_ui::{Ticked, Tickers};

const EASE: [f32; 4] = [0.22, 1., 0.36, 1.];

struct Host {
    tickers: Tickers<&'static str, &'static str>,
    seen: Option<Ticked<&'static str>>,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.seen = Some(self.tickers.ticked(&"turn", &"unshown", window, cx));
        div()
    }
}

fn window(cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
    cx.add_window_view(|_, cx| Host {
        tickers: Tickers::new(HeldTicker::always_held, EASE, cx),
        seen: None,
    })
}

fn shown(
    cx: &mut VisualTestContext,
    host: &Entity<Host>,
    labels: &[&'static str],
) -> Option<Duration> {
    host.update(cx, |host, cx| {
        cx.notify();
        host.tickers
            .show(labels.iter().map(|label| ("turn", *label)), cx)
    })
}

fn ticked(cx: &mut VisualTestContext, host: &Entity<Host>) -> Ticked<&'static str> {
    host.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    host.read_with(cx, |host, _| host.seen.clone().expect("drawn"))
}

#[gpui::test]
fn a_new_label_slides_in_on_the_apps_ease_and_the_returned_wait_clears_the_old(
    cx: &mut TestAppContext,
) {
    let (host, cx) = window(cx);
    assert_eq!(shown(cx, &host, &["Reading"]), None);
    cx.executor().advance_clock(Duration::from_secs(2));
    let wait = shown(cx, &host, &["Editing"]).expect("the slide's end is a deadline");
    assert_eq!(wait, Duration::from_millis(WORK_TICK_MS as u64));
    cx.executor()
        .advance_clock(Duration::from_millis(WORK_TICK_MS as u64 / 2));
    let half = ticked(cx, &host);
    assert_eq!((half.current, half.previous), ("Editing", Some("Reading")));
    let expected = CubicBezier::new(EASE[0], EASE[1], EASE[2], EASE[3]).at(0.5);
    assert!(
        (half.slide - expected).abs() < 1e-3,
        "slide {} at half the tick, the ease gives {expected}",
        half.slide
    );
    cx.executor()
        .advance_clock(Duration::from_millis(WORK_TICK_MS as u64 / 2));
    assert_eq!(host.update(cx, |host, cx| host.tickers.advance(cx)), None);
    assert_eq!(ticked(cx, &host).previous, None);
}

#[gpui::test]
fn while_capturing_a_new_label_replaces_the_old_at_once(cx: &mut TestAppContext) {
    cx.update(enter_capture_mode);
    let (host, cx) = window(cx);
    shown(cx, &host, &["Reading"]);
    assert_eq!(shown(cx, &host, &["Editing"]), None);
    let now = ticked(cx, &host);
    assert_eq!((now.current, now.previous), ("Editing", None));
}

#[gpui::test]
fn a_turn_no_longer_shown_starts_still_when_it_returns(cx: &mut TestAppContext) {
    let (host, cx) = window(cx);
    shown(cx, &host, &["Reading"]);
    cx.executor().advance_clock(Duration::from_secs(2));
    shown(cx, &host, &["Editing"]);
    assert_eq!(shown(cx, &host, &[]), None);
    shown(cx, &host, &["Testing"]);
    let now = ticked(cx, &host);
    assert_eq!((now.current, now.previous), ("Testing", None));
}
