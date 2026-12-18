#[cfg(target_os = "macos")]
#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

#[cfg(target_os = "macos")]
mod parity_capture {
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::Arc;

    use gpui::{AppContext, Context, Entity, IntoElement, Render, Window, WindowAppearance};
    use minicode_connection::link::ConnectInfo;
    use minicode_connection::machines::Machines;
    use minicode_launch::Screenshot;
    use minicode_launch::headless::Capture;
    use minicode_native::app::{MainWindow, client_options, main_shell};
    use minicode_native::machine::Machine;

    use super::support;

    struct Root(Entity<minicode_native::offline::Shell>);

    impl Render for Root {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0.clone()
        }
    }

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
        let parity = minicode_launch::parity_state(&state).expect("the state is in states.json");
        minicode_native::device::seed_parity_settings(data.path(), &parity.storage)
            .expect("the state's device settings are written");
        let actions = parity.actions;
        let mut capture = Capture::new(minicode_ui::IconAssets);
        capture
            .app()
            .update(|cx| minicode_native::settings::runtime::init(data.path(), cx));
        let staged = Rc::new(Cell::new(false));
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        let done = staged.clone();
        let screenshot = Screenshot {
            state: state.clone(),
            out: out.clone(),
            actions,
        };
        let data_root = data.path().to_owned();
        let handle = runtime.handle().clone();
        capture.open(WindowAppearance::Dark, move |window, cx| {
            let machines = cx.new(|_| Machines::new(handle, client_options()));
            let machine = Machine::local(machines, source, cx);
            let shell = cx.new(|cx| {
                main_shell(
                    MainWindow {
                        machine: Some(machine),
                        data_root,
                        screenshot: Some(screenshot),
                        drive: None,
                        glass: false,
                        global_hotkey: false,
                        notifications: minicode_native::notifications::host::Effects::silent(),
                    },
                    window,
                    cx,
                )
            });
            shell.read(cx).workspace.clone().update(cx, |workspace, _| {
                workspace.when_staged(move |_, _| done.set(true))
            });
            Root(shell)
        });
        capture.stage(&staged, &state);
        capture.settle(&state);
        capture.save_png(&out);
        eprintln!("parity capture: {state} written to {}", out.display());
    }
}
