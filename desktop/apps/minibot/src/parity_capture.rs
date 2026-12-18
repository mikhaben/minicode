use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::WindowAppearance;
use minicode_launch::headless::Capture;
use minicode_launch::{Launch, MockEndpoint, Screenshot};

use crate::app::{MiniApp, register_fonts};
use crate::capture::launch_state;
use crate::mascot::MiniAssets;
use crate::support;

fn requested(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| {
        panic!("{name} is unset; desktop/parity/style.mjs sets it for each state")
    })
}

#[test]
#[ignore = "off-screen style capture of one parity state; desktop/parity/style.mjs runs it"]
fn captures_the_requested_state() {
    let state = requested("MINICODE_PARITY_STATE");
    let out = PathBuf::from(requested("MINICODE_PARITY_OUT"));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve_state(&state);
    let data = tempfile::tempdir().expect("an isolated data root");
    let actions = minicode_launch::parity_state(&state)
        .expect("the state is in states.json")
        .actions;
    let launch = Launch {
        data_root: data.path().to_owned(),
        mock: Some(MockEndpoint {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        }),
        platform_state: None,
        screenshot: Some(Screenshot {
            state: state.clone(),
            out: out.clone(),
            actions,
        }),
        drive: None,
        launch_probe: None,
    };
    let (platform, theme) = launch_state(&launch).expect("the state stages as --screenshot does");
    let mut capture = Capture::new(MiniAssets);
    capture.app().update(|cx| {
        register_fonts(cx).expect("the bundled fonts");
        minicode_ui::field::bind_keys(cx);
    });
    let staged = Rc::new(Cell::new(false));
    let done = staged.clone();
    capture.open(WindowAppearance::Dark, move |window, cx| {
        let mut app = MiniApp::new(
            launch,
            None,
            theme,
            platform,
            runtime,
            crate::app::notify_host::Effects::silent(),
            window,
            cx,
        );
        app.when_staged(move |_, _| done.set(true));
        app
    });
    capture.stage(&staged, &state);
    capture.settle(&state);
    capture.save_png(&out);
    eprintln!("parity capture: {state} written to {}", out.display());
}
