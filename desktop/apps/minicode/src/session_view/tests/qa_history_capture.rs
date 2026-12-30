use super::*;

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen Metal capture of answered Q&A history (mixed async + blocking, compact + expanded, normal + short window); set QA_HISTORY_CAPTURE_OUT"]
fn capture_answered_question_history() {
    use minicode_launch::headless::Capture;
    use minicode_ui::{OrbFamily, OrbPalette, OrbPaletteMode, OrbStatusColors};

    let out = std::env::var_os("QA_HISTORY_CAPTURE_OUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("minicode-qahistory-captures"));
    std::fs::create_dir_all(&out).expect("capture folder");

    struct CaptureHost {
        size: Option<(f32, f32)>,
        view: Entity<SessionView>,
    }

    impl Render for CaptureHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = *minicode_ui::theme(cx);
            let inner = div()
                .flex()
                .bg(theme.bg)
                .when_some(self.size, |box_div, (width, height)| {
                    box_div
                        .w(px(width))
                        .h(px(height))
                        .overflow_hidden()
                        .border_1()
                        .border_color(theme.stroke_separator)
                })
                .when(self.size.is_none(), |box_div| box_div.size_full())
                .child(div().flex().flex_1().min_w_0().child(self.view.clone()));
            minicode_ui::orb::layer_root(div().size_full().bg(theme.bg).child(inner))
        }
    }

    let sample_snapshot = || -> Result<Step<SessionTopic>, CommandError> {
        let sticky_q1 = sticky_notice_envelope("q-csv", "raw sticky");
        let blocks = vec![
            json!({
                "id": "u0",
                "role": "user",
                "text": "Audit CSV export and configure the canary rollout for Chips and Daisy.",
                "startedAt": 1_000,
                "acceptedAt": 1_000
            }),
            json!({
                "id": "sys-qa-blocking",
                "role": "system",
                "text": "",
                "questionAnswer": {
                    "title": "Deployment target",
                    "answeredAt": 1_500,
                    "items": [{
                        "header": "Target",
                        "prompt": "Which cluster should receive the canary first?",
                        "selected": ["Staging", "Chips"],
                        "custom": "Soak for 15 minutes before promoting to Daisy",
                        "files": ["canary.yaml"]
                    }]
                }
            }),
            json!({
                "id": "a0",
                "role": "assistant",
                "text": "Configured the Staging + Chips canary rollout with a 15-minute soak window."
            }),
            json!({
                "id": "u-sticky-csv",
                "role": "user",
                "text": "raw sticky",
                "startedAt": 2_000,
                "acceptedAt": 2_000,
                "agentMessages": [sticky_q1]
            }),
            json!({
                "id": "a1",
                "role": "assistant",
                "text": "Kept CSV export enabled for enterprise accounts and queued the final telemetry check."
            }),
        ];
        history_snapshot(blocks, Vec::new(), Vec::new(), false)
    };

    let sample_notes = || -> Vec<SessionNote> {
        vec![
            note(
                "q-csv",
                "question",
                "answered",
                json!({
                    "text": "Keep CSV export in v2 for enterprise accounts?",
                    "response": "Yes, keep it behind the enterprise flag",
                    "resolvedBy": "user",
                    "resolvedAt": 2_000
                }),
            ),
            note(
                "d-queue",
                "question",
                "answered",
                json!({
                    "text": "Drop queued calls immediately on disconnect", "response":"Drop","choices":["Drop","Keep"],
                    "resolvedBy": "user",
                    "resolvedAt": 2_500
                }),
            ),
            note(
                "q-pending",
                "question",
                "open",
                json!({
                    "text": "Keep dynamic-seat telemetry on port 9410?",
                    "choices": ["Keep 9410", "Move to 9420"]
                }),
            ),
        ]
    };

    let render_case = |name: &str, box_size: Option<(f32, f32)>, expand_keys: &[&str]| {
        let runtime = minicode_connection::runtime().expect("capture runtime");
        let mut capture = Capture::new(minicode_ui::IconAssets);
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        let palette = OrbPalette::new(
            OrbPaletteMode::Full,
            OrbStatusColors::Special,
            minicode_ui::OrbColors::DEFAULT,
        );
        capture.app().update(|cx| {
            minicode_ui::field::bind_keys(cx);
            cx.set_reduce_motion(true);
            minicode_ui::screenshot::enter_capture_mode(cx);
            cx.set_global(minicode_ui::FieldColors::minicode(&theme));
            cx.set_global(theme);
            cx.set_global(minicode_ui::OrbStyle(OrbFamily::Matrix));
            cx.set_global(minicode_ui::OrbPaletteStyle(palette));
            cx.set_global(Preferences {
                tasks_placement: crate::settings::appearance::TASKS_FLOATING.to_owned(),
                orb_style: OrbFamily::Matrix.name().to_owned(),
                orb_palette: OrbPaletteMode::Full.name().to_owned(),
                orb_status_colors: OrbStatusColors::Special.name().to_owned(),
                ..Preferences::default()
            });
        });
        let machines = capture.app().new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        let view_slot: Rc<RefCell<Option<Entity<SessionView>>>> = Rc::new(RefCell::new(None));
        let keep = view_slot.clone();
        capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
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
            let view =
                cx.new(|cx| SessionView::new(key, "row-1".into(), composer, machine, clock, cx));
            *keep.borrow_mut() = Some(view.clone());
            CaptureHost {
                size: box_size,
                view,
            }
        });
        let view = view_slot.borrow_mut().take().expect("capture session view");
        capture.app().update(|cx| {
            view.update(cx, |view, cx| {
                view.step(sample_snapshot(), cx);
                view.pins
                    .update(cx, |pins, cx| pins.apply(sample_notes(), cx));
            });
        });
        capture.settle("initial feed");
        if !expand_keys.is_empty() {
            capture.app().update(|cx| {
                view.update(cx, |view, cx| {
                    for &key in expand_keys {
                        view.transcript.toggle_row(key, true);
                    }
                    cx.notify();
                });
            });
        }
        capture.settle(name);
        capture.save_png(&out.join(name));
    };

    render_case("qa-history-normal-compact.png", None, &[]);
    render_case(
        "qa-history-normal-expanded.png",
        None,
        &["qa:system:sys-qa-blocking", "qa:sticky:q-csv"],
    );
    render_case(
        "qa-history-short-window.png",
        Some((520., 440.)),
        &["qa:sticky:q-csv"],
    );
}
