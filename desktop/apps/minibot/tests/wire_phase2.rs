#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

mod wire {
    use std::cell::RefCell;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::rc::Rc;
    use std::sync::mpsc::Receiver;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
    use minibot_native::background::BackgroundStops;
    use minibot_native::onboarding::{Ensure, HomeOpen, HomeRow, Onboarding};
    use minibot_native::routines::Routines;
    use minicode_app_client::rules::session_sync::{Applied, apply_session_sync};
    use minicode_connection::link::{ConnectInfo, ConnectInfoSource, InfoError, InfoFuture};
    use minicode_connection::machines::{MachineId, Machines};
    use minicode_connection::minicode_client::{ClientOptions, Step};
    use minicode_connection::minicode_protocol::ClientKind;
    use minicode_connection::minicode_protocol::minibot::{
        MINIBOT_APP, MinibotProfile, MinibotProfileTopic,
    };
    use minicode_connection::minicode_protocol::sessions::{
        HostSession, SessionSendParams, SessionTopic, SessionTopicParams, SessionsSend,
    };
    use minicode_minibot_logic::rules::background_stops::CommandKind;
    use minicode_theme::MiniMode;

    use crate::support::process_group::ProcessGroup;

    const BUILD_WAIT: Duration = Duration::from_secs(900);
    const ANSWER_WAIT: Duration = Duration::from_secs(60);
    const STEP_WAIT: Duration = Duration::from_secs(60);
    const DISPOSE_WAIT: Duration = Duration::from_secs(30);
    const POLL: Duration = Duration::from_millis(20);
    const PREFIX: &str = "wire-daemon ";
    const MACHINE: &str = "Studio";
    const BACKGROUND_HELD: &str = "wire.minibot.background";

