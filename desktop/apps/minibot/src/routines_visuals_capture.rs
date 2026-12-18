use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowAppearance, div, px,
};
use jiff::tz::TimeZone;
use minicode_connection::minicode_protocol::automations::{Automation, AutomationRun};
use minicode_launch::headless::Capture;
use minicode_platform::date::SystemDateText;
use minicode_theme::MiniMode;
use serde_json::{Value, json};

use crate::mascot::MiniAssets;
use minibot_native::routines::{RoutineTab, Routines};

const CONTENT_WIDTH: f32 = 988.;
const HOUR_MS: i64 = 3_600_000;

struct Host(Entity<Routines>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.global::<minicode_theme::MiniTokens>();
        div()
            .size_full()
            .bg(tokens.bg)
            .font_family(tokens.font_ui)
            .text_color(tokens.ink)
            .child(
                div()
                    .w(px(CONTENT_WIDTH))
                    .h_full()
                    .bg(tokens.panel)
                    .pt_10()
                    .pr(px(58.))
                    .pb_12()
                    .pl_8()
                    .child(self.0.clone()),
            )
    }
}

fn routine(id: &str, name: &str, extra: Value) -> Automation {
    let mut wire = json!({
        "id": id, "name": name, "prompt": "Look over my day and tell me what needs me.",
        "harness": "claude", "model": "claude:opus", "cwd": "/synthetic/minibot",
        "workspaceMode": "current", "runtimeMode": "full-access", "triggerKind": "time",
        "scheduleKind": "daily", "minute": 0, "time": "08:30", "dayOfWeek": 1,
        "missedRunGraceMinutes": 720, "enabled": true, "targetSessionId": "home-1",
        "triggers": [{ "id": "t1", "kind": "time", "scheduleKind": "daily", "time": "08:30" }],
        "app": "minibot", "createdAt": 1, "updatedAt": 1
    });
    wire.as_object_mut()
        .expect("an object")
        .extend(extra.as_object().expect("an object").clone());
    serde_json::from_value(wire).expect("a synthetic routine")
}

fn run(id: &str, at: i64, extra: Value) -> AutomationRun {
    let mut wire = json!({
        "id": id, "automationId": "brief", "trigger": "scheduled", "scheduledFor": at,
        "createdAt": at, "startedAt": at, "completedAt": at + 90_000, "status": "succeeded"
    });
    wire.as_object_mut()
        .expect("an object")
        .extend(extra.as_object().expect("an object").clone());
    serde_json::from_value(wire).expect("a synthetic run")
}

fn routines(now: i64) -> Vec<Automation> {
    let failure = |reason: &str| json!({ "runId": "r1", "at": now - 2 * HOUR_MS, "reason": reason, "sessionId": "run-s1" });
    vec![
        routine(
            "brief",
            "Morning brief",
            json!({ "status": "failed", "failure": failure("The model was overloaded and every fallback model refused the turn.") }),
        ),
        routine(
            "inbox",
            "Tidy inbox",
            json!({ "enabled": false, "status": "paused", "pauseCause": "repeatedFailures",
                "failure": failure("Mail access was refused at 07:10.") }),
        ),
        routine(
            "plants",
            "Water the plants",
            json!({ "enabled": false, "status": "paused", "pauseCause": "targetLost",
                "targetSession": { "sessionId": "home-1", "title": "Mini", "state": "live" } }),
        ),
        routine(
            "budget",
            "Weekly budget",
            json!({ "enabled": false, "status": "paused" }),
        ),
        routine(
            "news",
            "News digest",
            json!({ "status": "running", "runInProgress": true }),
        ),
        routine(
            "walk",
            "Evening walk",
            json!({ "status": "ok", "nextRunAt": now + 5 * HOUR_MS }),
        ),
        routine(
            "reviews",
            "Review requests",
            json!({ "status": "ok", "triggers": [{ "id": "t2", "kind": "github", "event": "review_requested" }] }),
        ),
        routine(
            "notes",
            "Notes sweep",
            json!({ "enabled": false, "status": "brokenDeleted",
                "targetSession": { "sessionId": "home-1", "title": "Mini", "state": "deleted" } }),
        ),
        routine(
            "drafts",
            "Draft replies",
            json!({ "enabled": false, "status": "brokenArchived",
                "targetSession": { "sessionId": "home-1", "title": "Mini", "state": "archived" } }),
        ),
    ]
}

