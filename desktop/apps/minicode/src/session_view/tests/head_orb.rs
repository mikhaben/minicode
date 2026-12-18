use super::*;
use minicode_ui::orb::{MORPH, TRACKS_STARTED};
use std::time::Duration;

struct Pane {
    view: Entity<SessionView>,
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().size_full().child(minicode_ui::orb::layer(
            "session-pane-orbs",
            self.view
                .clone()
                .cached(gpui::StyleRefinement::default().size_full().min_w_0()),
        ))
    }
}

struct Layered<'a> {
    view: Entity<SessionView>,
    cx: &'a mut gpui::VisualTestContext,
    _runtime: tokio::runtime::Runtime,
}

fn layered(cx: &mut gpui::TestAppContext) -> Layered<'_> {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let machines = cx.new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let (pane, cx) = cx.add_window_view(move |_, cx| {
        let machine = Machine {
            machines,
            id: minicode_connection::machines::MachineId("atlas".into()),
        };
        let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
        let key = DraftKey {
            environment_id: "atlas".into(),
            session_id: "s-1".into(),
        };
        let clock = Rc::new(Clock::system());
        let view = cx.new(|cx| SessionView::new(key, "row-1".into(), composer, machine, clock, cx));
        Pane { view }
    });
    cx.run_until_parked();
    let view = pane.read_with(cx, |pane, _| pane.view.clone());
    Layered {
        view,
        cx,
        _runtime: runtime,
    }
}

fn session(
    revision: u64,
    running: bool,
    blocks: serde_json::Value,
    extra: serde_json::Value,
) -> minicode_connection::minicode_protocol::sessions::HostSession {
    let mut session = json!({
        "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
        "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas", "busy": running,
        "blocks": blocks
    });
    session
        .as_object_mut()
        .expect("a session object")
        .extend(extra.as_object().expect("extra fields").clone());
    serde_json::from_value(json!({
        "projectId": "p", "app": "minicode", "revision": revision,
        "status": if running { "running" } else { "idle" },
        "createdAt": 0, "updatedAt": revision,
        "session": session
    }))
    .expect("a synthetic session")
}

fn prompt(id: &str, state: &str) -> serde_json::Value {
    json!({ "role": "user", "id": id, "text": format!("Prompt {id}"), "durationMs": 9000,
        "turn": { "runId": format!("run-{id}"), "state": state } })
}

fn read(id: &str, status: &str) -> serde_json::Value {
    json!({ "role": "tool", "id": id, "title": "Read", "kind": "read", "status": status,
        "preview": { "kind": "read", "path": "/work/atlas/src/auth.ts" } })
}

fn edit(id: &str, status: &str) -> serde_json::Value {
    json!({ "role": "tool", "id": id, "title": "Edit", "kind": "edit", "status": status,
        "preview": { "kind": "edit", "path": "/work/atlas/src/auth.ts" } })
}

fn task(id: &str, status: &str) -> serde_json::Value {
    json!({ "role": "tool", "id": id, "title": "Task: review", "kind": "task", "status": status,
        "callId": format!("call-{id}") })
}

fn reply(id: &str, text: &str) -> serde_json::Value {
    json!({ "role": "assistant", "id": id, "text": text })
}

fn show(opened: &mut Layered, host: minicode_connection::minicode_protocol::sessions::HostSession) {
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            Ok(Step::Snapshot {
                data: serde_json::from_value(json!({ "kind": "snapshot", "value": host }))
                    .expect("a session snapshot"),
                cursor: "c1".into(),
            }),
            cx,
        )
    });
    settle(opened.cx);
}

fn past_the_status_hold(opened: &mut Layered) {
    opened.cx.executor().advance_clock(Duration::from_secs(1));
    settle(opened.cx);
}

fn tracks_started(during: impl FnOnce()) -> u32 {
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    during();
    gpui::frame_stats::take()
        .counters
        .into_iter()
        .find_map(|(name, count)| (name == TRACKS_STARTED).then_some(count))
        .unwrap_or(0)
}

fn first_show(
    opened: &mut Layered,
    host: minicode_connection::minicode_protocol::sessions::HostSession,
) {
    let started = tracks_started(|| show(opened, host));
    assert!(started >= 1, "the head's first draw starts its track");
}

