#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

mod accessibility {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;

    use gpui::{AppContext, Context, Entity, IntoElement, Render, TestAppContext, Window};
    use minicode_connection::link::ConnectInfo;
    use minicode_connection::machines::Machines;
    use minicode_launch::Screenshot;
    use minicode_launch::accessibility::{Report, inventoried, known_gaps, report, stage};
    use minicode_native::app::{MainWindow, client_options, main_shell};
    use minicode_native::machine::Machine;

    use super::support;

    struct LocatedShell(Entity<minicode_native::offline::Shell>);

    impl Render for LocatedShell {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            minicode_ui::locator::begin_frame(cx);
            self.0.clone()
        }
    }

    fn staged(state: &str, cx: &mut TestAppContext) -> Option<Report> {
        cx.executor().allow_parking();
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let server = support::serve_state(state);
        let data = tempfile::tempdir().expect("an isolated data root");
        let parity =
            minicode_launch::parity_state(state).expect("an inventoried state is in states.json");
        minicode_native::device::seed_parity_settings(data.path(), &parity.storage)
            .expect("the state's device settings are written");
        cx.update(|cx| minicode_native::settings::runtime::init(data.path(), cx));
        let actions = parity.actions;
        let staged = Rc::new(Cell::new(false));
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let machines = cx.new(|_| Machines::new(runtime.handle().clone(), client_options()));
            let machine = Machine::local(machines, source, cx);
            let shell = cx.new(|cx| {
                main_shell(
                    MainWindow {
                        machine: Some(machine),
                        data_root: data.path().to_owned(),
                        screenshot: Some(Screenshot {
                            state: state.to_owned(),
                            out: data.path().join("never-written.png"),
                            actions,
                        }),
                        drive: None,
                        glass: false,
                        global_hotkey: false,
                        notifications: minicode_native::notifications::host::Effects::silent(),
                    },
                    window,
                    cx,
                )
            });
            let done = staged.clone();
            shell.read(cx).workspace.clone().update(cx, |workspace, _| {
                workspace.when_staged(move |_, _| done.set(true))
            });
            LocatedShell(shell)
        });
        stage(cx, &staged, state);
        Some(report(state, cx))
    }

    macro_rules! states {
        ($($test:ident => $id:literal),* $(,)?) => {
            $(
                mod $test {
                    use super::*;

                    #[gpui::test]
                    #[ignore = concat!("a11y gap: ", $id, ", see desktop/parity/a11y/known-gaps.json")]
                    fn matches_react(cx: &mut TestAppContext) {
                        if let Some(report) = staged($id, cx) {
                            let problems = report.problems();
                            assert!(problems.is_empty(), "{}", problems.join("\n"));
                        }
                    }

                    #[gpui::test]
                    fn misses_only_its_known_gaps(cx: &mut TestAppContext) {
                        if let Some(report) = staged($id, cx) {
                            let problems = report.unknown_gaps(&known_gaps($id));
                            assert!(problems.is_empty(), "{}", problems.join("\n"));
                        }
                    }
                }
            )*

            #[test]
            fn every_inventoried_minicode_state_has_a_test() {
                let mut listed = vec![$($id.to_owned()),*];
                listed.sort();
                assert_eq!(listed, inventoried("minicode"));
            }
        };
    }

    states! {
        connections_dialog_confirm_restart => "minicode-connections-dialog-confirm-restart",
        connections_dialog_pair_address => "minicode-connections-dialog-pair-address",
        demo => "minicode-demo",
        empty => "minicode-empty",
        notices_stack => "minicode-notices-stack",
        overlay_command_palette => "minicode-overlay-command-palette",
        overlay_model_picker => "minicode-overlay-model-picker",
        overlay_slash_commands => "minicode-overlay-slash-commands",
        quick_composer => "minicode-quick-composer",
        settings_appearance => "minicode-settings-appearance",
        settings_general => "minicode-settings-general",
    }
}
