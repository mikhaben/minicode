use gpui::{Modifiers, TestAppContext, VisualTestContext};
use minicode_app_client::rules::escape_stop::ESCAPE_STOP_WINDOW;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::ClientOptions;
use minicode_connection::minicode_protocol::ClientKind;
use minicode_connection::minicode_protocol::minibot::MinibotProfile;
use minicode_connection::minicode_protocol::sessions::HostSession;
use minicode_theme::MiniMode;
use serde_json::json;

use super::*;
use crate::live::Status;

fn idle_home_with_background_work() -> HostSession {
    serde_json::from_value(json!({
        "projectId": "p-home", "app": "minibot", "revision": 1, "createdAt": 0, "updatedAt": 0, "status": "idle",
        "session": { "id": "home-1", "title": "Mini", "cwd": "/synthetic", "harness": "claude",
            "model": "claude:opus", "modelSettings": {}, "runtimeMode": "supervised", "blocks": [],
            "backgroundTasks": ["pnpm dev"] }
    }))
    .expect("a synthetic home session")
}

fn composer(cx: &mut TestAppContext) -> (Entity<Composer>, Entity<Live>, &mut VisualTestContext) {
    cx.update(|cx| crate::app::apply_theme(MiniMode::Night, cx));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.open_at("atlas");
        live.profile = Some(
            serde_json::from_value(json!({
                "name": "Mini", "shape": "round", "color": "mint", "tone": "warm", "keepInMind": "",
                "onboarded": true, "updatedAt": 1,
                "home": { "sessionId": "home-1", "projectId": "p-home", "cwd": "/synthetic" }
            }))
            .expect("a synthetic profile"),
        );
        live.home = Some(idle_home_with_background_work());
    });
    let held = live.clone();
    let (composer, cx) = cx.add_window_view(move |window, cx| {
        let drafts = cx.new(|_| DraftStore::default());
        Composer::new(held, drafts, window, cx)
    });
    cx.run_until_parked();
    (composer, live, cx)
}

#[gpui::test]
fn control_audit_attach_opens_only_the_injected_picker_and_send_uses_the_typed_draft(
    cx: &mut TestAppContext,
) {
    let (composer, live, cx) = composer(cx);
    let attach = cx.debug_bounds("attach").expect("Attach files");
    cx.simulate_click(attach.center(), Modifiers::none());
    assert!(
        cx.did_prompt_for_paths(),
        "Attach reaches GPUI's test picker, never the OS picker"
    );
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && options.multiple && !options.directories);
        None
    });
    cx.run_until_parked();
    assert!(!cx.did_prompt_for_paths());
    cx.update(|window, cx| {
        window.activate_window();
        composer.read(cx).field.focus_handle(cx).focus(window, cx);
    });
    cx.simulate_input("A clicked send");
    cx.run_until_parked();
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer.field_text(cx)),
        "A clicked send"
    );
    let send = cx.debug_bounds("send").expect("Send");
    cx.simulate_click(send.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(
        live.read_with(cx, |live, _| live.sending.is_some()),
        "Send submits the nonempty draft"
    );
}

fn ready_stops(cx: &mut VisualTestContext) -> Entity<BackgroundStops> {
    cx.update(|_, cx| {
        cx.new(|_| {
            let mut stops = BackgroundStops::new("home-1", true);
            stops.session(Some(&idle_home_with_background_work()));
            stops.projects(vec!["p-home".into()]);
            stops.agents(Vec::new());
            stops.active(Vec::new());
            stops
        })
    })
}