fn head_shape(opened: &mut Layered) -> gpui::Size<gpui::Pixels> {
    let held = opened
        .cx
        .debug_bounds("head-orb")
        .expect("the head orb is drawn");
    opened.cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .map(|quad| {
                gpui::Bounds::new(
                    gpui::point(
                        px(quad.bounds.origin.x.0 / scale),
                        px(quad.bounds.origin.y.0 / scale),
                    ),
                    gpui::size(
                        px(quad.bounds.size.width.0 / scale),
                        px(quad.bounds.size.height.0 / scale),
                    ),
                )
            })
            .filter(|quad| {
                quad.left() >= held.left()
                    && quad.right() <= held.right()
                    && quad.top() >= held.top()
                    && quad.bottom() <= held.bottom()
            })
            .reduce(|a, b| a.union(&b))
            .expect("the head orb paints its dots")
            .size
    })
}

fn after(opened: &mut Layered, seconds: f64) {
    opened
        .cx
        .executor()
        .advance_clock(Duration::from_secs_f64(seconds));
    settle(opened.cx);
}

fn menu_above_live_orb(opened: &mut Layered, selector: &'static str) {
    let orb = opened.cx.debug_bounds("head-orb").expect("live orb");
    let menu = opened.cx.debug_bounds(selector).expect("open menu");
    assert!(
        !orb.intersect(&menu).is_empty(),
        "menu {menu:?} must cover orb {orb:?}"
    );
    opened.cx.update(|window, _| {
        let scale = window.scale_factor();
        let orb = orb.scale(scale);
        let menu = menu.scale(scale);
        let quads = window.painted_quads();
        let dots: Vec<_> = quads
            .iter()
            .filter(|quad| {
                orb.contains(&quad.bounds.origin) && quad.bounds.size.width.0 < 5. * scale
            })
            .collect();
        assert!(!dots.is_empty(), "live orb paints dots");
        let surface = quads
            .iter()
            .filter(|quad| {
                quad.bounds.contains(&menu.center())
                    && quad.bounds.size.width >= menu.size.width
                    && quad.bounds.size.width.0 <= menu.size.width.0 + 16. * scale
                    && quad.bounds.size.height >= menu.size.height
                    && quad.bounds.size.height.0 <= menu.size.height.0 + 16. * scale
            })
            .map(|quad| quad.order)
            .max()
            .expect("menu surface");
        assert!(
            dots.iter().all(|dot| dot.order < surface),
            "menu must paint after the orb layer"
        );
    });
}

#[gpui::test]
fn slash_menu_paints_above_a_live_feed_orb(cx: &mut gpui::TestAppContext) {
    let mut opened = layered(cx);
    opened.cx.simulate_resize(gpui::size(px(800.), px(360.)));
    first_show(
        &mut opened,
        session(1, true, json!([prompt("u1", "running")]), json!({})),
    );
    let composer = opened
        .view
        .read_with(opened.cx, |view, _| view.composer.clone());
    composer.update(opened.cx, |composer, cx| composer.set_text("/", cx));
    settle(opened.cx);
    menu_above_live_orb(&mut opened, "skill-picker");
}

fn orb_dots(opened: &mut Layered, orb: gpui::Bounds<gpui::Pixels>) -> usize {
    opened.cx.update(|window, _| {
        let scale = window.scale_factor();
        let orb = orb.scale(scale);
        window
            .painted_quads()
            .iter()
            .filter(|quad| {
                orb.contains(&quad.bounds.origin) && quad.bounds.size.width.0 < 5. * scale
            })
            .count()
    })
}

