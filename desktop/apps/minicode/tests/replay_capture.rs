#[cfg(target_os = "macos")]
mod replay_capture {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::Arc;

    use gpui::{AppContext, Context, Entity, IntoElement, Render, Window, WindowAppearance};
    use minicode_connection::link::ConnectInfo;
    use minicode_connection::machines::{MachineId, Machines};
    use minicode_launch::headless::Capture;
    use minicode_native::app::{MainWindow, client_options, main_shell};
    use minicode_native::machine::Machine;

    struct Root(Entity<minicode_native::offline::Shell>);

    impl Render for Root {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0.clone()
        }
    }

    fn requested(name: &str) -> String {
        std::env::var(name)
            .unwrap_or_else(|_| panic!("{name} is unset; use desktop/replay/run.mts"))
    }

    #[test]
    #[ignore = "real-daemon headless replay; desktop/replay/run.mts owns the daemon and deadline"]
    fn runs_requested_actions() {
        let out = PathBuf::from(requested("MINICODE_REPLAY_OUT"));
        let text = std::fs::read_to_string(requested("MINICODE_REPLAY_ACTIONS"))
            .expect("read the action file");
        let actions = minicode_launch::parity::parse_actions(&text).unwrap_or_else(|error| {
            panic!("pre-launch actions: {error}; final artifacts unavailable: renderer not started")
        });
        if std::env::var_os("MINICODE_REPLAY_VALIDATE").is_some() {
            return;
        }
        let case = std::env::var("MINICODE_REPLAY_CASE").unwrap_or_else(|_| "chat".into());
        let data_root = PathBuf::from(requested("MINICODE_REPLAY_DATA_ROOT"));
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let source = Arc::new(ConnectInfo {
            url: requested("MINICODE_REPLAY_URL"),
            ticket: requested("MINICODE_REPLAY_TICKET"),
        });
        let mut capture = Capture::new(minicode_ui::IconAssets);
        capture
            .app()
            .update(|cx| minicode_native::settings::runtime::init(&data_root, cx));
        if let Ok(text) = std::env::var("MINICODE_REPLAY_CLIPBOARD") {
            capture
                .app()
                .update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)));
        }
        let handle = runtime.handle().clone();
        let workspace = Rc::new(RefCell::new(None));
        let opened = workspace.clone();
        capture.open(WindowAppearance::Dark, move |window, cx| {
            window.activate_window();
            let machines = cx.new(|_| Machines::new(handle, client_options()));
            machines.update(cx, |machines, cx| {
                machines.connect_local_fixture(source, cx)
            });
            let machine = Machine {
                machines,
                id: MachineId::local(),
            };
            let shell = cx.new(|cx| {
                main_shell(
                    MainWindow {
                        machine: Some(machine),
                        data_root,
                        screenshot: None,
                        drive: None,
                        glass: false,
                        global_hotkey: false,
                        notifications: minicode_native::notifications::host::Effects::silent(),
                    },
                    window,
                    cx,
                )
            });
            *opened.borrow_mut() = Some(shell.read(cx).workspace.clone());
            Root(shell)
        });
        let workspace = workspace.borrow().clone().expect("the real workspace");
        let mut sent = 0;
        let mut receipts = Vec::new();
        let mut escapes = 0;
        let turns: usize = std::env::var("MINICODE_REPLAY_TURNS")
            .unwrap_or_else(|_| "2".into())
            .parse()
            .expect("scripted turn count");
        let mut step = 0;
        let result = (|| {
            for (index, action) in actions.into_iter().enumerate() {
                step = index + 1;
                let sends = matches!(&action, minicode_launch::Action::Key(key) if key.key == "enter" && !key.modifiers.shift)
                    || matches!(&action, minicode_launch::Action::Click(minicode_ui::locator::Find::Label(label)) if label == "Send");
                let resolves = matches!(&action, minicode_launch::Action::Click(minicode_ui::locator::Find::Label(label)) if label == "Allow" || label == "Deny" || label == "Stop");
                let stop = case == "approval-stop"
                    && matches!(&action, minicode_launch::Action::Key(key) if key.key == "escape");
                if stop {
                    escapes += 1;
                }
                let archives = matches!(&action, minicode_launch::Action::Key(key) if key.key == "a" && key.modifiers.platform && key.modifiers.shift);
                let includes_archived = matches!(&action, minicode_launch::Action::Click(minicode_ui::locator::Find::Label(label)) if label == "Archived");
                let before = workspace
                    .read_with(capture.app(), |workspace, cx| workspace.replay_session(cx));
                let count =
                    |value: &minicode_connection::minicode_protocol::sessions::HostSession| {
                        value
                            .session
                            .blocks
                            .iter()
                            .filter(|block| {
                                matches!(
                                    block.as_ref(),
                                    minicode_connection::minicode_protocol::sessions::Block::User(
                                        _
                                    )
                                )
                            })
                            .count()
                    };
                let before_users = before.as_ref().map_or(0, count);
                if sends && before_users >= turns {
                    return Err(minicode_launch::ReplayFailure {
                        state: case.clone(),
                        step,
                        message: format!(
                            "scenario has {turns} scripted turns; prompt {} requested; use a scenario with another turn",
                            before_users + 1
                        ),
                    });
                }
                let description = format!("{action:?}");
                if sends {
                    capture.until("catalog and selection ready", |cx| {
                        workspace.read_with(cx, |workspace, cx| workspace.replay_can_send(cx))
                    })?;
                }
                capture
                    .replay(&format!("minicode/{case}"), vec![action])
                    .map_err(|mut failure| {
                        failure.step = index + 1;
                        failure
                    })?;
                if sends || resolves || (stop && escapes == 2) {
                    sent += 1;
                    capture.until("the sent turn completes", |cx| {
                        workspace.read_with(cx, |workspace, cx| workspace.replay_session(cx).is_some_and(|value| {
                            (!sends || count(&value) > before_users) && (value.status == minicode_connection::minicode_protocol::sessions::SessionStatus::Idle
                                || (sends && !minicode_app_client::rules::requests::waiting_requests(&value).is_empty()))
                        }))
                    })?;
                    capture.save_png(&out.join(format!("turn-{sent}.png")));
                }
                if archives {
                    let id = before
                        .as_ref()
                        .expect("archive has an open session")
                        .session
                        .id
                        .clone();
                    capture.until("archived row leaves active results", |cx| {
                        workspace.read_with(cx, |workspace, _| {
                            workspace
                                .sessions()
                                .rows()
                                .any(|row| row.id == id && row.archived)
                                && !workspace.drive_rows().iter().any(|row| row.id == id)
                        })
                    })?;
                }
                if includes_archived {
                    capture.until("archived row is drawn again", |cx| {
                        workspace.read_with(cx, |workspace, _| {
                            workspace.drive_rows().iter().any(|row| row.archived)
                        })
                    })?;
                }
                let (rows, all) = workspace.read_with(capture.app(), |workspace, _| {
                    (
                        workspace.drive_rows(),
                        workspace.sessions().rows().cloned().collect::<Vec<_>>(),
                    )
                });
                receipts.push(serde_json::json!({ "step": index + 1, "action": description, "completed": true, "rows": rows, "allRows": all }));
                if matches!(case.as_str(), "sessions" | "plugin-contributions") {
                    capture.save_png(&out.join(format!("step-{}.png", index + 1)));
                }
                if case == "plugin-contributions" {
                    capture.save_locators(&out.join(format!("step-{}-locators.json", index + 1)));
                }
            }
            capture.until("restored session loaded", |cx| {
                workspace.read_with(cx, |workspace, cx| {
                    if case == "sessions" {
                        workspace.replay_list_ready()
                    } else {
                        workspace.replay_session(cx).is_some()
                    }
                })
            })?;
            Ok::<_, minicode_launch::ReplayFailure>(())
        })();
        std::fs::write(
            out.join("driver-actions.json"),
            serde_json::to_vec_pretty(&receipts).expect("action JSON"),
        )
        .expect("write action receipts");
        if let Err(mut failure) = result {
            failure.state = format!("minicode/{case}");
            if failure.step == 0 {
                failure.step = step;
            }
            capture.save_failure(&out);
            panic!("replay failed: {failure:?}");
        }
        capture
            .app()
            .update(minicode_ui::screenshot::enter_capture_mode);
        capture.settle(&case);
        capture.save_png(&out.join("capture.png"));
        capture.save_locators(&out.join("locators.json"));
        let session =
            workspace.read_with(capture.app(), |workspace, cx| workspace.replay_session(cx));
        std::fs::write(
            out.join("session.json"),
            serde_json::to_vec_pretty(&session).expect("session JSON"),
        )
        .expect("write UI session evidence");
        let rows = workspace.read_with(capture.app(), |workspace, _| workspace.drive_rows());
        std::fs::write(
            out.join("rows.json"),
            serde_json::to_vec_pretty(&rows).expect("row JSON"),
        )
        .expect("write drawn rows");
    }
}