#[gpui::test]
fn with_only_background_work_the_round_stop_asks_to_stop_all(cx: &mut TestAppContext) {
    let (composer, _live, cx) = composer(cx);
    assert!(
        cx.debug_bounds("stop").is_none(),
        "an idle home with no stop to ask offers Send"
    );
    let stops = ready_stops(cx);
    cx.update(|_, cx| {
        composer.update(cx, |composer, cx| {
            composer.set_stops(Some(stops.clone()), cx);
            cx.notify();
        })
    });
    cx.run_until_parked();
    let stop = cx.debug_bounds("stop").expect("Stop replaces Send");
    assert!(cx.debug_bounds("send").is_none());
    cx.simulate_click(stop.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(
        cx.update(|_, cx| stops.read(cx).asking()),
        "Stop asks before stopping all work"
    );
}

fn profile(name: &str) -> MinibotProfile {
    serde_json::from_value(json!({
        "name": name, "shape": "round", "color": "mint", "tone": "warm", "keepInMind": "",
        "onboarded": true, "updatedAt": 1,
        "home": { "sessionId": "home-1", "projectId": "p-home", "cwd": "/synthetic" }
    }))
    .expect("a synthetic profile")
}

#[gpui::test]
fn the_prompt_names_the_bot_on_its_home_and_says_when_the_conversation_is_unavailable(
    cx: &mut TestAppContext,
) {
    let (composer, live, cx) = composer(cx);
    let placeholder =
        |cx: &mut VisualTestContext| cx.update(|_, cx| composer.read(cx).placeholder(cx));
    assert_eq!(placeholder(cx), "Message Mini");
    cx.update(|_, cx| {
        live.update(cx, |live, cx| {
            live.profile = Some(profile("Pip"));
            cx.notify();
        })
    });
    cx.run_until_parked();
    assert_eq!(placeholder(cx), "Message Pip");
    cx.update(|_, cx| {
        live.update(cx, |live, cx| {
            live.status = Status::Reconnecting {
                attempt: 1,
                message: "lost".into(),
            };
            cx.notify();
        })
    });
    cx.run_until_parked();
    assert_eq!(placeholder(cx), "Message Pip");
}

#[gpui::test]
fn a_side_chat_says_message_without_the_bots_name(cx: &mut TestAppContext) {
    cx.update(|cx| crate::app::apply_theme(MiniMode::Night, cx));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let options = ClientOptions {
        device: None,
        version: None,
        stamp: None,
        id: "minibot-native-test".into(),
        kind: ClientKind::Desktop,
        name: "Mini".into(),
        app: None,
        grant: None,
        features: Vec::new(),
        observer: None,
    };
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
    let side = cx.new(|cx| Live::following(machines, MachineId::local(), "side-1".into(), cx));
    side.update(cx, |live, _| {
        live.open_at("atlas");
        live.profile = Some(profile("Pip"));
    });
    let held = side.clone();
    let (composer, cx) = cx.add_window_view(move |window, cx| {
        let drafts = cx.new(|_| DraftStore::default());
        Composer::new(held, drafts, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| composer.read(cx).placeholder(cx)),
        "Message"
    );
}

struct EscapeHost;

fn watching_escape(
    cx: &mut TestAppContext,
) -> (
    Entity<EscapeHost>,
    Entity<BackgroundStops>,
    &mut VisualTestContext,
) {
    let (composer, _live, cx) = composer(cx);
    let stops = ready_stops(cx);
    let host = cx.update(|window, cx| {
        window.activate_window();
        composer.update(cx, |composer, cx| {
            composer.set_stops(Some(stops.clone()), cx)
        });
        let owner = composer.clone();
        let host = cx.new(|_| EscapeHost);
        host.update(cx, |_, cx| {
            for watch in
                escape_stop::observe(move |_: &EscapeHost, _, _| Some(owner.clone()), window, cx)
            {
                watch.detach();
            }
        });
        host
    });
    cx.run_until_parked();
    (host, stops, cx)
}

fn asking(cx: &mut VisualTestContext, stops: &Entity<BackgroundStops>) -> bool {
    cx.update(|_, cx| stops.read(cx).asking())
}

#[gpui::test]
fn a_first_escape_only_arms_stop_and_a_second_asks_to_stop(cx: &mut TestAppContext) {
    let (_host, stops, cx) = watching_escape(cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("stop-armed").is_some(), "Stop shows esc");
    assert!(!asking(cx, &stops), "one Escape stops nothing");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(asking(cx, &stops), "the second Escape stops");
    assert!(cx.debug_bounds("stop-armed").is_none());
}

#[gpui::test]
fn another_key_a_click_or_the_window_lapsing_disarms_stop(cx: &mut TestAppContext) {
    let (_host, stops, cx) = watching_escape(cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.simulate_keystrokes("a");
    cx.run_until_parked();
    assert!(cx.debug_bounds("stop-armed").is_none(), "a key disarms");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let field = cx.debug_bounds("composer").expect("the composer");
    cx.simulate_click(field.origin + point(px(20.), px(20.)), Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("stop-armed").is_none(), "a click disarms");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.executor().advance_clock(ESCAPE_STOP_WINDOW);
    cx.run_until_parked();
    assert!(cx.debug_bounds("stop-armed").is_none(), "the window lapses");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!asking(cx, &stops), "an Escape after the window arms again");
    assert!(cx.debug_bounds("stop-armed").is_some());
}

fn file_at(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).expect("a synthetic file");
    path
}

struct Dropping(Entity<Composer>);

impl Render for Dropping {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .child(self.0.clone())
            .child(drop_target(&self.0, px(0.), cx))
    }
}

