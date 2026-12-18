use std::path::PathBuf;

use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowAppearance, div,
};
use minicode_launch::headless::Capture;
use minicode_theme::MiniMode;
use serde_json::{Value, json};

use super::Conversation;
use crate::mascot::MiniAssets;

struct Host(Entity<Conversation>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.global::<minicode_theme::MiniTokens>();
        div()
            .size_full()
            .bg(tokens.bg)
            .font_family(tokens.font_ui)
            .text_color(tokens.ink)
            .child(self.0.clone())
    }
}

fn visual(id: &str, title: &str, blocks: Value) -> Value {
    json!({ "id": id, "role": "visual", "title": title, "revision": 1, "blocks": blocks })
}

fn reply(id: &str, text: &str) -> Value {
    json!({ "id": id, "role": "assistant", "text": text })
}

fn home(blocks: Vec<Value>) -> Value {
    let mut all = vec![
        json!({ "id": "ask", "role": "user", "text": "Show me how the week went",
        "turn": { "runId": "r", "state": "settled" } }),
    ];
    all.extend(blocks);
    json!({
        "projectId": "p", "app": "minibot", "revision": 1, "status": "idle", "createdAt": 1, "updatedAt": 2,
        "session": { "id": "home", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "cwd": "/synthetic", "title": "Mini", "busy": false, "blocks": all }
    })
}

