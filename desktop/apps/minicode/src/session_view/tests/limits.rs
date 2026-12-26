use super::*;

fn limited(resets_at: i64, resume_at_reset: bool) -> Result<Step<SessionTopic>, CommandError> {
    limited_by(json!({ "resetsAt": resets_at, "resumeAtReset": resume_at_reset }))
}

fn limited_by(usage_limit: serde_json::Value) -> Result<Step<SessionTopic>, CommandError> {
    limited_after(
        json!([{ "id": "u", "role": "user", "text": "Go" }]),
        usage_limit,
    )
}

fn limited_after(
    blocks: serde_json::Value,
    usage_limit: serde_json::Value,
) -> Result<Step<SessionTopic>, CommandError> {
    Ok(Step::Snapshot {
        data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
            "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
            "createdAt": 0, "updatedAt": 0,
            "session": {
                "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas",
                "blocks": blocks,
                "usageLimit": usage_limit
            }
        }}))
        .expect("a limited session"),
        cursor: "c1".into(),
    })
}

fn error(opened: &mut Opened) -> Option<String> {
    opened
        .view
        .read_with(opened.cx, |view, _| view.error().map(str::to_owned))
}

#[gpui::test]
fn a_limit_still_waiting_offers_resume_at_reset_and_its_choice_reaches_the_machine(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(limited(i64::MAX / 2, false), cx);
    });
    assert!(opened.cx.debug_bounds("usage-limit-resume").is_none());
    click(opened.cx, "usage-limit-resume-at-reset");
    assert!(
        error(&mut opened)
            .is_some_and(|error| error.starts_with("Updating the usage limit failed")),
        "the toggle asked the machine, which this test leaves unconnected"
    );
}

#[gpui::test]
fn a_limit_the_account_blocked_offers_its_action_instead_of_any_resume(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            limited_by(json!({ "resetsAt": i64::MAX / 2, "resumeAtReset": true,
                "accountBlock": "creditsExhausted" })),
            cx,
        );
    });
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    assert!(opened.cx.debug_bounds("usage-limit").is_some());
    for resume in ["usage-limit-resume", "usage-limit-resume-at-reset"] {
        assert!(
            opened.cx.debug_bounds(resume).is_none(),
            "a blocked account offers no {resume}"
        );
    }
    assert!(
        opened
            .cx
            .debug_bounds("usage-limit-account-action")
            .is_some(),
        "Claude out of credits offers billing"
    );
}

#[gpui::test]
fn a_limit_that_has_reset_offers_resume_which_sends_continue(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(limited(1, true), cx);
    });
    assert!(
        opened
            .cx
            .debug_bounds("usage-limit-resume-at-reset")
            .is_none()
    );
    opened.cx.run_until_parked();
    let inline_before = error(&mut opened);
    click(opened.cx, "usage-limit-resume");
    assert_eq!(error(&mut opened), inline_before);
    let events = opened.events.borrow();
    let notices: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::SendNotice(notice) => Some(notice),
            _ => None,
        })
        .collect();
    let [notice] = notices.as_slice() else {
        panic!("one workspace send refusal, got {notices:?}");
    };
    assert_eq!(notice.key, "send-refused-row-1");
    assert_eq!(notice.reason, "The machine is no longer available.");
    assert!(notice.details.contains("atlas"));
    let returned = opened
        .view
        .read_with(opened.cx, |view, cx| view.draft(cx).map(|draft| draft.text));
    assert_eq!(returned.as_deref(), Some(CONTINUE_PROMPT));
}

fn recovered_antigravity() -> Result<Step<SessionTopic>, CommandError> {
    snapshot_for(
        "antigravity",
        json!([
            { "id":"u0", "role":"user", "text":"Update the tests", "turn":{
              "runId":"r0","state":"settled","dispatchedAt":1} },
            { "id":"a0", "role":"assistant", "text":"Updated the tests." },
            { "id":"cp","role":"system","notice":"error",
              "text":"Checkpoint: Makefile, tests/test_app.rs, tests/test_settings.rs edited without its gate, so it can't be undone" },
            { "id":"u1", "role":"user", "text":"Run the checks", "turn":{
              "runId":"r1","state":"settled","dispatchedAt":2,
              "quota":{"reason":"usageLimit","resetsAt":unix_ms() + 3_600_000}} },
            { "id":"a1","role":"assistant","text":"Waiting for the tests to finish." }
        ]),
    )
}

#[gpui::test]
fn antigravity_continues_from_the_feed_without_a_composer_banner(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(recovered_antigravity(), cx));
    click(opened.cx, "checkpoint-toggle-cp");
    assert!(opened.cx.debug_bounds("checkpoint-cp-detail").is_some());
    assert!(opened.cx.debug_bounds("usage-limit").is_none());
    click(opened.cx, "continue-agent:u1");
    let returned = opened
        .view
        .read_with(opened.cx, |view, cx| view.draft(cx).map(|draft| draft.text));
    assert_eq!(returned.as_deref(), Some(CONTINUE_PROMPT));
}