#[gpui::test]
fn picked_files_show_as_chips_that_remove_and_grow_the_composer(cx: &mut TestAppContext) {
    let (composer, _live, cx) = composer(cx);
    let dir = tempfile::tempdir().expect("a temp dir");
    let one_row = cx.debug_bounds("send").expect("Send").size.height;
    let files = draft_files::from_paths(&[file_at(&dir, "notes.txt", b"hello")]);
    cx.update(|_, cx| composer.update(cx, |composer, cx| composer.add(files, cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("draft-file-notes.txt").is_some());
    let tall = cx.debug_bounds("send").expect("Send").size.height;
    assert!(tall < one_row, "two rows use the smaller buttons");
    let chip = cx.debug_bounds("draft-file-notes.txt").expect("the chip");
    cx.simulate_mouse_move(chip.center(), None, Modifiers::none());
    let remove = cx
        .debug_bounds("remove-file-notes.txt")
        .expect("the corner remove");
    cx.simulate_click(remove.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("draft-file-notes.txt").is_none());
}

fn field_focused(composer: &Entity<Composer>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| composer.read(cx).field.focus_handle(cx).is_focused(window))
}

#[gpui::test]
fn every_composer_press_preserves_the_placeholders_laid_out_bounds(cx: &mut TestAppContext) {
    let (composer, live, cx) = composer(cx);
    cx.update(|window, cx| {
        window.activate_window();
        let agent = crate::session_agent::SessionAgent::shared(&live, cx);
        agent.update(cx, |agent, cx| {
            agent.ready(crate::session_agent::tests::options(), cx)
        });
    });
    let bounds = |cx: &mut VisualTestContext| {
        composer
            .read_with(cx, |composer, cx| composer.field.read(cx).text_bounds())
            .expect("the placeholder is laid out")
    };
    for scale in [1., 1.5, 2.] {
        cx.simulate_scale_factor_change(scale);
        cx.run_until_parked();
        let before = bounds(cx);
        for selector in ["attach", crate::model_pill::PILL, "send"] {
            let control = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} is drawn"));
            cx.simulate_mouse_down(control.center(), gpui::MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(bounds(cx), before, "{selector} down at {scale}");
            cx.simulate_mouse_up(control.center(), gpui::MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(bounds(cx), before, "{selector} up at {scale}");
            if cx.did_prompt_for_paths() {
                cx.simulate_path_prompt_response(|_| None);
            }
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            for _ in 0..3 {
                cx.update(|window, cx| window.simulate_next_frame(cx));
                cx.run_until_parked();
                assert_eq!(bounds(cx), before, "{selector} later frame at {scale}");
            }
        }
        cx.update(|window, cx| composer.read(cx).field.focus_handle(cx).focus(window, cx));
        cx.run_until_parked();
        assert!(field_focused(&composer, cx));
        assert_eq!(bounds(cx), before, "focus at {scale}");
        cx.update(|window, cx| window.blur(cx));
        cx.run_until_parked();
        assert_eq!(bounds(cx), before, "blur at {scale}");
    }
}

#[gpui::test]
fn picking_or_removing_a_file_puts_focus_back_in_the_message_field(cx: &mut TestAppContext) {
    let (composer, _live, cx) = composer(cx);
    let dir = tempfile::tempdir().expect("a temp dir");
    let picked = file_at(&dir, "notes.txt", b"hello");
    cx.update(|window, cx| {
        window.activate_window();
        window.blur(cx);
    });
    let attach = cx.debug_bounds("attach").expect("Attach files");
    cx.simulate_click(attach.center(), Modifiers::none());
    cx.update(|window, cx| window.blur(cx));
    cx.simulate_path_prompt_response(move |_| Some(vec![picked.clone()]));
    cx.run_until_parked();
    assert!(cx.debug_bounds("draft-file-notes.txt").is_some());
    assert!(field_focused(&composer, cx), "a pick returns to the field");
    cx.update(|window, cx| window.blur(cx));
    let chip = cx.debug_bounds("draft-file-notes.txt").expect("the chip");
    cx.simulate_mouse_move(chip.center(), None, Modifiers::none());
    let remove = cx
        .debug_bounds("remove-file-notes.txt")
        .expect("the corner remove");
    cx.simulate_click(remove.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("draft-file-notes.txt").is_none());
    assert!(
        field_focused(&composer, cx),
        "a removal returns to the field"
    );
}

#[gpui::test]
fn a_pasted_photo_joins_the_draft_and_text_still_pastes(cx: &mut TestAppContext) {
    cx.update(minicode_ui::field::bind_keys);
    let (composer, _live, cx) = composer(cx);
    cx.update(|window, cx| {
        window.activate_window();
        cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            vec![0; 8],
        )));
    });
    cx.simulate_keystrokes("cmd-v");
    assert!(cx.debug_bounds("draft-file-image.png").is_some());
    assert_eq!(cx.update(|_, cx| composer.read(cx).field_text(cx)), "");
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("words".into())));
    cx.simulate_keystrokes("cmd-v");
    assert_eq!(cx.update(|_, cx| composer.read(cx).field_text(cx)), "words");
}

