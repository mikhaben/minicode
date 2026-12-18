use super::*;

const NINE_AM_UTC: i64 = 1_793_955_600_000;

fn feed(
    revision: u64,
    running: bool,
) -> minicode_connection::minicode_protocol::sessions::HostSession {
    let (status, turn) = if running {
        ("running", "running")
    } else {
        ("idle", "settled")
    };
    let mut blocks = vec![
        json!({ "role": "user", "id": "u1", "text": "Is the pricing fix up?", "durationMs": 45000,
                "startedAt": NINE_AM_UTC,
                "turnModel": { "harness": "claude", "id": "claude:fable", "name": "Fable 5.2" },
                "turn": { "runId": "r1", "state": "settled" } }),
        json!({ "role": "tool", "id": "t0", "title": "Bash", "kind": "execute", "status": "completed",
                "preview": { "kind": "shell", "command": "gh pr view 2007" } }),
        json!({ "role": "assistant", "id": "a1",
                "text": "The pricing fix is up: PR #2007 against develop, one commit, head 09c9897dc.\n\nThe Control Plane suite passed in a single run this time, 683 of 683, so the earlier timeouts came from the shared runners." }),
        json!({ "role": "user", "id": "u2", "text": "Rerun the full gate on the integrated head and tell me what's left.",
                "durationMs": 78000, "startedAt": NINE_AM_UTC + 180_000,
                "wake": { "reason": "background", "summary": "Background command \"Run the C-ALL gate\" completed (exit code 0)" },
                "turnModel": { "harness": "claude", "id": "claude:opus", "name": "Opus 5.5" },
                "turn": { "runId": "r2", "state": turn } }),
        json!({ "role": "reasoning", "id": "r2", "text": "Check the head before the gate." }),
        json!({ "role": "tool", "id": "t1", "title": "Bash", "kind": "execute", "status": "completed",
                "preview": { "kind": "shell", "command": "git rev-parse --short HEAD" } }),
        json!({ "role": "tool", "id": "t1b", "title": "Read", "kind": "read", "status": "completed",
                "preview": { "kind": "read", "path": "/work/atlas/docs/ledger.toml" } }),
        json!({ "role": "assistant", "id": "a2",
                "text": "Docs are committed (b9337a0b6). `pnpm check` is running on the integrated head and the parity worker is still on its fixes. Once both report, I'll merge parity and run the full native gate once." }),
    ];
    blocks.push(if running {
        json!({ "role": "tool", "id": "t2", "title": "Bash", "kind": "execute", "status": "in_progress",
                "preview": { "kind": "shell", "command": "pnpm check" } })
    } else {
        json!({ "role": "assistant", "id": "a3",
                "text": "`pnpm check` passed on the integrated head, and the native gate is green after the parity merge. One thing is left: the `settings/merge` vector failure. It also fails on an untouched main, so it doesn't come from this work." })
    });
    serde_json::from_value(json!({
        "projectId": "p", "app": "minicode", "revision": revision, "status": status,
        "createdAt": 0, "updatedAt": revision,
        "session": {
            "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Control Plane pricing fix", "cwd": "/work/atlas",
            "busy": running, "blocks": blocks
        }
    }))
    .expect("a synthetic session")
}

fn child(id: &str, created_at: i64, extra: serde_json::Value) -> serde_json::Value {
    let mut row = json!({
        "projectId": "p", "title": id, "status": "idle", "needsInput": false,
        "createdAt": created_at, "parentSessionId": "s-1"
    });
    row.as_object_mut()
        .expect("object")
        .extend(extra.as_object().expect("extra").clone());
    json!({ "sessionId": id, "relation": "child", "reports": true, "row": row })
}

#[cfg(target_os = "macos")]
fn session_view(
    machines: Entity<minicode_connection::machines::Machines>,
    cx: &mut App,
) -> Entity<SessionView> {
    let machine = Machine {
        machines,
        id: minicode_connection::machines::MachineId("synthetic".into()),
    };
    let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
    cx.new(|cx| {
        SessionView::new(
            DraftKey {
                environment_id: "synthetic".into(),
                session_id: "s-1".into(),
            },
            "s-1".into(),
            composer,
            machine,
            Rc::new(Clock::system()),
            cx,
        )
    })
}

