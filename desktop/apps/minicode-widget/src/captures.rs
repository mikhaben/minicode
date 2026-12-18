use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowAppearance, div, px,
};
use minicode_app_client::rules::accounts::{FailedRead, LoginProvider};
use minicode_launch::MockEndpoint;
use minicode_launch::headless::Capture;
use minicode_protocol::accounts::UsageReset;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

use crate::connect::{Connection, Feed};
use crate::notch::presentation::snapshot;
use crate::prefs::Prefs;
use crate::readings::{Meter, ReadState, Reading, RingKey};
use crate::settings::window::SettingsView;
use crate::settings::{CardLayout, Ring, Scope, Settings, store};

const OUT: &str = "MINICODE_WIDGET_CAPTURE_OUT";
const NOW: i64 = 1_765_000_000_000;
const MINUTE: i64 = 60_000;

fn meter(id: &str, label: &str, used: f64, minutes: u64, resets_in: i64) -> Meter {
    Meter {
        id: id.into(),
        label: label.into(),
        used,
        window_minutes: minutes,
        resets_at: Some(NOW + resets_in * MINUTE),
        model_cap: id.starts_with("modelWeekly"),
    }
}

fn reading(
    provider: LoginProvider,
    id: &str,
    name: &str,
    email: Option<&str>,
    plan: Option<&str>,
    meters: Vec<Meter>,
) -> Reading {
    Reading {
        key: RingKey {
            provider,
            account_id: id.into(),
        },
        name: name.into(),
        email: email.map(str::to_owned),
        plan: plan.map(str::to_owned),
        places: Vec::new(),
        active: false,
        meters,
        state: ReadState::Live,
        resets: Vec::new(),
        held_reset: None,
        needs_sign_in: false,
        connected: true,
    }
}

pub fn readings() -> Vec<Reading> {
    let mut work = reading(
        LoginProvider::Claude,
        "claude-work",
        "Work",
        Some("dev@example.com"),
        Some("Max 20x"),
        vec![
            meter("session:", "5-hour", 62., 300, 95),
            meter("weekly:", "Weekly", 41., 10_080, 4_000),
            meter("modelWeekly:Fable", "Fable weekly", 18., 10_080, 4_000),
        ],
    );
    work.active = true;
    let side = reading(
        LoginProvider::Claude,
        "claude-side",
        "side@example.com",
        None,
        Some("Pro"),
        vec![
            meter("session:", "5-hour", 8., 300, 210),
            meter("weekly:", "Weekly", 87., 10_080, 1_500),
        ],
    );
    let mut old = reading(
        LoginProvider::Claude,
        "claude-old",
        "old@example.com",
        None,
        Some("Team"),
        vec![
            meter("session:", "5-hour", 30., 300, -60),
            meter("weekly:", "Weekly", 55., 10_080, 3_000),
        ],
    );
    old.needs_sign_in = true;
    old.state = ReadState::Stale(FailedRead {
        error: "Claude's sign-in expired".into(),
        read_at: Some(NOW - 300 * MINUTE),
        retry_at: None,
    });
    let mut codex = reading(
        LoginProvider::Codex,
        "codex-main",
        "dev@example.com",
        None,
        Some("Pro 5x"),
        vec![
            meter("session:", "5-hour", 23., 300, 140),
            meter("weekly:", "Weekly", 64., 10_080, 2_500),
        ],
    );
    codex.resets = vec![UsageReset {
        id: "credit-1".into(),
        title: "Usage limit reset".into(),
        expires_at: Some(NOW + 20_000 * MINUTE),
        unavailable: None,
    }];
    let opencode = reading(
        LoginProvider::Opencode,
        "opencode-key",
        "OpenCode Go",
        None,
        None,
        vec![
            meter("session:", "5-hour", 4., 300, 260),
            meter("weekly:", "Weekly", 12., 10_080, 5_000),
            meter("monthly:", "Monthly", 33., 43_200, 20_000),
        ],
    );
    let antigravity = reading(
        LoginProvider::Antigravity,
        "agy-main",
        "dev@example.com",
        None,
        Some("Google AI Pro"),
        vec![
            meter("session:", "5-hour", 91., 300, 35),
            meter("weekly:", "Weekly", 47., 10_080, 6_000),
        ],
    );
    vec![work, side, old, codex, opencode, antigravity]
}

fn out(name: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var(OUT).ok()?);
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(format!("{name}.png")))
}

struct Framed {
    view: Entity<SettingsView>,
    shift: f32,
    width: f32,
}

impl Render for Framed {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        div().size_full().bg(theme.bg).overflow_hidden().child(
            div()
                .w(px(self.width))
                .h(minicode_launch::SCREENSHOT_SIZE.height + px(self.shift))
                .mt(px(-self.shift))
                .child(self.view.clone()),
        )
    }
}

#[test]
#[ignore = "off-screen Metal capture against the synthetic mock host; MINICODE_WIDGET_CAPTURE_OUT names the output directory"]
fn capture_settings_against_the_mock_host() {
    settings_capture("settings", 0., 640.);
    settings_capture("settings-narrow", 0., 520.);
    settings_capture("settings-lower", 640., 520.);
}

