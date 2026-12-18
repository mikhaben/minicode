use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::WindowAppearance;
use minicode_connection::minicode_protocol::sessions::{Block, HostSession, SessionStatus};
use minicode_launch::headless::Capture;
use minicode_launch::{Action, Launch, MockEndpoint};
use minicode_ui::locator::Find;

use crate::app::{MiniApp, register_fonts};
use crate::capture::launch_state;
use crate::mascot::MiniAssets;

fn requested(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is unset; use desktop/replay/run.mts"))
}

fn users(value: Option<HostSession>) -> usize {
    value.map_or(0, |value| {
        value
            .session
            .blocks
            .iter()
            .filter(|block| matches!(block.as_ref(), Block::User(_)))
            .count()
    })
}

fn pending(value: &HostSession) -> bool {
    !minicode_app_client::rules::requests::waiting_requests(value).is_empty()
}

#[test]
#[ignore = "real-daemon headless replay; desktop/replay/run.mts owns the daemon and deadline"]
fn runs_requested_actions() {
    let out = PathBuf::from(requested("MINICODE_REPLAY_OUT"));
    let text = std::fs::read_to_string(requested("MINICODE_REPLAY_ACTIONS")).expect("read actions");
    let actions = minicode_launch::parity::parse_actions(&text).unwrap_or_else(|error| {
        panic!("pre-launch actions: {error}; final artifacts unavailable: renderer not started")
    });
    if std::env::var_os("MINICODE_REPLAY_VALIDATE").is_some() {
        return;
    }
    let case = requested("MINICODE_REPLAY_CASE");
    let launch = Launch {
        data_root: PathBuf::from(requested("MINICODE_REPLAY_DATA_ROOT")),
        mock: Some(MockEndpoint {
            url: requested("MINICODE_REPLAY_URL"),
            ticket: requested("MINICODE_REPLAY_TICKET"),
        }),
        platform_state: None,
        screenshot: None,
        drive: None,
        launch_probe: None,
    };
    let (platform, theme) = launch_state(&launch).expect("normal isolated app startup");
    let runtime = minicode_connection::runtime().expect("connection runtime");
    let mut capture = Capture::new(MiniAssets);
    capture.app().update(|cx| {
        register_fonts(cx).expect("bundled fonts");
        minicode_ui::field::bind_keys(cx);
    });
    let app = Rc::new(RefCell::new(None));
    let opened = app.clone();
    capture.open(WindowAppearance::Dark, move |window, cx| {
        window.activate_window();
        let view = MiniApp::new_replay(
            launch,
            theme,
            platform,
            runtime,
            crate::app::notify_host::Effects::silent(),
            window,
            cx,
        );
        *opened.borrow_mut() = Some(cx.entity());
        view
    });
    let app = app.borrow().clone().expect("real MiniApp");
    let mut receipts = Vec::new();
    let mut escapes = 0;
    let mut step = 0;
    let turns: usize = requested("MINICODE_REPLAY_TURNS")
        .parse()
        .expect("scripted turn count");
    let result = (|| {
        for (index, action) in actions.into_iter().enumerate() {
            step = index + 1;
            let sends = matches!(&action, Action::Key(key) if key.key == "enter" && !key.modifiers.shift)
                || matches!(&action, Action::Click(Find::Label(label)) if label == "Send");
            let resolves = matches!(&action, Action::Click(Find::Label(label)) if label == "Allow" || label == "Deny" || label == "Stop");
            let stop = case == "approval-stop"
                && matches!(&action, Action::Key(key) if key.key == "escape");
            if stop {
                escapes += 1;
            }
            if sends {
                capture.until("home ready to send", |cx| {
                    app.read_with(cx, |app, cx| app.replay_ready(cx))
                })?;
            }
            let before = app.read_with(capture.app(), |app, cx| users(app.replay_session(cx)));
            if sends && before >= turns {
                return Err(minicode_launch::ReplayFailure {
                    state: case.clone(),
                    step,
                    message: format!(
                        "scenario has {turns} scripted turns; prompt {} requested; use a scenario with another turn",
                        before + 1
                    ),
                });
            }
            let description = format!("{action:?}");
            capture
                .replay(&format!("minibot/{case}"), vec![action])
                .map_err(|mut failure| {
                    failure.step = index + 1;
                    failure
                })?;
            if sends || resolves || (stop && escapes == 2) {
                capture.until("scripted home turn", |cx| {
                    app.read_with(cx, |app, cx| {
                        app.replay_session(cx).is_some_and(|value| {
                            (!sends || users(Some(value.clone())) > before)
                                && (value.status == SessionStatus::Idle
                                    || (sends && pending(&value)))
                        })
                    })
                })?;
                capture.save_png(&out.join(format!("step-{}.png", index + 1)));
            }
            receipts.push(
                serde_json::json!({ "step": index + 1, "action": description, "completed": true }),
            );
        }
        capture.until("home session loaded", |cx| {
            app.read_with(cx, |app, cx| app.replay_session(cx).is_some())
        })?;
        Ok::<_, minicode_launch::ReplayFailure>(())
    })();
    std::fs::write(
        out.join("driver-actions.json"),
        serde_json::to_vec_pretty(&receipts).expect("receipts JSON"),
    )
    .expect("write receipts");
    if let Err(mut failure) = result {
        failure.state = format!("minibot/{case}");
        if failure.step == 0 {
            failure.step = step;
        }
        capture.save_failure(&out);
        panic!("replay failed: {failure:?}");
    }
    capture.settle(&case);
    capture.save_png(&out.join("capture.png"));
    capture.save_locators(&out.join("locators.json"));
    let value = app.read_with(capture.app(), |app, cx| app.replay_session(cx));
    std::fs::write(
        out.join("session.json"),
        serde_json::to_vec_pretty(&value).expect("session JSON"),
    )
    .expect("write session receipt");
}