    fn frontend() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
    }

    struct Driver {
        process: ProcessGroup,
        lines: Receiver<String>,
        url: String,
    }

    impl Driver {
        fn start() -> Driver {
            let mut process = ProcessGroup::spawn(
                Command::new("node")
                    .args(["desktop/scripts/wire-daemon.mts", "--minibot-first-run"])
                    .current_dir(frontend())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit()),
            )
            .expect("start the isolated daemon driver")
            .with_settle(DISPOSE_WAIT);
            let lines = process.lines(PREFIX);
            let mut driver = Driver {
                process,
                lines,
                url: String::new(),
            };
            let ready = driver.line(BUILD_WAIT, "the isolated daemon built from backend/");
            eprintln!("C-NATIVE-WIRE minibot phase 2 daemon {ready}");
            driver.url = ready
                .split(' ')
                .find_map(|field| field.strip_prefix("url="))
                .unwrap_or_else(|| panic!("no url in {ready}"))
                .to_owned();
            driver
        }

        fn line(&mut self, wait: Duration, what: &str) -> String {
            self.process
                .line(&self.lines, wait)
                .unwrap_or_else(|problem| panic!("no {what}: the driver {problem}"))
        }

        fn ask(&mut self, request: &str) -> Result<String, String> {
            writeln!(self.process.lifeline(), "{request}").map_err(|error| error.to_string())?;
            let answer = self.line(ANSWER_WAIT, &format!("answer to {request}"));
            match answer.split_once(' ') {
                Some(("ok", value)) => Ok(value.to_owned()),
                _ => Err(format!("{request}: {answer}")),
            }
        }
    }

    #[derive(Clone)]
    struct Control(Arc<Mutex<Driver>>);

    impl Control {
        fn must(&self, request: &str) -> String {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .ask(request)
                .unwrap_or_else(|error| panic!("{error}"))
        }

        fn url(&self) -> String {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .url
                .clone()
        }
    }

    impl ConnectInfoSource for Control {
        fn connect_info(&self) -> InfoFuture {
            let control = self.clone();
            Box::pin(async move {
                let url = control.url();
                tokio::task::spawn_blocking(move || {
                    control
                        .0
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .ask("ticket")
                })
                .await
                .map_err(|error| InfoError::Unavailable(error.to_string()))?
                .map(|ticket| ConnectInfo { url, ticket })
                .map_err(InfoError::Unavailable)
            })
        }
    }

    fn options() -> ClientOptions {
        ClientOptions {
            device: None,
            version: None,
            stamp: None,
            id: "minibot-native-wire".into(),
            kind: ClientKind::Desktop,
            name: "Mini".into(),
            app: Some(MINIBOT_APP),
            grant: None,
            features: Vec::new(),
            observer: None,
        }
    }

    fn until<T>(
        cx: &mut TestAppContext,
        what: &str,
        mut found: impl FnMut(&mut TestAppContext) -> Option<T>,
    ) -> T {
        let started = Instant::now();
        loop {
            cx.run_until_parked();
            if let Some(value) = found(cx) {
                return value;
            }
            assert!(
                started.elapsed() < STEP_WAIT,
                "no {what} within {STEP_WAIT:?}"
            );
            std::thread::sleep(POLL);
        }
    }

    fn until_drawn(cx: &mut VisualTestContext, id: &'static str) {
        let started = Instant::now();
        loop {
            cx.run_until_parked();
            if cx.debug_bounds(id).is_some() {
                return;
            }
            assert!(
                started.elapsed() < STEP_WAIT,
                "{id} is not drawn within {STEP_WAIT:?}"
            );
            std::thread::sleep(POLL);
        }
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        cx.run_until_parked();
        let bounds = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    fn type_into(cx: &mut VisualTestContext, field: &'static str, text: &str) {
        click(cx, field);
        cx.simulate_input(text);
        cx.run_until_parked();
    }

    fn profile_feed(
        cx: &mut TestAppContext,
        machines: &Entity<Machines>,
        id: &MachineId,
    ) -> Rc<RefCell<Option<MinibotProfile>>> {
        let latest = Rc::new(RefCell::new(None));
        let mut subscription = cx
            .read(|cx| {
                machines
                    .read(cx)
                    .subscribe::<MinibotProfileTopic>(id, Default::default())
            })
            .expect("the profile topic");
        let shown = latest.clone();
        cx.spawn(async move |_| {
            while let Some(step) = subscription.next().await {
                if let Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) = step {
                    *shown.borrow_mut() = Some(data);
                }
            }
        })
        .detach();
        latest
    }

    fn session_feed(
        cx: &mut TestAppContext,
        machines: &Entity<Machines>,
        id: &MachineId,
        session_id: &str,
    ) -> Rc<RefCell<Option<HostSession>>> {
        let latest = Rc::new(RefCell::new(None));
        let params = SessionTopicParams {
            session_id: session_id.to_owned(),
            view: Default::default(),
            app: None,
            window: None,
        };
        let mut subscription = cx
            .read(|cx| machines.read(cx).subscribe::<SessionTopic>(id, params))
            .expect("the home session topic");
        let shown = latest.clone();
        cx.spawn(async move |_| {
            while let Some(step) = subscription.next().await {
                let sync = match step {
                    Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => data,
                    _ => continue,
                };
                let next = apply_session_sync(shown.borrow().as_ref(), sync);
                if let Applied::Next(session) = next {
                    *shown.borrow_mut() = Some(*session);
                }
            }
        })
        .detach();
        latest
    }

    fn theme(cx: &mut TestAppContext) {
        let tokens = minicode_theme::minibot_tokens(MiniMode::Night);
        cx.update(|cx| {
            minicode_ui::field::bind_keys(cx);
            cx.set_global(minicode_ui::FieldColors {
                placeholder: tokens.ink3,
                selection: tokens.accent,
                caret: tokens.ink,
            });
            cx.set_global(tokens);
        });
    }

    #[gpui::test]
    #[ignore = "C-NATIVE-WIRE: builds the pinned backend and runs it isolated; run with --run-ignored only"]
    fn a_first_run_onboards_saves_a_routine_and_stops_background_work(cx: &mut TestAppContext) {
        let driver = Control(Arc::new(Mutex::new(Driver::start())));
        cx.executor().allow_parking();
        theme(cx);
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let id = MachineId::local();
        let source: Arc<dyn ConnectInfoSource> = Arc::new(driver.clone());
        let machines = cx.new(|cx| {
            let mut machines = Machines::new(runtime.handle().clone(), options());
            machines.connect(id.clone(), source, cx);
            machines
        });
        until(cx, "the open machine", |cx| {
            cx.read(|cx| {
                matches!(
                    machines.read(cx).status(&id),
                    Some(minicode_connection::link::MachineStatus::Open { .. })
                )
                .then_some(())
            })
        });
        let profile = profile_feed(cx, &machines, &id);
        let first = until(cx, "the first-run profile", |_| profile.borrow().clone());
        assert!(!first.onboarded, "the daemon starts un-onboarded");
        assert!(first.home.is_none(), "the daemon starts without a home");

        let opened = cx
            .new(|cx| HomeOpen::connected(machines.clone(), id.clone(), MACHINE.into(), true, cx));
        let home = until(cx, "the ensured home", |cx| {
            cx.read(|cx| match opened.read(cx).ensure() {
                Ensure::Done(home) => Some(home),
                Ensure::Error(error) => panic!("the home ensure failed: {error}"),
                Ensure::Pending => None,
            })
        });
        until(cx, "the home on the profile", |_| {
            profile
                .borrow()
                .as_ref()
                .and_then(|profile| profile.home.clone())
                .filter(|known| known.session_id == home.session_id)
        });
        let session = session_feed(cx, &machines, &id, &home.session_id);
        let row = until(cx, "the home session", |_| {
            session.borrow().as_ref().map(HomeRow::of)
        });

        let (onboarding, window) = cx.add_window_view({
            let (machines, id, opened) = (machines.clone(), id.clone(), opened.clone());
            move |_, cx| Onboarding::connected(machines, id, opened, first, cx)
        });
        window.update(|_, cx| onboarding.update(cx, |view, _| view.set_row(Some(row))));
        click(window, "onboarding-next");
        click(window, "onboarding-next");
        until_drawn(window, "onboarding-done");
        click(window, "onboarding-done");
        until(window, "the onboarded profile", |_| {
            profile
                .borrow()
                .as_ref()
                .filter(|profile| profile.onboarded && profile.name == "Mini")
                .map(|_| ())
        });
        assert_eq!(
            window.update(|_, cx| onboarding.read(cx).error().map(str::to_owned)),
            None
        );

        let (routines, window) = cx.add_window_view({
            let (machines, id) = (machines.clone(), id.clone());
            move |_, cx| Routines::connected(machines, id, MACHINE.into(), cx)
        });
        until(window, "the routines list", |cx| {
            cx.read(|cx| routines.read(cx).shown().map(|_| ()))
        });
        until_drawn(window, "new-routine");
        click(window, "new-routine");
        until(window, "the routine editor", |cx| {
            cx.read(|cx| routines.read(cx).editing().map(|_| ()))
        });
        type_into(window, "routine-name-field", "Morning brief");
        type_into(
            window,
            "routine-prompt-field",
            "Summarize the overnight work.",
        );
        until_drawn(window, "create-routine");
        click(window, "create-routine");
        let saved = until(window, "the saved routine on the daemon", |_| {
            let answer = driver.must("routines");
            answer.contains("Morning brief").then_some(answer)
        });
        assert!(
            saved.contains("Summarize the overnight work."),
            "the daemon keeps the routine's prompt: {saved}"
        );

        let send = cx.read(|cx| {
            machines.read(cx).request::<SessionsSend>(
                &id,
                SessionSendParams {
                    session_id: home.session_id.clone(),
                    text: "Build the app".into(),
                    ..Default::default()
                },
                cx,
            )
        });
        let answer = Rc::new(RefCell::new(None));
        let landed = answer.clone();
        cx.spawn(async move |_| {
            *landed.borrow_mut() = Some(send.await.map(|_| ()).map_err(|error| error.to_string()));
        })
        .detach();
        let sent = until(cx, "the accepted send", |_| answer.borrow_mut().take());
        sent.unwrap_or_else(|error| panic!("the send failed: {error}"));
        driver.must(&format!("reached {BACKGROUND_HELD}"));
        let started = Instant::now();
        loop {
            cx.run_until_parked();
            let known = session.borrow().clone();
            if known
                .as_ref()
                .is_some_and(|home| !home.session.busy && !home.session.background_tasks.is_empty())
            {
                break;
            }
            assert!(
                started.elapsed() < STEP_WAIT,
                "no idle home with background work within {STEP_WAIT:?}: {:?}",
                known.map(|home| (
                    home.status,
                    home.session.busy,
                    home.session.background_tasks
                ))
            );
            std::thread::sleep(POLL);
        }

        let stops = cx.new(|cx| {
            BackgroundStops::connected(machines.clone(), id.clone(), home.session_id.clone(), cx)
        });
        until(cx, "the Stop all scope", |cx| {
            let known = session.borrow().clone();
            cx.update(|cx| {
                stops.update(cx, |stops, _| stops.session(known.as_ref()));
                let stops = stops.read(cx);
                (stops.state().ready && stops.waiting()).then_some(())
            })
        });
        cx.update(|cx| {
            stops.update(cx, |stops, cx| {
                stops.ask(cx);
                stops.confirm(cx);
            })
        });
        until(cx, "the background stop result", |cx| {
            cx.read(|cx| match stops.read(cx).state().command {
                Some(CommandKind::Accepted) => Some(()),
                Some(CommandKind::Refused) => panic!(
                    "the background stop was refused: {:?}",
                    stops.read(cx).refused()
                ),
                Some(CommandKind::Uncertain) => panic!("the background stop is uncertain"),
                _ => None,
            })
        });
        driver.must(&format!("release {BACKGROUND_HELD}"));
    }
}