#[gpui::test]
fn the_drop_light_covers_a_live_feed_orb_beneath_it(cx: &mut gpui::TestAppContext) {
    let mut opened = layered(cx);
    opened.cx.simulate_resize(gpui::size(px(800.), px(360.)));
    let long =
        "The auth flow reads the session cookie, checks its signature and refreshes it. ".repeat(4);
    first_show(
        &mut opened,
        session(
            1,
            true,
            json!([
                prompt("u1", "running"),
                read("t1", "completed"),
                edit("t2", "completed"),
                reply("a1", &long),
                read("t3", "in_progress")
            ]),
            json!({}),
        ),
    );
    let orb = opened.cx.debug_bounds("head-orb").expect("live orb");
    assert!(
        orb.center().y > px(180.),
        "the orb sits in the bottom half: {orb:?}"
    );
    assert!(orb_dots(&mut opened, orb) > 0, "the live orb paints dots");
    let files = tempfile::tempdir().expect("synthetic files");
    let notes = files.path().join("notes.txt");
    std::fs::write(&notes, "synthetic").expect("write fixture");
    opened.cx.simulate_event(gpui::FileDropEvent::Entered {
        position: orb.center(),
        paths: gpui::ExternalPaths(vec![notes].into()),
    });
    after(&mut opened, 1.);
    assert_eq!(
        opened
            .view
            .read_with(opened.cx, |view, cx| view.drop_light.read(cx).stage()),
        minicode_ui::drop_light::Stage::Active
    );
    assert_eq!(
        orb_dots(&mut opened, orb),
        0,
        "the frosted field covers the orb instead of the orb layer painting over it"
    );
}