#[cfg(target_os = "macos")]
struct Beside {
    view: Entity<SessionView>,
    history: Entity<TurnHistory>,
}

#[cfg(target_os = "macos")]
impl Render for Beside {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let slot = self.history.read(cx).slot(window);
        div()
            .flex()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.view.clone()),
            )
            .child(minicode_ui::orb::layer(
                "turn-history-orbs",
                self.history.clone().cached(slot),
            ))
    }
}

#[cfg(target_os = "macos")]
fn save(
    capture: &mut minicode_launch::headless::Capture,
    window: gpui::AnyWindowHandle,
    out: Option<&std::path::Path>,
    name: &str,
) -> image::RgbaImage {
    let image = capture
        .app()
        .capture_screenshot(window)
        .expect("simplified feed image");
    if let Some(dir) = out {
        std::fs::create_dir_all(dir).expect("capture folder");
        image
            .save(dir.join(format!("simple-feed-{name}.png")))
            .expect("save capture");
    }
    image
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen capture of the simplified feed; SIMPLE_FEED_CAPTURE_OUT saves the frames"]
fn capture_simple_feed() {
    use crate::session_view::scroll_perf_tests::bench;
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    let data = tempfile::tempdir().expect("isolated preferences");
    capture.app().update(|cx| {
        crate::settings::runtime::init(data.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let machines = capture.app().new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let window = capture
        .app()
        .open_window(gpui::size(px(900.), px(640.)), {
            let machines = machines.clone();
            move |_, cx| session_view(machines, cx)
        })
        .expect("off-screen SessionView");
    bench::settle(&mut capture, window.into());
    let out = std::env::var_os("SIMPLE_FEED_CAPTURE_OUT").map(std::path::PathBuf::from);
    let busy = |id: &str, at: i64| child(id, at, json!({ "title": id, "status": "running" }));
    let states = [
        ("running", true, vec![]),
        ("idle", false, vec![]),
        (
            "main-idle-with-agents",
            false,
            vec![busy("parity-fixes", 2), busy("docs-sweep", 3)],
        ),
        (
            "main-working-with-agents",
            true,
            vec![busy("parity-fixes", 2), busy("docs-sweep", 3)],
        ),
        (
            "main-idle-mixed-agents",
            false,
            vec![
                child(
                    "docs-sweep",
                    2,
                    json!({ "title": "docs-sweep", "needsInput": true,
                        "attention": { "kind": "question", "title": "Which gate?" } }),
                ),
                child(
                    "parity-fixes",
                    3,
                    json!({ "title": "parity-fixes",
                        "latestTurn": { "runId": "r9", "state": "failed" } }),
                ),
                busy("Explore billing tiers", 4),
                busy("pricing-review", 5),
                busy("lint-sweep", 6),
                busy("api-types", 7),
            ],
        ),
    ];
    let mut frames = Vec::new();
    for (revision, (name, running, children)) in states.into_iter().enumerate() {
        window
            .update(capture.app(), |view, _, cx| {
                view.seed(feed(revision as u64 + 1, running), cx);
                view.error = None;
                view.set_agent_listing(
                    AgentListing {
                        paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                        ..AgentListing::default()
                    },
                    cx,
                );
                let watched = serde_json::from_value(json!(children)).expect("watched sessions");
                view.take_agent_feeds(Some(watched), None, cx);
                cx.notify();
            })
            .expect("seed the simplified feed");
        bench::settle(&mut capture, window.into());
        capture
            .app()
            .advance_clock(std::time::Duration::from_secs_f64(
                minicode_ui::orb::MORPH + minicode_ui::orb::HOLD + 1.,
            ));
        window
            .update(capture.app(), |_, _, cx| cx.notify())
            .expect("redraw after the Done hold");
        bench::settle(&mut capture, window.into());
        frames.push(save(&mut capture, window.into(), out.as_deref(), name));
    }
    for pair in frames.windows(2) {
        assert!(pair[0] != pair[1], "each state draws differently");
    }
    let beside = capture
        .app()
        .open_window(gpui::size(px(1180.), px(720.)), move |_, cx| {
            let view = session_view(machines, cx);
            let history = cx.new(TurnHistory::new);
            cx.new(|_| Beside { view, history })
        })
        .expect("off-screen SessionView with its turn history");
    bench::settle(&mut capture, beside.into());
    beside
        .update(capture.app(), |beside, _, cx| {
            let (view, history) = (beside.view.clone(), beside.history.clone());
            view.update(cx, |view, cx| {
                view.seed(feed(1, false), cx);
                view.error = None;
                let opener = minicode_ui::focus::ButtonFocus::new(cx);
                view.toggle_history("agent:u2", opener, cx);
            });
            history.update(cx, |history, cx| history.show(&view, cx));
        })
        .expect("open the last turn's history");
    bench::settle(&mut capture, beside.into());
    let opened = beside
        .update(capture.app(), |beside, window, cx| {
            window.refresh();
            beside.view.read(cx).history_open()
        })
        .expect("read the history");
    assert!(opened, "the last turn's history is open");
    bench::settle(&mut capture, beside.into());
    save(&mut capture, beside.into(), out.as_deref(), "history-open");
}

#[cfg(target_os = "macos")]
fn sent_attachments() -> minicode_connection::minicode_protocol::sessions::HostSession {
    serde_json::from_value(json!({
        "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
        "createdAt": 0, "updatedAt": 1,
        "session": {
            "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Attachments", "cwd": "/work/atlas",
            "busy": false, "blocks": [
                { "role": "user", "id": "u1", "text": "Why does this modal look different from the other pickers?",
                  "durationMs": 9000, "startedAt": NINE_AM_UTC,
                  "attachments": [
                    { "blobId": "shot-1", "name": "picker.png", "mimeType": "image/svg+xml", "kind": "image", "size": 300 },
                    { "blobId": "shot-2", "name": "modal.png", "mimeType": "image/svg+xml", "kind": "image", "size": 300 }
                  ],
                  "turn": { "runId": "r1", "state": "settled" } },
                { "role": "assistant", "id": "a1", "text": "The modal builds its own panel; the pickers share one." },
                { "role": "user", "id": "u2", "text": "Here are the logs from the freeze.",
                  "durationMs": 4000, "startedAt": NINE_AM_UTC + 60_000,
                  "attachments": [
                    { "blobId": "log-1", "name": "settings-freeze.log", "mimeType": "text/plain", "kind": "file", "size": 48213 }
                  ],
                  "turn": { "runId": "r2", "state": "settled" } },
                { "role": "assistant", "id": "a2", "text": "The freeze is the settings apply loop." }
            ]
        }
    }))
    .expect("a synthetic session")
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen capture of sent attachments; SIMPLE_FEED_CAPTURE_OUT saves the frame"]
fn capture_sent_attachments() {
    use crate::session_view::scroll_perf_tests::bench;
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    let data = tempfile::tempdir().expect("isolated preferences");
    capture.app().update(|cx| {
        crate::settings::runtime::init(data.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let machines = capture.app().new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let window = capture
        .app()
        .open_window(gpui::size(px(900.), px(640.)), move |_, cx| {
            session_view(machines, cx)
        })
        .expect("off-screen SessionView");
    bench::settle(&mut capture, window.into());
    let shot = |fill: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="90"><rect width="120" height="90" fill="{fill}"/><rect x="12" y="12" width="70" height="10" fill="white"/><rect x="12" y="32" width="96" height="44" rx="6" fill="white" opacity="0.6"/></svg>"#
        )
    };
    window
        .update(capture.app(), |view, _, cx| {
            view.seed(sent_attachments(), cx);
            view.error = None;
        })
        .expect("seed the sent attachments");
    bench::settle(&mut capture, window.into());
    window
        .update(capture.app(), |view, _, cx| {
            let theme = *minicode_ui::theme(cx);
            let opaque = |colour: gpui::Hsla| {
                let colour = gpui::Rgba::from(colour.opacity(1.));
                format!(
                    "rgb({},{},{})",
                    (colour.r * 255.).round(),
                    (colour.g * 255.).round(),
                    (colour.b * 255.).round()
                )
            };
            for (blob, fill) in [("shot-1", theme.accent), ("shot-2", theme.surface_sheet)] {
                let svg = shot(&opaque(fill));
                let image = minicode_ui::photos::decoded_image(
                    minicode_app_client::rules::blobs::Blob {
                        name: format!("{blob}.svg"),
                        mime_type: "image/svg+xml".into(),
                        size: svg.len() as u64,
                        bytes: svg.into_bytes(),
                    },
                    cx.svg_renderer(),
                )
                .expect("the synthetic shot decodes");
                view.transcript.set_image(
                    blob.to_owned(),
                    minicode_ui::photos::ImageLoad::Ready(image),
                );
            }
            cx.notify();
        })
        .expect("show the sent images");
    bench::settle(&mut capture, window.into());
    let out = std::env::var_os("SIMPLE_FEED_CAPTURE_OUT").map(std::path::PathBuf::from);
    save(
        &mut capture,
        window.into(),
        out.as_deref(),
        "sent-attachments",
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen capture of a feed code block scrolled sideways; SIMPLE_FEED_CAPTURE_OUT saves the frame"]
fn capture_a_code_block_scrolled_sideways() {
    use crate::session_view::scroll_perf_tests::bench;
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    let data = tempfile::tempdir().expect("isolated preferences");
    capture.app().update(|cx| {
        crate::settings::runtime::init(data.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let machines = capture.app().new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let window = capture
        .app()
        .open_window(gpui::size(px(900.), px(640.)), move |_, cx| {
            session_view(machines, cx)
        })
        .expect("off-screen SessionView");
    bench::settle(&mut capture, window.into());
    let command = format!(
        "cd /work/atlas && MINICODE_CODESIGN_IDENTITY=\"Apple Development: Synthetic Owner (TEAM000000)\" {}",
        (0..12)
            .map(|at| format!("STEP_{at:02}=on "))
            .collect::<String>()
    );
    let reply = format!(
        "Run this when the other agents are done:\n\n```sh\n{command}\n```\n\nIt builds the release app first."
    );
    window
        .update(capture.app(), |view, _, cx| {
            view.seed(
                serde_json::from_value(json!({
                    "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
                    "createdAt": 0, "updatedAt": 1,
                    "session": {
                        "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                        "runtimeMode": "supervised", "title": "Install", "cwd": "/work/atlas",
                        "busy": false, "blocks": [
                            { "role": "user", "id": "u1", "text": "How do I install the new build?",
                              "durationMs": 9000, "startedAt": NINE_AM_UTC,
                              "turn": { "runId": "r1", "state": "settled" } },
                            { "role": "assistant", "id": "a1", "text": reply }
                        ]
                    }
                }))
                .expect("a synthetic session"),
                cx,
            );
            view.error = None;
        })
        .expect("seed the wide command");
    bench::settle(&mut capture, window.into());
    let copy = capture
        .app()
        .update_window(window.into(), |_, window, cx| {
            minicode_ui::locator::start_locating(cx);
            minicode_ui::locator::fresh_frame(window, cx)
                .into_iter()
                .find(|located| located.label.as_ref() == "Copy code")
                .expect("the code block's copy button")
                .bounds
        })
        .expect("locate the code block");
    capture
        .app()
        .update_window(window.into(), |_, window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                    position: gpui::point(copy.left() - px(300.), copy.bottom() + px(30.)),
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(-260.), px(0.))),
                    touch_phase: gpui::TouchPhase::Started,
                    ..Default::default()
                }),
                cx,
            );
        })
        .expect("scroll the code sideways");
    bench::settle(&mut capture, window.into());
    let out = std::env::var_os("SIMPLE_FEED_CAPTURE_OUT").map(std::path::PathBuf::from);
    save(&mut capture, window.into(), out.as_deref(), "code-scrolled");
}