#[gpui::test]
fn the_notice_joins_the_composer_above_its_flat_edge(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(limited(1, true), cx);
    });
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    let pill = opened
        .cx
        .debug_bounds("composer-pill")
        .expect("composer pill");
    opened.cx.update(|window, cx| {
        let theme = minicode_ui::theme(cx);
        let scale = window.scale_factor();
        let quads = window.painted_quads();
        let composer = quads.iter().find(|quad| {
            quad.background == gpui::solid_background(theme.surface_raise)
                && (quad.bounds.origin.x.0 / scale - f32::from(pill.left())).abs() < 1.
                && (quad.bounds.origin.y.0 / scale - f32::from(pill.top())).abs() < 1.
        }).expect("painted composer");
        let banner = quads.iter().find(|quad| {
            quad.background == gpui::solid_background(theme.needs_tint)
        }).expect("painted usage notice");
        let left = banner.bounds.origin.x.0 / scale;
        let right = (banner.bounds.origin.x.0 + banner.bounds.size.width.0) / scale;
        let radius = composer.corner_radii.top_left.0 / scale;
        assert!(left >= f32::from(pill.left()) + radius,
            "notice left {left} extends into the composer's curved corner: {pill:?}, radius {radius}");
        assert!(right <= f32::from(pill.right()) - radius,
            "notice right {right} extends into the composer's curved corner: {pill:?}, radius {radius}");
    });
}

#[cfg(target_os = "macos")]
struct LimitCapturePage(Entity<SessionView>);

#[cfg(target_os = "macos")]
impl Render for LimitCapturePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(minicode_ui::theme(cx).bg)
            .flex()
            .child(self.0.clone())
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen usage notice join; USAGE_LIMIT_CAPTURE_OUT saves the frames"]
fn capture_usage_limit_corners() {
    let out = std::path::PathBuf::from(
        std::env::var_os("USAGE_LIMIT_CAPTURE_OUT").expect("capture output"),
    );
    std::fs::create_dir_all(&out).expect("capture directory");
    let data = tempfile::tempdir().expect("isolated preferences");
    let runtime = minicode_connection::runtime().expect("runtime");
    let handle = runtime.handle().clone();
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(data.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let opened = Rc::new(std::cell::RefCell::new(None));
    let staged = opened.clone();
    capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(handle, crate::app::client_options())
        });
        let machine = Machine {
            machines,
            id: minicode_connection::machines::MachineId("atlas".into()),
        };
        let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
        let key = DraftKey {
            environment_id: "atlas".into(),
            session_id: "s-1".into(),
        };
        let view = cx.new(|cx| {
            SessionView::new(
                key,
                "row-1".into(),
                composer,
                machine,
                Rc::new(Clock::system()),
                cx,
            )
        });
        *staged.borrow_mut() = Some(view.clone());
        LimitCapturePage(view)
    });
    let view = opened.borrow().clone().expect("session view");
    for (name, resets_at) in [("reset", 1), ("waiting", unix_ms() + 50 * 60 * 1000)] {
        let turn = |id: &str, account: &str, resets_at: i64| {
            json!([
                { "id": id, "role": "user", "text": "Go on", "turn": {
                    "runId": id, "state": "settled", "dispatchedAt": 1,
                    "quota": { "reason": "usageLimit", "accountId": account,
                               "window": "session", "resetsAt": resets_at } } },
                { "id": format!("{id}-said"), "role": "assistant",
                  "text": "You've hit your 5-hour limit · resets 3am (Europe/Sofia)" }
            ])
        };
        let mut blocks = turn("u1", "a-1", unix_ms() - 2 * 60 * 60 * 1000);
        let latest = turn("u2", "a-2", resets_at);
        blocks
            .as_array_mut()
            .expect("blocks")
            .extend(latest.as_array().expect("blocks").clone());
        view.update(capture.app(), |view, cx| {
            let limit = json!({ "resetsAt": resets_at, "resumeAtReset": true });
            view.step(limited_after(blocks, limit), cx);
            view.transcript
                .set_limit_accounts(crate::transcript::LimitAccounts {
                    names: [("a-1", "Blade 1"), ("a-2", "Blade 2")]
                        .map(|(id, name)| (id.to_owned(), name.to_owned()))
                        .into(),
                    signed_in: Default::default(),
                });
            cx.notify();
        });
        capture.settle("usage limit notice above composer");
        capture.save_png(&out.join(format!("usage-limit-{name}.png")));
    }
    view.update(capture.app(), |view, cx| {
        view.step(recovered_antigravity(), cx)
    });
    for (name, open) in [("folded", false), ("open", true)] {
        view.update(capture.app(), |view, cx| {
            view.transcript.toggle_phase("checkpoint-cp", open);
            view.transcript
                .toggle_phase("feed-limit-card-agent:u1-past", open);
            view.transcript.feed().state().scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            });
            cx.notify();
        });
        capture.settle("Antigravity checkpoint and quota");
        capture.save_png(&out.join(format!("antigravity-{name}.png")));
    }
}