fn runs(now: i64) -> Vec<AutomationRun> {
    let session = |id: &str, state: &str| json!({ "sessionId": id, "title": "Morning brief", "state": state });
    vec![
        run(
            "r0",
            now - 5 * 60_000,
            json!({ "status": "running", "completedAt": null, "path": "runSession",
                "sessionId": "s0", "session": session("s0", "live") }),
        ),
        run(
            "r1",
            now - 2 * HOUR_MS,
            json!({ "status": "failed", "path": "runSession", "sessionId": "run-s1",
                "error": "The model was overloaded.", "session": session("run-s1", "live") }),
        ),
        run(
            "r2",
            now - 26 * HOUR_MS,
            json!({ "trigger": "manual", "path": "runSession", "sessionId": "s2",
                "session": session("s2", "live") }),
        ),
        run(
            "r3",
            now - 50 * HOUR_MS,
            json!({ "path": "runSession", "sessionId": "s3",
                "session": { "sessionId": "s3", "title": "Morning brief", "state": "archived",
                    "archivedBy": { "kind": "daemon" } } }),
        ),
        run(
            "r4",
            now - 74 * HOUR_MS,
            json!({ "path": "runSession", "sessionId": "s4", "session": session("s4", "deleted") }),
        ),
        run(
            "r5",
            now - 98 * HOUR_MS,
            json!({ "status": "skipped", "completedAt": null, "startedAt": null,
                "error": "Missed 2 runs while the machine slept",
                "missed": { "count": 2, "capped": false, "first": 1, "last": 2 } }),
        ),
    ]
}

struct Shot {
    name: &'static str,
    open: Option<&'static str>,
    tab: RoutineTab,
}

static SHOTS: [Shot; 8] = [
    Shot {
        name: "list",
        open: None,
        tab: RoutineTab::Settings,
    },
    Shot {
        name: "settings-a7-failed",
        open: Some("brief"),
        tab: RoutineTab::Settings,
    },
    Shot {
        name: "run-history",
        open: Some("brief"),
        tab: RoutineTab::History,
    },
    Shot {
        name: "banner-a3-paused-after-failures",
        open: Some("inbox"),
        tab: RoutineTab::Settings,
    },
    Shot {
        name: "banner-a4-paused-target-back",
        open: Some("plants"),
        tab: RoutineTab::Settings,
    },
    Shot {
        name: "banner-a1-target-deleted",
        open: Some("notes"),
        tab: RoutineTab::Settings,
    },
    Shot {
        name: "banner-a2-target-archived",
        open: Some("drafts"),
        tab: RoutineTab::Settings,
    },
    Shot {
        name: "settings-a5-paused",
        open: Some("budget"),
        tab: RoutineTab::Settings,
    },
];

fn staged(shot: &Shot, cx: &mut Context<Host>) -> Entity<Routines> {
    let now = jiff::Timestamp::now().as_millisecond();
    let profile = serde_json::from_value(json!({
        "name": "Mini", "shape": "round", "color": "", "tone": "warm", "keepInMind": "",
        "onboarded": true, "updatedAt": 1,
        "home": { "sessionId": "home-1", "projectId": "p", "cwd": "/synthetic/minibot" }
    }))
    .expect("a synthetic profile");
    let routines = cx.new(|_| {
        Routines::new(
            "Studio".into(),
            Box::new(SystemDateText::new(Some("en-US"))),
            TimeZone::UTC,
        )
    });
    routines.update(cx, |routines, cx| {
        routines.leave = Some(Rc::new(|_, _, _| {}));
        routines.set_profile(profile, cx);
        routines.set_routines(self::routines(now), cx);
        if let Some(id) = shot.open {
            routines.open(Some(id.to_owned()), cx);
            routines.set_tab(shot.tab, cx);
            routines.runs(Ok(runs(now)), cx);
        }
    });
    routines
}

#[test]
#[ignore = "off-screen frames of MiniBot's Routines page in Night and Day; set VISUALS_CAPTURE_OUT to a scratch directory"]
fn capture_minibot_routines_in_night_and_day() {
    let out = PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("the proof directory");
    for (mode, name) in [(MiniMode::Night, "night"), (MiniMode::Day, "day")] {
        for shot in &SHOTS {
            let mut capture = Capture::new(MiniAssets);
            capture.app().update(|cx| {
                crate::app::register_fonts(cx).expect("the bundled fonts");
                crate::app::apply_theme(mode, cx);
            });
            capture.open(
                if mode == MiniMode::Night {
                    WindowAppearance::Dark
                } else {
                    WindowAppearance::Light
                },
                move |_, cx| Host(staged(shot, cx)),
            );
            capture.settle(shot.name);
            capture.save_png(&out.join(format!("routines-{name}-{}.png", shot.name)));
        }
    }
}