#[gpui::test]
fn plus_menu_paints_above_a_live_feed_orb(cx: &mut gpui::TestAppContext) {
    let mut opened = layered(cx);
    opened.cx.simulate_resize(gpui::size(px(800.), px(360.)));
    first_show(
        &mut opened,
        session(1, true, json!([prompt("u1", "running")]), json!({})),
    );
    click(opened.cx, "composer-plus");
    menu_above_live_orb(&mut opened, "composer-plus-menu");
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen composer overlays; set COMPOSER_OVERLAYS_OUT"]
fn capture_composer_overlays() {
    use gpui::HeadlessAppContext;
    use gpui_apple::{AppleTextSystem, metal_renderer::MetalHeadlessRenderer};
    use std::sync::Arc;

    let out =
        std::path::PathBuf::from(std::env::var("COMPOSER_OVERLAYS_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    let root = tempfile::tempdir().expect("isolated settings");
    let runtime = minicode_connection::runtime().expect("runtime");
    let mut app = HeadlessAppContext::with_platform(
        Arc::new(AppleTextSystem::new()),
        Arc::new(minicode_ui::IconAssets),
        || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
    );
    app.allow_parking();
    app.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let window = app.open_window(gpui::size(px(800.), px(360.)), |_, cx| {
        cx.new(|cx| {
            let machines = cx.new(|_| minicode_connection::machines::Machines::new(runtime.handle().clone(), crate::app::client_options()));
            let machine = Machine { machines, id: minicode_connection::machines::MachineId("atlas".into()) };
            let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
            let view = cx.new(|cx| SessionView::new(DraftKey { environment_id: "atlas".into(), session_id: "s-1".into() }, "row-1".into(), composer, machine, Rc::new(Clock::system()), cx));
            view.update(cx, |view, cx| {
                view.step(Ok(Step::Snapshot {
                    data: serde_json::from_value(json!({ "kind": "snapshot", "value": session(1, true, json!([prompt("u1", "running")]), json!({})) })).expect("snapshot"),
                    cursor: "c1".into(),
                }), cx);
            });
            Pane { view }
        })
    }).expect("off-screen session");
    app.run_until_parked();
    window
        .update(&mut app, |pane, _, cx| {
            pane.view
                .read(cx)
                .composer
                .clone()
                .update(cx, |composer, cx| composer.set_text("/", cx));
        })
        .expect("open slash menu after mounting");
    app.run_until_parked();
    window
        .update(&mut app, |pane, _, cx| {
            assert!(
                pane.view
                    .read(cx)
                    .composer
                    .read(cx)
                    .menus()
                    .read(cx)
                    .is_open(cx),
                "slash menu must be open in the capture"
            );
        })
        .expect("slash menu ready");
    app.update_window(window.into(), |_, window, cx| {
        window.draw(cx).clear(cx);
    })
    .expect("draw");
    app.capture_screenshot(window.into())
        .expect("slash capture")
        .save(out.join("slash-over-live-orb.png"))
        .expect("save");
    window
        .update(&mut app, |pane, _, cx| {
            pane.view
                .read(cx)
                .composer
                .clone()
                .update(cx, |composer, cx| composer.set_text("", cx));
        })
        .expect("close slash menu");
    app.run_until_parked();
    let notes = out.join("synthetic-drop.txt");
    std::fs::write(&notes, "synthetic").expect("write fixture");
    window
        .update(&mut app, |pane, window, cx| {
            let composer = pane.view.read(cx).composer.read(cx);
            let position = composer.layout_bounds().expect("composer bounds").center();
            window.dispatch_event(
                gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Entered {
                    position,
                    paths: gpui::ExternalPaths(vec![notes].into()),
                }),
                cx,
            );
        })
        .expect("drag file");
    app.run_until_parked();
    app.update_window(window.into(), |_, window, cx| {
        window.draw(cx).clear(cx);
    })
    .expect("draw drop");
    app.capture_screenshot(window.into())
        .expect("drop capture")
        .save(out.join("drop-light-over-live-orb.png"))
        .expect("save");
}

#[gpui::test]
fn the_head_orb_morphs_into_the_first_tool_instead_of_starting_over(cx: &mut gpui::TestAppContext) {
    let mut opened = layered(cx);
    first_show(
        &mut opened,
        session(1, true, json!([prompt("u1", "running")]), json!({})),
    );
    assert!(opened.cx.debug_bounds("head-orb-thinking").is_some());
    past_the_status_hold(&mut opened);
    let started = tracks_started(|| {
        show(
            &mut opened,
            session(
                2,
                true,
                json!([prompt("u1", "running"), read("t1", "in_progress")]),
                json!({}),
            ),
        )
    });
    assert!(opened.cx.debug_bounds("head-orb-reading").is_some());
    after(&mut opened, MORPH / 2.);
    let morphing = head_shape(&mut opened);
    after(&mut opened, MORPH);
    let open = head_shape(&mut opened);
    assert!(
        morphing.width >= open.width * 0.5,
        "half way through the change the orb morphs at its width instead of turning edge-on: {morphing:?} then {open:?}"
    );
    assert_eq!(
        started, 0,
        "the first item gives the live line its history opener; the head orb keeps its track"
    );
}

#[gpui::test]
fn the_head_orb_keeps_its_track_while_replies_stream_and_tools_start_and_end(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = layered(cx);
    let blocks = |tail: Vec<serde_json::Value>| {
        let mut blocks = vec![prompt("u1", "running"), read("t1", "completed")];
        blocks.extend(tail);
        serde_json::Value::Array(blocks)
    };
    first_show(&mut opened, session(1, true, blocks(vec![]), json!({})));
    past_the_status_hold(&mut opened);
    let started = tracks_started(|| {
        let steps = [
            vec![reply("a1", "Reading the")],
            vec![reply("a1", "Reading the auth flow, then")],
            vec![
                reply("a1", "Reading the auth flow, then editing."),
                edit("t2", "in_progress"),
            ],
            vec![
                reply("a1", "Reading the auth flow, then editing."),
                edit("t2", "completed"),
            ],
            vec![
                reply("a1", "Reading the auth flow, then editing."),
                edit("t2", "completed"),
                reply("a2", "Done with the first pass"),
            ],
        ];
        for (at, tail) in steps.into_iter().enumerate() {
            show(
                &mut opened,
                session(at as u64 + 2, true, blocks(tail), json!({})),
            );
            past_the_status_hold(&mut opened);
        }
    });
    assert_eq!(
        started, 0,
        "streamed text and tool calls keep the head orb's track"
    );
}

#[gpui::test]
fn the_head_orb_morphs_into_agents_when_a_subagent_starts(cx: &mut gpui::TestAppContext) {
    let mut opened = layered(cx);
    let blocks = |tail: Vec<serde_json::Value>| {
        let mut blocks = vec![
            prompt("u1", "running"),
            read("t1", "completed"),
            reply("a1", "Handing the review to an agent."),
        ];
        blocks.extend(tail);
        serde_json::Value::Array(blocks)
    };
    first_show(&mut opened, session(1, true, blocks(vec![]), json!({})));
    past_the_status_hold(&mut opened);
    show(
        &mut opened,
        session(2, true, blocks(vec![task("g1", "in_progress")]), json!({})),
    );
    assert!(opened.cx.debug_bounds("head-orb-agents").is_some());
    after(&mut opened, MORPH / 2.);
    let morphing = head_shape(&mut opened);
    after(&mut opened, MORPH);
    let open = head_shape(&mut opened);
    assert!(
        morphing.width >= open.width * 0.5,
        "the head orb morphs into Agents while the subagent's row draws its own orb: {morphing:?} then {open:?}"
    );
}

#[gpui::test]
fn the_head_orb_keeps_its_track_from_the_live_line_to_the_footer_when_the_turn_ends(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = layered(cx);
    let blocks = |state: &str| {
        json!([
            prompt("u1", state),
            read("t1", "completed"),
            reply("a1", "All done.")
        ])
    };
    first_show(&mut opened, session(1, true, blocks("running"), json!({})));
    past_the_status_hold(&mut opened);
    let started =
        tracks_started(|| show(&mut opened, session(2, false, blocks("settled"), json!({}))));
    assert!(opened.cx.debug_bounds("head-orb-done").is_some());
    assert_eq!(
        started, 0,
        "the ended turn's footer draws the same head orb"
    );
}

#[gpui::test]
fn the_head_orb_keeps_its_track_from_the_live_line_to_the_line_after_while_work_runs_on(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = layered(cx);
    let blocks = |state: &str| {
        json!([
            prompt("u1", state),
            read("t1", "completed"),
            reply("a1", "Started the server.")
        ])
    };
    first_show(&mut opened, session(1, true, blocks("running"), json!({})));
    past_the_status_hold(&mut opened);
    let started = tracks_started(|| {
        show(
            &mut opened,
            session(
                2,
                false,
                blocks("settled"),
                json!({ "backgroundTasks": ["pnpm dev"] }),
            ),
        )
    });
    assert!(
        opened
            .cx
            .debug_bounds("head-orb-backgroundcommand")
            .is_some()
    );
    assert_eq!(
        started, 0,
        "the line after the turn draws the same head orb"
    );
}

#[gpui::test]
fn the_head_orb_keeps_its_track_when_the_next_prompt_is_sent_and_its_turn_starts(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = layered(cx);
    let first = || vec![prompt("u1", "settled"), reply("a1", "First answer.")];
    first_show(&mut opened, session(1, false, json!(first()), json!({})));
    after(&mut opened, MORPH + minicode_ui::orb::HOLD + 1.);
    let sending = tracks_started(|| {
        let mut blocks = first();
        blocks.push(prompt("u2", "submitted"));
        show(&mut opened, session(2, true, json!(blocks), json!({})));
    });
    assert!(opened.cx.debug_bounds("head-orb-sending").is_some());
    assert_eq!(sending, 0, "the sent prompt's line draws the same head orb");
    past_the_status_hold(&mut opened);
    let started = tracks_started(|| {
        let mut blocks = first();
        blocks.extend([prompt("u2", "running"), read("t2", "in_progress")]);
        show(&mut opened, session(3, true, json!(blocks), json!({})));
    });
    assert!(opened.cx.debug_bounds("head-orb-reading").is_some());
    assert_eq!(
        started, 0,
        "the new turn's live line draws the same head orb"
    );
}

const SIDE_SAMPLES: u32 = 12;
const SAMPLE_STEP: f64 = 0.37;

fn mean_painted_side(opened: &mut Layered) -> f32 {
    let mut total = 0.;
    for _ in 0..SIDE_SAMPLES {
        after(opened, SAMPLE_STEP);
        let shape = head_shape(opened);
        total += (shape.width.as_f32() * shape.height.as_f32()).sqrt();
    }
    total / SIDE_SAMPLES as f32
}

#[gpui::test]
fn a_background_command_head_draws_larger_than_the_idle_head_at_rest(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = layered(cx);
    let blocks = json!([prompt("u1", "settled"), reply("a1", "Started the server.")]);
    first_show(&mut opened, session(1, false, blocks.clone(), json!({})));
    after(&mut opened, MORPH + minicode_ui::orb::HOLD + 1.);
    assert!(opened.cx.debug_bounds("head-orb-idle").is_some());
    let idle = mean_painted_side(&mut opened);
    show(
        &mut opened,
        session(2, false, blocks, json!({ "backgroundTasks": ["pnpm dev"] })),
    );
    assert!(
        opened
            .cx
            .debug_bounds("head-orb-backgroundcommand")
            .is_some()
    );
    after(&mut opened, MORPH + minicode_ui::orb::RESIZE);
    let background = mean_painted_side(&mut opened);
    assert!(
        background > idle * 1.2,
        "a head with a background command paints {background:.1} pt on average, no larger than the idle head's {idle:.1} pt at rest"
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen head rows per status with Vivid status on and off; set HEAD_STATUS_OUT"]
fn capture_head_rows_per_status() {
    use gpui::HeadlessAppContext;
    use gpui_apple::{AppleTextSystem, metal_renderer::MetalHeadlessRenderer};
    use std::sync::Arc;

    let out = std::path::PathBuf::from(std::env::var("HEAD_STATUS_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    let runtime = minicode_connection::runtime().expect("runtime");
    let shell = || {
        json!({ "role": "tool", "id": "t9", "title": "Bash", "kind": "execute",
            "status": "in_progress", "preview": { "kind": "shell", "command": "pnpm test" } })
    };
    let scenes = [
        (
            "thinking",
            session(1, true, json!([prompt("u1", "running")]), json!({})),
        ),
        (
            "reading",
            session(
                1,
                true,
                json!([prompt("u1", "running"), read("t1", "in_progress")]),
                json!({}),
            ),
        ),
        (
            "running-command",
            session(
                1,
                true,
                json!([prompt("u1", "running"), shell()]),
                json!({}),
            ),
        ),
        (
            "sending",
            session(
                1,
                true,
                json!([
                    prompt("u0", "settled"),
                    reply("a0", "Done."),
                    prompt("u1", "submitted")
                ]),
                json!({}),
            ),
        ),
        (
            "background-command",
            session(
                1,
                false,
                json!([prompt("u1", "settled"), reply("a1", "Started the server.")]),
                json!({ "backgroundTasks": ["pnpm dev"] }),
            ),
        ),
        (
            "idle",
            session(
                1,
                false,
                json!([prompt("u1", "settled"), reply("a1", "All done.")]),
                json!({}),
            ),
        ),
    ];
    for vivid in [true, false] {
        for (name, host) in &scenes {
            let root = tempfile::tempdir().expect("isolated settings");
            let mut app = HeadlessAppContext::with_platform(
                Arc::new(AppleTextSystem::new()),
                Arc::new(minicode_ui::IconAssets),
                || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
            );
            app.allow_parking();
            app.update(|cx| {
                crate::settings::runtime::init(root.path(), cx);
                minicode_ui::screenshot::enter_capture_mode(cx);
                let mut prefs = cx
                    .try_global::<crate::settings::appearance::Preferences>()
                    .cloned()
                    .unwrap_or_default();
                prefs.vivid_status = vivid;
                prefs.apply(cx);
            });
            let host = host.clone();
            let handle = runtime.handle().clone();
            let window = app
                .open_window(gpui::size(px(640.), px(300.)), move |_, cx| {
                    cx.new(|cx| {
                        let machines = cx.new(|_| {
                            minicode_connection::machines::Machines::new(
                                handle,
                                crate::app::client_options(),
                            )
                        });
                        let machine = Machine {
                            machines,
                            id: minicode_connection::machines::MachineId("atlas".into()),
                        };
                        let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
                        let view = cx.new(|cx| {
                            SessionView::new(
                                DraftKey {
                                    environment_id: "atlas".into(),
                                    session_id: "s-1".into(),
                                },
                                "row-1".into(),
                                composer,
                                machine,
                                Rc::new(Clock::system()),
                                cx,
                            )
                        });
                        view.update(cx, |view, cx| {
                            view.step(
                                Ok(Step::Snapshot {
                                    data: serde_json::from_value(
                                        json!({ "kind": "snapshot", "value": host }),
                                    )
                                    .expect("snapshot"),
                                    cursor: "c1".into(),
                                }),
                                cx,
                            );
                        });
                        Pane { view }
                    })
                })
                .expect("off-screen session");
            app.run_until_parked();
            app.update_window(window.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
            })
            .expect("draw");
            let tone = if vivid { "vivid" } else { "plain" };
            app.capture_screenshot(window.into())
                .expect("head capture")
                .save(out.join(format!("head-{name}-{tone}.png")))
                .expect("save");
        }
    }
}