#[gpui::test]
fn copied_message_metadata_pastes_text_and_embedded_files_into_minibot(cx: &mut TestAppContext) {
    cx.update(minicode_ui::field::bind_keys);
    let (composer, _live, cx) = composer(cx);
    cx.update(|window, cx| {
        window.activate_window();
        composer.read(cx).field.focus_handle(cx).focus(window, cx);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string_with_json_metadata(
            "Message".into(),
            json!({"text":"Message", "minicodeFiles":[
                {"name":"restored.txt", "mimeType":"text/plain", "bytes":[104,105]}
            ]}),
        ));
    });
    cx.simulate_keystrokes("cmd-v");
    assert!(
        cx.debug_bounds("draft-file-restored.txt").is_some(),
        "metadata files join Mini's draft"
    );
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer.field_text(cx)),
        "Message"
    );
}

#[gpui::test]
fn files_dropped_on_the_conversation_join_the_draft(cx: &mut TestAppContext) {
    let (composer, _live, cx) = composer(cx);
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = file_at(&dir, "drop.md", b"# hi");
    let held = composer.clone();
    let (_host, cx) = cx.add_window_view(move |_, _| Dropping(held));
    cx.run_until_parked();
    let at = point(px(200.), px(200.));
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position: at,
        paths: ExternalPaths(vec![path].into()),
    });
    cx.simulate_event(gpui::FileDropEvent::Submit { position: at });
    cx.run_until_parked();
    assert!(cx.debug_bounds("draft-file-drop.md").is_some());
}