fn pages() -> Vec<(&'static str, Value)> {
    let days = json!(["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]);
    vec![
        (
            "numbers",
            home(vec![
                reply("lead", "Here is the week at a glance."),
                visual(
                    "stats",
                    "This week",
                    json!([{ "kind": "stats", "tiles": [
                { "label": "Steps", "value": "61,240", "delta": "+8%", "trend": "up", "spark": [7.1, 8.4, 6.9, 9.2, 8.8] },
                { "label": "Sleep", "value": "7h 12m", "delta": "-20m", "trend": "down", "spark": [7.6, 7.4, 7.1, 7.0, 7.2] },
                { "label": "Spend", "value": "€412", "delta": "+€38", "trend": "up", "upIsGood": false }
            ] }]),
                ),
                visual(
                    "meters",
                    "Budgets",
                    json!([{ "kind": "meters", "meters": [
                { "label": "Groceries", "value": 182, "max": 250, "text": "€182 of €250" },
                { "label": "Eating out", "value": 96, "max": 100, "mark": 80 },
                { "label": "Travel", "value": 230, "max": 200, "text": "€230 of €200" }
            ] }]),
                ),
                visual(
                    "callouts",
                    "Notes",
                    json!([
                        { "kind": "callout", "tone": "note", "text": "Your rent posts on Monday." },
                        { "kind": "callout", "tone": "warning", "text": "Eating out is past its usual mark." },
                        { "kind": "callout", "tone": "error", "text": "Travel went over its budget." }
                    ]),
                ),
            ]),
        ),
        (
            "charts",
            home(vec![
                visual(
                    "bar",
                    "Steps per day",
                    json!([{ "kind": "chart", "type": "bar", "labels": days,
                "series": [{ "name": "This week", "values": [8200, 9100, 7600, 10400, 9900, 6200, 9800] },
                           { "name": "Last week", "values": [7800, 8600, 8100, 9200, 9400, 7000, 8100], "color": "violet" }],
                "reference": { "value": 9000, "label": "Daily goal" } }]),
                ),
                reply("between", "Sleep held steady:"),
                visual(
                    "line",
                    "Sleep",
                    json!([{ "kind": "chart", "type": "area", "labels": days, "unit": "h",
                "series": [{ "name": "Sleep", "values": [7.6, 7.4, 7.1, 7.0, 7.2, 8.1, 8.4] }] }]),
                ),
            ]),
        ),
        (
            "split",
            home(vec![
                visual(
                    "donut",
                    "Where it went",
                    json!([{ "kind": "chart", "type": "donut", "unit": "€",
                "labels": ["Groceries", "Eating out", "Travel", "Other"],
                "series": [{ "name": "Spent", "values": [182, 96, 230, 64] }] }]),
                ),
                visual(
                    "row",
                    "Two views",
                    json!([{ "kind": "row", "blocks": [
                { "kind": "chart", "type": "horizontalBar", "labels": ["Coffee", "Lunch", "Taxi"],
                  "series": [{ "name": "€", "values": [24, 61, 48] }] },
                { "kind": "callout", "tone": "note", "text": "Coffee is down a third." }
            ] }]),
                ),
                visual(
                    "unknown",
                    "From a newer daemon",
                    json!([{ "kind": "table", "rows": [] }]),
                ),
            ]),
        ),
    ]
}

#[test]
#[ignore = "off-screen frames of MiniBot's conversation drawing visuals in Night and Day; set VISUALS_CAPTURE_OUT to a scratch directory"]
fn capture_minibot_visuals_in_night_and_day() {
    let out = PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("the proof directory");
    let runtime = minicode_connection::runtime().expect("runtime");
    for (mode, name) in [(MiniMode::Night, "night"), (MiniMode::Day, "day")] {
        for (page, session) in pages() {
            let mut capture = Capture::new(MiniAssets);
            capture.app().update(|cx| {
                crate::app::register_fonts(cx).expect("the bundled fonts");
                crate::app::apply_theme(mode, cx);
            });
            let handle = runtime.handle().clone();
            capture.open(
                if mode == MiniMode::Night {
                    WindowAppearance::Dark
                } else {
                    WindowAppearance::Light
                },
                move |_, cx| {
                    let live = cx.new(|cx| crate::live::Live::new(None, &handle, cx));
                    live.update(cx, |live, _| {
                        live.home = Some(serde_json::from_value(session).expect("synthetic home"));
                    });
                    Host(cx.new(|cx| Conversation::new(live, None, cx)))
                },
            );
            capture.settle(page);
            capture.save_png(&out.join(format!("minibot-{name}-{page}.png")));
        }
    }
}

#[test]
#[ignore = "off-screen MiniBot feed links; set LINK_CAPTURE_OUT"]
fn capture_minibot_feed_links() {
    let out = PathBuf::from(std::env::var("LINK_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("the proof directory");
    let runtime = minicode_connection::runtime().expect("runtime");
    let pull = "https://github.com/synthetic/project/pull/42";
    for (mode, appearance, name) in [
        (MiniMode::Night, WindowAppearance::Dark, "night"),
        (MiniMode::Day, WindowAppearance::Light, "day"),
    ] {
        let mut capture = Capture::new(MiniAssets);
        capture.app().update(|cx| {
            crate::app::register_fonts(cx).expect("the bundled fonts");
            crate::app::apply_theme(mode, cx);
        });
        let handle = runtime.handle().clone();
        capture.open(appearance, move |_, cx| {
            use minicode_ui::feed_links::{GithubPreview, StatusReads};
            use minicode_ui::markdown::{LinkStatus, LinkTone};
            let mut session = home(vec![reply("answer", &format!(
                "Two links on one line: [OpenAI documentation](https://platform.openai.com/docs) and [the pull request]({pull}).\n\n[X](https://x.com/first), [Folder](/synthetic/src), [Unknown website](https://example.invalid/page) and [YouTube](https://youtu.be/example)."
            ))]);
            session["session"]["blocks"][0]["text"] = json!(format!(
                "See https://x.com/first, https://www.reddit.com/r/rust and {pull}.\n\nTry https://example.invalid/synthetic again."
            ));
            let live = cx.new(|cx| crate::live::Live::new(None, &handle, cx));
            live.update(cx, |live, _| {
                live.home = Some(serde_json::from_value(session).expect("synthetic home"));
            });
            let machines = cx.new(|_| minicode_connection::machines::Machines::new(handle.clone(), crate::live::options(None)));
            let machine = (machines, minicode_connection::machines::MachineId("synthetic".into()));
            let preview = cx.new(|cx| {
                let mut preview = GithubPreview::new(
                    minicode_connection::minicode_protocol::sessions::LinkedWorkItem {
                        url: pull.into(),
                        kind: minicode_connection::minicode_protocol::sessions::WorkItemKind::Pr,
                        repo: "synthetic/project".into(),
                        number: 42,
                    },
                    "/synthetic".into(), machine, StatusReads::default(), cx
                );
                preview.test_set_status(Some(LinkStatus { tone: LinkTone::Running }));
                preview
            });
            let conversation = cx.new(|cx| Conversation::new(live, None, cx));
            conversation.read(cx).links.references().insert(pull.into(), preview);
            Host(conversation)
        });
        capture.settle("feed links");
        capture.save_png(&out.join(format!("minibot-feed-links-{name}.png")));
        capture.save_locators(&out.join(format!("minibot-feed-links-{name}.json")));
    }
}