fn settings_capture(name: &str, shift: f32, width: f32) {
    let Some(path) = out(name) else {
        return;
    };
    let server = crate::support::serve("demo");
    let runtime = minicode_connection::runtime().expect("mock runtime");
    let root = tempfile::tempdir().expect("synthetic data root");
    let mock = MockEndpoint {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    };
    let settings_path = store::path(root.path());
    let handle = runtime.handle().clone();
    let staged: Rc<RefCell<Option<Rc<Feed>>>> = Rc::default();
    let slot = staged.clone();
    let mut capture = Capture::new(minicode_ui::icon::IconAssets);
    capture
        .app()
        .update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    capture.open(WindowAppearance::Dark, move |_, cx| {
        let feed = Rc::new(
            Feed::start(Some(&mock), "minicode-widget-capture".into(), handle, cx)
                .expect("the mock host is reachable"),
        );
        *slot.borrow_mut() = Some(feed.clone());
        let prefs = cx.new(|_| Prefs::load(settings_path));
        let view = cx.new(|cx| SettingsView::new(feed, prefs, cx));
        Framed { view, shift, width }
    });
    let feed = staged
        .borrow()
        .clone()
        .expect("the capture opened the feed");
    capture
        .until("accounts", |cx| cx.update(|cx| feed.settled(cx)))
        .expect("the mock host's accounts arrive");
    capture.settle(name);
    capture.save_png(&path);
}

#[test]
fn notch_snapshot_keeps_stale_resets_distinct_from_available_credits() {
    let accounts = readings();
    let data = snapshot(&accounts, &Connection::Connected, &Settings::default(), NOW);
    let view: serde_json::Value = serde_json::from_str(&data).expect("snapshot");
    let rings = &view["rings"];
    assert_eq!(rings[0]["key"], "claude:claude-work");
    assert_eq!(rings[0]["level"], "warn");
    assert_eq!(rings[0]["meters"][0]["percent"], "62%");
    assert_eq!(rings[2]["headline"], "Reset");
    assert_eq!(rings[2]["meters"][0]["passed"], true);
    assert!(rings[2]["meters"][0]["reset"].is_null());
    assert_eq!(rings[3]["resets"][0]["title"], "Usage limit reset");
    assert_eq!(rings[5]["level"], "critical");
}

#[test]
fn spotlight_keeps_primary_first_regardless_of_ring_selection() {
    let mut accounts = readings();
    let mut settings = Settings::default();
    for (index, scope) in [
        (0, Scope::Window("session:".into())),
        (1, Scope::Window("weekly:".into())),
        (3, Scope::MostUsed),
        (4, Scope::Window("missing".into())),
    ] {
        settings.set_ring(
            &accounts[index].key,
            Ring {
                visible: true,
                scope,
            },
        );
    }
    let render = |accounts: &[Reading], settings: &Settings| {
        let data = snapshot(accounts, &Connection::Connected, settings, NOW);
        serde_json::from_str::<serde_json::Value>(&data).expect("snapshot")
    };
    let view = render(&accounts, &settings);
    let rings = &view["rings"];
    for (index, headline, hero_percent) in [
        (0, "62%", "62%"),
        (1, "87%", "8%"),
        (3, "64%", "23%"),
        (4, "4%", "4%"),
    ] {
        assert_eq!(rings[index]["headline"], headline);
        assert_eq!(rings[index]["meters"][0]["id"], "session:");
        assert_eq!(rings[index]["meters"][0]["percent"], hero_percent);
    }
    let other = &rings[1]["meters"];
    assert_eq!(other.as_array().expect("meters").len(), 2);
    assert_eq!(other[1]["id"], "weekly:");

    accounts[1].meters.reverse();
    assert_eq!(
        render(&accounts, &settings)["rings"][1]["meters"][0]["id"],
        "session:"
    );
    settings.layout = CardLayout::Linear;
    assert_eq!(
        render(&accounts, &settings)["rings"][1]["meters"][0]["id"],
        "weekly:"
    );
}

#[test]
fn swift_notch_renders_rust_snapshots() {
    use crate::support::process_group::ProcessGroup;
    use std::process::Command;
    use std::time::Duration;

    let temp = tempfile::tempdir().expect("isolated widget tests");
    let capture = std::env::var_os(OUT).map(PathBuf::from);
    let dir = capture.as_deref().unwrap_or(temp.path());
    std::fs::create_dir_all(dir).expect("capture directory");
    for layout in [
        CardLayout::Linear,
        CardLayout::Simple,
        CardLayout::DotMatrix,
        CardLayout::Spotlight,
    ] {
        let mut settings = Settings {
            layout,
            ..Settings::default()
        };
        let accounts = readings();
        settings.set_ring(
            &accounts[1].key,
            Ring {
                visible: true,
                scope: Scope::Window("weekly:".into()),
            },
        );
        let data = snapshot(&accounts, &Connection::Connected, &settings, NOW);
        std::fs::write(dir.join(format!("{layout:?}.json")), data).expect("snapshot written");
    }
    let check = |command: &mut Command| {
        let output = ProcessGroup::output_within(command, Duration::from_secs(30))
            .expect("Swift checks finish within the nextest deadline");
        assert!(
            output.status.success(),
            "{command:?}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let binary = temp.path().join("notch-tests");
    let mut swift = Command::new("xcrun");
    swift
        .args([
            "swiftc",
            "-swift-version",
            "6",
            "-module-name",
            "WidgetNotch",
            "-o",
        ])
        .arg(&binary);
    for folder in ["swift", "swift-tests"] {
        for entry in std::fs::read_dir(folder).expect("Swift source directory") {
            let path = entry.expect("Swift source").path();
            if path.extension().is_some_and(|ext| ext == "swift") {
                swift.arg(path);
            }
        }
    }
    check(&mut swift);
    let mut run = Command::new(binary);
    run.arg(dir);
    if capture.is_some() {
        run.arg("--capture");
    }
    check(&mut run);
}