#[gpui::test]
fn an_oversized_file_is_refused_with_the_limit_and_files_without_a_machine_do_not_send(
    cx: &mut TestAppContext,
) {
    let (composer, live, cx) = composer(cx);
    let dir = tempfile::tempdir().expect("a temp dir");
    let mut huge = DraftFile::from_path(&file_at(&dir, "huge.bin", b"x")).expect("a file");
    huge.size = 20 * 1024 * 1024 + 1;
    cx.update(|_, cx| composer.update(cx, |composer, cx| composer.add(vec![huge], cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("draft-file-huge.bin").is_none());
    let notice = cx.update(|_, cx| composer.read(cx).notice.clone());
    assert!(notice.is_some_and(|notice| notice.contains("blob_upload_bytes=20971520")));
    let files = draft_files::from_paths(&[file_at(&dir, "a.txt", b"a")]);
    cx.update(|_, cx| composer.update(cx, |composer, cx| composer.add(files, cx)));
    let sent = cx.update(|_, cx| composer.update(cx, |composer, cx| composer.send(cx)));
    assert!(!sent);
    let notice = cx.update(|_, cx| composer.read(cx).notice.clone());
    assert_eq!(notice.as_deref(), Some(NO_CONNECTIONS));
    assert!(cx.update(|_, cx| live.read(cx).sending.is_none()));
    assert!(
        cx.debug_bounds("draft-file-a.txt").is_some(),
        "the draft keeps its file"
    );
}

#[gpui::test]
fn typing_continues_while_a_send_is_pending_and_acceptance_keeps_what_came_after(
    cx: &mut TestAppContext,
) {
    let (composer, live, cx) = composer(cx);
    cx.update(|window, _| window.activate_window());
    let sent = cx.update(|_, cx| {
        composer.update(cx, |composer, cx| {
            composer.type_and_send("hello".into(), cx)
        })
    });
    assert!(sent);
    cx.run_until_parked();
    cx.simulate_input(" again");
    assert_eq!(
        cx.update(|_, cx| composer.read(cx).field_text(cx)),
        "hello again",
        "the field stays editable while the send is pending"
    );
    let first = live.read_with(cx, |live, _| {
        live.sending
            .as_ref()
            .expect("a pending send")
            .send_id
            .clone()
    });
    assert!(
        !composer.update(cx, |composer, cx| composer.send(cx)),
        "a second send waits for the first"
    );
    live.update(cx, |live, cx| {
        live.sending = None;
        cx.emit(crate::live::Accepted { send_id: first });
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| composer.read(cx).field_text(cx)),
        "hello again",
        "text typed after sending survives its acceptance"
    );
}

#[gpui::test]
fn one_line_wider_than_the_field_grows_the_composer_to_two_rows(cx: &mut TestAppContext) {
    let (_composer, _live, cx) = composer(cx);
    cx.update(|window, cx| {
        minicode_ui::field::bind_keys(cx);
        window.activate_window();
    });
    let send = |cx: &mut VisualTestContext| cx.debug_bounds("send").expect("Send").size.height;
    let one_row = send(cx);
    cx.simulate_input("short");
    cx.run_until_parked();
    assert_eq!(send(cx), one_row, "a short line stays in one row");
    cx.simulate_input(&" word".repeat(200));
    cx.run_until_parked();
    assert!(
        send(cx) < one_row,
        "a wrapped line takes the two-row layout"
    );
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input("short");
    cx.run_until_parked();
    assert_eq!(send(cx), one_row, "it returns to one row");
}

#[gpui::test]
fn an_upload_that_fails_partway_keeps_the_draft_and_its_files_and_says_so(cx: &mut TestAppContext) {
    use crate::live::tests::flows::{FLOW_WAIT, user_texts};
    use crate::live::tests::mock_flow::{connect, serve};
    let (_server, endpoint) = serve("upload-partial");
    let (live, _runtime) = connect(cx, endpoint);
    cx.update(|cx| crate::app::apply_theme(MiniMode::Night, cx));
    let held = live.clone();
    let (composer, cx) = cx.add_window_view(move |window, cx| {
        let drafts = cx.new(|_| DraftStore::default());
        Composer::new(held, drafts, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    let big = vec![7u8; minicode_app_client::rules::blobs::UPLOAD_CHUNK_BYTES + 1];
    let size = big.len() as u64;
    let files = vec![DraftFile::new(
        minicode_ui::draft_files::Bytes::Held(std::sync::Arc::new(big)),
        "big.bin",
        None,
        size,
    )];
    cx.update(|_, cx| composer.update(cx, |composer, cx| composer.add(files, cx)));
    cx.simulate_input("two chunks");
    cx.run_until_parked();
    let sent = cx.update(|_, cx| composer.update(cx, |composer, cx| composer.send(cx)));
    assert!(sent, "the composer starts the upload");
    let started = std::time::Instant::now();
    let notice = loop {
        cx.run_until_parked();
        if let Some(notice) = composer.read_with(cx, |composer, _| composer.notice.clone()) {
            break notice;
        }
        assert!(
            started.elapsed() < FLOW_WAIT,
            "no upload notice within {FLOW_WAIT:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(
        notice.starts_with(UPLOAD_FAILED)
            && notice.contains("Synthetic upload failure after the first chunk"),
        "{notice}"
    );
    let (text, names, locked) = cx.update(|_, cx| {
        let composer = composer.read(cx);
        let key = composer.shown.clone().expect("the home draft");
        let names: Vec<String> = composer
            .drafts
            .read(cx)
            .drafts
            .files(&key)
            .iter()
            .map(|file| file.name.clone())
            .collect();
        (
            composer.drafts.read(cx).drafts.text(&key).to_owned(),
            names,
            composer.locked(cx),
        )
    });
    assert_eq!(text, "two chunks");
    assert_eq!(names, ["big.bin"]);
    assert!(!locked, "the composer unlocks for a retry");
    assert!(cx.debug_bounds("draft-file-big.bin").is_some());
    assert_eq!(
        live.read_with(cx, |live, _| user_texts(live, "two chunks")),
        0
    );
}

#[test]
fn the_stop_tooltip_says_esc_again_only_while_a_stop_is_armed() {
    assert_eq!(super::stop_title(true), "Stop (Esc again)");
    assert_eq!(super::stop_title(false), "Stop");
}

fn ready_agent(live: &Entity<Live>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        let agent = crate::session_agent::SessionAgent::shared(live, cx);
        agent.update(cx, |agent, cx| {
            agent.ready(crate::session_agent::tests::options(), cx)
        });
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_model_pill_sits_left_of_the_message_pill_and_not_inside_it(cx: &mut TestAppContext) {
    let (_composer, live, cx) = composer(cx);
    ready_agent(&live, cx);
    let pill = cx
        .debug_bounds(crate::model_pill::PILL)
        .expect("the model pill is drawn");
    let input = cx.debug_bounds("composer").expect("the message pill");
    assert!(
        pill.right() <= input.left(),
        "the model pill is its own pill to the left of the input: {pill:?} vs {input:?}"
    );
    assert_eq!(
        pill.size.height, input.size.height,
        "a one-row composer and the model pill share a height"
    );
    assert!(
        cx.debug_bounds("model-chip").is_none(),
        "the chip inside the input is gone"
    );
}

#[gpui::test]
fn turning_off_in_chat_model_selection_removes_the_pill(cx: &mut TestAppContext) {
    let (_composer, live, cx) = composer(cx);
    ready_agent(&live, cx);
    assert!(cx.debug_bounds(crate::model_pill::PILL).is_some());
    cx.update(|_, cx| cx.set_global(crate::model_pill::ShowModelPicker(false)));
    cx.run_until_parked();
    assert!(cx.debug_bounds(crate::model_pill::PILL).is_none());
    let input = cx.debug_bounds("composer").expect("the message pill");
    let send = cx.debug_bounds("send").expect("Send");
    assert!(
        send.right() <= input.right(),
        "the input keeps its own controls"
    );
}

struct Dock {
    composer: Entity<Composer>,
    column: f32,
}

impl Render for Dock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().relative().child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .flex()
                .justify_center()
                .child(self.composer.read(cx).lane().probe())
                .child(
                    div()
                        .w_full()
                        .max_w(px(self.column))
                        .px(px(DOCK_INSET))
                        .child(self.composer.clone()),
                ),
        )
    }
}

const DOCK_INSET: f32 = 16.;

fn docked(cx: &mut TestAppContext, window: f32, column: f32) -> &mut VisualTestContext {
    let (composer, live, cx) = composer(cx);
    ready_agent(&live, cx);
    cx.update(|window, cx| {
        window.replace_root(cx, |_, _| Dock { composer, column });
    });
    cx.simulate_resize(gpui::size(px(window), px(800.)));
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    cx
}

#[gpui::test]
fn a_wide_column_hangs_the_model_pill_outside_and_keeps_the_message_pill_full_width(
    cx: &mut TestAppContext,
) {
    let cx = docked(cx, 1440., 760.);
    let pill = cx
        .debug_bounds(crate::model_pill::PILL)
        .expect("the model pill");
    let input = cx.debug_bounds("composer").expect("the message pill");
    assert_eq!(
        input.size.width,
        px(760. - 2. * DOCK_INSET),
        "the message pill keeps the transcript column's width"
    );
    assert_eq!(
        input.left(),
        px((1440. - 760.) / 2. + DOCK_INSET),
        "the message pill keeps its place in the column"
    );
    assert!(
        pill.right() <= input.left() - px(PILL_GAP - 0.5),
        "the model pill hangs left of the message pill with a gap: {pill:?} vs {input:?}"
    );
    assert_eq!(pill.bottom(), input.bottom());
}

#[gpui::test]
fn a_side_column_shrinks_the_model_pill_before_the_message_pill_goes_below_its_minimum(
    cx: &mut TestAppContext,
) {
    let cx = docked(cx, 280., 280.);
    let pill = cx
        .debug_bounds(crate::model_pill::PILL)
        .expect("the model pill");
    let input = cx.debug_bounds("composer").expect("the message pill");
    let send = cx.debug_bounds("send").expect("Send");
    assert!(
        input.size.width >= px(INPUT_MIN),
        "the message pill keeps room to type: {input:?}"
    );
    assert!(pill.right() <= input.left(), "{pill:?} vs {input:?}");
    assert!(
        pill.left() >= px(DOCK_INSET - 0.5),
        "the pill stays in the column: {pill:?}"
    );
    assert!(send.right() <= input.right());
}
