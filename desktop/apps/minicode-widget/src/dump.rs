use std::fmt::Write as _;
use std::time::Duration;

use gpui::App;
use minicode_app_client::rules::accounts as rules;
use minicode_app_client::rules::time::ClockFormat;
use minicode_ui::dates::system_dates;

use crate::connect::{Connection, Feed};
use crate::readings::{ReadState, Reading};

const DEADLINE: Duration = Duration::from_secs(15);
const SETTLE: Duration = Duration::from_millis(200);

pub fn run(feed: Feed, cx: &mut App) {
    cx.spawn(async move |cx| {
        let started = std::time::Instant::now();
        loop {
            cx.background_executor().timer(SETTLE).await;
            let done = cx.update(|cx| feed.settled(cx) || started.elapsed() >= DEADLINE);
            if done {
                break;
            }
        }
        cx.update(|cx| {
            let text = render(
                &feed.connection(cx),
                &feed.readings(cx),
                feed.session().read(cx).store().now,
            );
            print_out(&text);
            cx.quit();
        });
    })
    .detach();
}

#[allow(
    clippy::print_stdout,
    reason = "--dump writes its report to standard output"
)]
fn print_out(text: &str) {
    print!("{text}");
}

pub fn render(connection: &Connection, readings: &[Reading], now: i64) -> String {
    let tz = jiff::tz::TimeZone::system();
    let dates = system_dates();
    let mut out = String::new();
    let state = match connection {
        Connection::Connecting => "connecting".to_owned(),
        Connection::Connected => "connected".to_owned(),
        Connection::Offline(message) => format!("offline ({message})"),
    };
    let _ = writeln!(out, "connection: {state}");
    for reading in readings {
        let mut line = vec![reading.key.provider.name().to_owned(), reading.name.clone()];
        if let Some(email) = &reading.email {
            line.push(email.clone());
        }
        line.extend(reading.plan.clone());
        line.push(reading.places.join(", "));
        let _ = write!(out, "{}", line.join(" · "));
        if reading.active {
            let _ = write!(out, " (active)");
        }
        if reading.stale() {
            let _ = write!(out, " [stale]");
        }
        if reading.inactive() {
            let _ = write!(out, " [inactive]");
        }
        let _ = writeln!(out);
        for meter in &reading.meters {
            let _ = writeln!(
                out,
                "    {}: {} · {}",
                meter.label,
                rules::format_usage_percent(meter.used),
                rules::meter_footer(
                    meter.resets_at,
                    now,
                    ClockFormat::TwentyFourHour,
                    &tz,
                    &*dates
                ),
            );
        }
        let note = match &reading.state {
            ReadState::Failed(read) | ReadState::Stale(read) => {
                Some(rules::failed_read_text(read, now, &tz, &*dates))
            }
            ReadState::Unavailable(message) | ReadState::Blocked(message) => Some(message.clone()),
            ReadState::Reading | ReadState::Live => None,
        };
        let note = if reading.needs_sign_in {
            Some("Sign in again in Minicode".to_owned())
        } else {
            note
        };
        if let Some(note) = note {
            let _ = writeln!(out, "    note: {note}");
        }
    }
    out
}
