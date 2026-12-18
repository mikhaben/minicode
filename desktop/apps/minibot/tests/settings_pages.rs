#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::sync::Arc;

use futures::StreamExt;
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualContext, VisualTestContext};
use minibot_native::accounts::{AccountEvent, Accounts};
use minibot_native::machine_tools::{Connectors, Read, Skills};
use minibot_native::settings::permissions::Permissions;
use minibot_native::settings::session::SettingsSession;
use minibot_native::settings::{Page, Settings};
use minicode_connection::link::{
    ConnectInfoSource, ConnectRefusal, InfoError, InfoFuture, RefusalReason,
};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::AppId;
use minicode_connection::minicode_protocol::accounts::AccountProvider;
use minicode_connection::minicode_protocol::backend::BackendPermissionsGet;
use minicode_theme::MiniMode;

struct StoppedPrimary;

impl ConnectInfoSource for StoppedPrimary {
    fn connect_info(&self) -> InfoFuture {
        Box::pin(async {
            Err(InfoError::Refused(ConnectRefusal {
                reason: RefusalReason::Stopped,
                message: "Synthetic primary stopped".into(),
            }))
        })
    }
}

fn wait<T: 'static>(cx: &mut TestAppContext, entity: &Entity<T>, ready: impl Fn(&T) -> bool) {
    let mut changed = cx.notifications(entity);
    cx.foreground_executor().clone().block_test(async {
        loop {
            if entity.read_with(cx, |value, _| ready(value)) {
                return;
            }
            changed.next().await.expect("the page remains mounted");
        }
    });
}

struct Fixture {
    _runtime: tokio::runtime::Runtime,
    _server: support::MockServer,
    machines: Entity<Machines>,
    sent: Arc<support::flow::Sent>,
    changed: Arc<tokio::sync::Notify>,
}

impl Fixture {
    fn until_frames(
        &self,
        cx: &mut VisualTestContext,
        ready: impl Fn(&[String]) -> bool + Send + Sync + 'static,
    ) {
        let sent = self.sent.clone();
        let changed = self.changed.clone();
        let waiting = self._runtime.spawn(async move {
            tokio::time::timeout(support::flow::WAIT, async {
                loop {
                    let arrived = changed.notified();
                    if ready(&sent.frames.lock().expect("sent frames")) {
                        return;
                    }
                    arrived.await;
                }
            })
            .await
            .expect("the expected wire frames arrive");
        });
        cx.foreground_executor()
            .block_test(waiting)
            .expect("wire observation completes");
    }

    fn call<M: minicode_connection::minicode_protocol::Method>(
        &self,
        cx: &mut VisualTestContext,
        params: M::Params,
    ) -> M::Result {
        let task = self.machines.read_with(cx, |machines, cx| {
            machines.request::<M>(&MachineId("atlas".into()), params, cx)
        });
        cx.foreground_executor()
            .block_test(task)
            .expect("synthetic request")
    }

    fn new(cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Day)));
        let runtime = minicode_connection::runtime().expect("connection runtime");
        let server = support::serve_minibot("home");
        let (mut options, sent) = support::flow::observed(support::options());
        let changed = Arc::new(tokio::sync::Notify::new());
        let notify = changed.clone();
        let observed = options.observer.take().expect("fixture wire observer");
        options.observer = Some(Arc::new(move |event| {
            observed(event);
            notify.notify_waiters();
        }));
        let machines = cx.new(|_| {
            Machines::new(
                runtime.handle().clone(),
                minicode_connection::minicode_client::ClientOptions {
                    app: Some(AppId::new("minibot")),
                    ..options
                },
            )
        });
        machines.update(cx, |machines, cx| {
            machines.connect(MachineId::local(), Arc::new(StoppedPrimary), cx);
            machines.connect_url(MachineId("atlas".into()), &server.url, &server.ticket, cx);
        });
        Self {
            _runtime: runtime,
            _server: server,
            machines,
            sent,
            changed,
        }
    }

    fn session(
        &self,
        root: &std::path::Path,
        page: Page,
        cx: &mut gpui::Context<SettingsSession>,
    ) -> SettingsSession {
        SettingsSession::new(
            self.machines.clone(),
            MachineId("atlas".into()),
            "Atlas".into(),
            false,
            root,
            page,
            cx,
        )
    }
}

#[gpui::test]
fn connectors_read_and_refresh_the_selected_machines_home_not_the_primary(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let root = tempfile::tempdir().expect("isolated device");
    let (session, cx) =
        cx.add_window_view(|_, cx| fixture.session(root.path(), Page::Connectors, cx));
    let connectors = session.read_with(cx, |session, cx| {
        session.settings.read(cx).pages[&Page::Connectors]
            .clone()
            .downcast::<Connectors>()
            .expect("the live connectors page")
    });
    wait(cx, &connectors, |page| !matches!(page.read, Read::Loading));
    connectors.read_with(cx, |page, _| {
        let Read::Ready(servers) = &page.read else {
            panic!("the selected machine must answer, not the stopped primary");
        };
        assert!(!servers.servers.is_empty());
        assert_eq!(page.machine_name, "Atlas");
    });
    cx.run_until_parked();
    let refresh = cx
        .debug_bounds("refresh-connectors")
        .expect("rendered Refresh action");
    cx.simulate_click(refresh.center(), Modifiers::none());
    wait(cx, &connectors, |page| !page.refreshing);
    connectors.read_with(cx, |page, _| assert!(page.refresh_error.is_none()));
    let frames: Vec<serde_json::Value> = fixture
        .sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str(frame).ok())
        .filter(|frame: &serde_json::Value| frame["method"] == "mcp.refresh")
        .collect();
    assert_eq!(
        frames.len(),
        1,
        "the rendered Refresh action sends one request"
    );
    assert!(
        frames[0]["params"]["cwd"]
            .as_str()
            .expect("home cwd")
            .ends_with("/.minicode-host/minibot")
    );
}

#[gpui::test]
fn skills_keep_the_selected_machines_last_list_when_it_disconnects(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let root = tempfile::tempdir().expect("isolated device");
    let (session, cx) = cx.add_window_view(|_, cx| fixture.session(root.path(), Page::Skills, cx));
    let skills = session.read_with(cx, |session, cx| {
        session.settings.read(cx).pages[&Page::Skills]
            .clone()
            .downcast::<Skills>()
            .expect("the live skills page")
    });
    wait(cx, &skills, |page| !matches!(page.read, Read::Loading));
    let names = skills.read_with(cx, |page, _| {
        let Read::Ready(list) = &page.read else {
            panic!("the selected machine must answer, not the stopped primary");
        };
        assert_eq!(page.machine_name, "Atlas");
        list.skills
            .iter()
            .map(|skill| skill.name.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        names,
        ["review", "test"],
        "unscoped skills omit project-only skills"
    );
    fixture.machines.update(cx, |machines, cx| {
        machines.disconnect(&MachineId("atlas".into()), cx);
    });
    wait(cx, &skills, |page| !page.online);
    skills.read_with(cx, |page, _| {
        let list = match &page.read {
            Read::Ready(list)
            | Read::Failed {
                last: Some(list), ..
            } => list,
            _ => panic!("disconnecting must retain the last list"),
        };
        assert_eq!(
            list.skills
                .iter()
                .map(|skill| skill.name.clone())
                .collect::<Vec<_>>(),
            names
        );
    });
}

#[gpui::test]
fn permissions_report_the_selected_remote_machine_without_a_local_os_opener(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let root = tempfile::tempdir().expect("isolated device");
    let (session, cx) =
        cx.add_window_view(|_, cx| fixture.session(root.path(), Page::Permissions, cx));
    let permissions: Entity<Permissions> =
        session.read_with(cx, |session, _| session.permissions.clone());
    wait(cx, &permissions, |page| page.report.is_some());
    let request = fixture.machines.read_with(cx, |machines, cx| {
        machines.request::<BackendPermissionsGet>(
            &MachineId("atlas".into()),
            Default::default(),
            cx,
        )
    });
    let expected = cx
        .foreground_executor()
        .block_test(request)
        .expect("selected machine report");
    permissions.read_with(cx, |page, _| {
        assert_eq!(page.report.as_ref().expect("remote report"), &expected);
        assert_eq!(page.machine_name, "Atlas");
        assert!(!page.local);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("open-full-disk-access").is_none());
}

fn preview_boundary(cx: &mut TestAppContext, page: Page) {
    let root = tempfile::tempdir().expect("isolated device");
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Day)));
    let (settings, cx) = cx.add_window_view(|_, _| {
        let mut settings = Settings::new(root.path(), Page::Appearance);
        settings.machine = Some("atlas".into());
        settings.machine_name = "Atlas".into();
        settings
    });
    let locator = match page {
        Page::Memory => "settings-nav-Memory",
        Page::Approvals => "settings-nav-Approvals",
        _ => panic!("only preview pages use this fixture"),
    };
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(locator).is_none(),
        "preview-only page must stay out of live settings"
    );
    settings.update(cx, |settings, cx| {
        settings.synthetic = true;
        cx.notify();
    });
    cx.run_until_parked();
    let route = cx.debug_bounds(locator).expect("synthetic preview route");
    cx.simulate_click(route.center(), Modifiers::none());
    settings.read_with(cx, |settings, _| {
        assert_eq!(settings.page, page);
        assert_eq!(settings.machine.as_deref(), Some("atlas"));
    });
}

#[gpui::test]
fn memory_is_a_synthetic_only_preview_scoped_to_the_selected_machine(cx: &mut TestAppContext) {
    preview_boundary(cx, Page::Memory);
}

#[gpui::test]
fn approvals_are_a_synthetic_only_preview_scoped_to_the_selected_machine(cx: &mut TestAppContext) {
    preview_boundary(cx, Page::Approvals);
}

fn usage_reads(frames: &[String]) -> usize {
    frames
        .iter()
        .filter(|frame| frame.contains("\"method\":\"usage.get\""))
        .count()
}

const ACCOUNT_PROVIDERS: [AccountProvider; 4] = [
    AccountProvider::Claude,
    AccountProvider::Codex,
    AccountProvider::Opencode,
    AccountProvider::Antigravity,
];

fn accounts_loaded(accounts: &Accounts) -> bool {
    ACCOUNT_PROVIDERS.iter().all(|provider| {
        accounts
            .f
            .providers
            .iter()
            .any(|(actual, _)| actual == provider)
    })
}

#[gpui::test]
fn accounts_refresh_reads_the_selected_machines_usage_not_only_its_logins(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let root = tempfile::tempdir().expect("isolated device");
    let (session, cx) =
        cx.add_window_view(|_, cx| fixture.session(root.path(), Page::Accounts, cx));
    let accounts = session.read_with(cx, |session, _| session.accounts.clone());
    wait(cx, &accounts, accounts_loaded);
    let logins = accounts.read_with(cx, |accounts, _| {
        accounts
            .f
            .providers
            .iter()
            .map(|(_, snapshot)| snapshot.accounts.len())
            .sum::<usize>()
    });
    assert!(logins > 0);
    let expected = logins;
    fixture.sent.frames.lock().expect("sent frames").clear();
    accounts.update(cx, |accounts, cx| {
        accounts
            .session
            .update(cx, |session, cx| session.refresh(cx))
    });
    fixture.until_frames(cx, move |frames| usage_reads(frames) >= expected);
    let usage = usage_reads(&fixture.sent.frames.lock().expect("sent frames"));
    assert_eq!(
        usage, expected,
        "Refresh reads each login's usage on the selected machine"
    );
}

#[gpui::test]
fn a_refresh_refusal_is_shown_while_another_provider_is_still_reading(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let root = tempfile::tempdir().expect("isolated device");
    let (session, cx) =
        cx.add_window_view(|_, cx| fixture.session(root.path(), Page::Accounts, cx));
    let accounts = session.read_with(cx, |session, _| session.accounts.clone());
    wait(cx, &accounts, accounts_loaded);
    fixture.call::<support::mock_fault::MockFault>(cx, serde_json::json!({"action":"hold","method":"accounts.keepAlive","match":{"provider":"codex"}}));
    fixture.call::<support::mock_fault::MockFault>(cx, serde_json::json!({"action":"fail","method":"usage.get","error":support::mock_fault::wire_error("internal","Synthetic usage read refused")}));
    accounts.update(cx, |accounts, cx| {
        accounts
            .session
            .update(cx, |session, cx| session.refresh(cx))
    });
    let started = std::time::Instant::now();
    loop {
        cx.run_until_parked();
        if accounts.read_with(cx, |accounts, _| {
            accounts
                .error()
                .is_some_and(|message| message.contains("Synthetic usage read refused"))
        }) {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "a refused provider must report its error without waiting for a held provider"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    accounts.read_with(cx, |accounts, _| assert!(!accounts.f.flow.refreshing));
    fixture.call::<support::mock_fault::MockFault>(
        cx,
        serde_json::json!({"action":"release","method":"accounts.keepAlive"}),
    );
}

#[gpui::test]
fn skills_try_again_reopens_a_failed_topic_without_replacing_settings(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let root = tempfile::tempdir().expect("isolated device");
    let (_shell, cx) = cx.add_window_view(|_, _| Settings::new(root.path(), Page::Appearance));
    wait(cx, &fixture.machines, |machines| {
        matches!(
            machines.status(&MachineId("atlas".into())),
            Some(minicode_connection::link::MachineStatus::Open { .. })
        )
    });
    fixture.call::<support::mock_fault::MockFault>(cx, serde_json::json!({"action":"fail","topic":"skills","error": support::mock_fault::wire_error("internal","Synthetic skills read failed")}));
    let session = cx.replace_root_view(|_, cx| fixture.session(root.path(), Page::Skills, cx));
    let skills = session.read_with(cx, |session, cx| {
        session.settings.read(cx).pages[&Page::Skills]
            .clone()
            .downcast::<Skills>()
            .expect("Skills page")
    });
    wait(cx, &skills, |skills| {
        matches!(skills.read, Read::Failed { .. })
    });
    cx.run_until_parked();
    let retry = cx
        .debug_bounds("retry-skills")
        .expect("Try again after a failed skills read");
    cx.simulate_click(retry.center(), Modifiers::none());
    wait(cx, &skills, |skills| matches!(skills.read, Read::Ready(_)));
}

#[gpui::test]
fn connectors_try_again_reopens_a_failed_home_topic(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let root = tempfile::tempdir().expect("isolated device");
    let (_shell, cx) = cx.add_window_view(|_, _| Settings::new(root.path(), Page::Appearance));
    wait(cx, &fixture.machines, |machines| {
        matches!(
            machines.status(&MachineId("atlas".into())),
            Some(minicode_connection::link::MachineStatus::Open { .. })
        )
    });
    fixture.call::<support::mock_fault::MockFault>(cx, serde_json::json!({"action":"fail","topic":"mcp","error": support::mock_fault::wire_error("internal","Synthetic connector read failed")}));
    let session = cx.replace_root_view(|_, cx| fixture.session(root.path(), Page::Connectors, cx));
    let connectors = session.read_with(cx, |session, cx| {
        session.settings.read(cx).pages[&Page::Connectors]
            .clone()
            .downcast::<Connectors>()
            .expect("Connectors page")
    });
    wait(cx, &connectors, |page| {
        matches!(page.read, Read::Failed { .. })
    });
    cx.run_until_parked();
    let retry = cx
        .debug_bounds("retry-connectors")
        .expect("Try again after a failed connector read");
    cx.simulate_click(retry.center(), Modifiers::none());
    wait(cx, &connectors, |page| matches!(page.read, Read::Ready(_)));
}

#[gpui::test]
fn canceled_account_topics_cannot_fill_the_next_machine_and_teardown_unsubscribes(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let root = tempfile::tempdir().expect("isolated device");
    let (_shell, cx) = cx.add_window_view(|_, _| Settings::new(root.path(), Page::Appearance));
    wait(cx, &fixture.machines, |machines| {
        matches!(
            machines.status(&MachineId("atlas".into())),
            Some(minicode_connection::link::MachineStatus::Open { .. })
        )
    });
    fixture.machines.update(cx, |machines, cx| {
        machines.connect_url(
            MachineId("boreal".into()),
            &fixture._server.url,
            format!("{}-boreal", fixture._server.ticket),
            cx,
        )
    });
    wait(cx, &fixture.machines, |machines| {
        matches!(
            machines.status(&MachineId("boreal".into())),
            Some(minicode_connection::link::MachineStatus::Open { .. })
        )
    });
    let added = fixture.machines.read_with(cx, |machines, cx| {
        machines.request::<minicode_connection::minicode_protocol::accounts::AccountsAddToken>(
            &MachineId("boreal".into()),
            minicode_connection::minicode_protocol::accounts::AccountsAddTokenParams {
                provider:
                    minicode_connection::minicode_protocol::accounts::AccountProvider::Opencode,
                token: "synthetic-boreal-only-key".into(),
            },
            cx,
        )
    });
    let boreal_only = cx
        .foreground_executor()
        .block_test(added)
        .expect("synthetic Boreal-only account")
        .id;
    let session = cx.new(|cx| fixture.session(root.path(), Page::Accounts, cx));
    let original = session.read_with(cx, |session, _| session.accounts.clone());
    wait(cx, &original, accounts_loaded);
    let expected = original.read_with(cx, |accounts, _| {
        accounts
            .f
            .providers
            .iter()
            .flat_map(|(_, snapshot)| snapshot.accounts.iter().map(|account| account.id.clone()))
            .collect::<std::collections::BTreeSet<_>>()
    });
    assert!(
        !expected.contains(&boreal_only),
        "the two machines have distinguishable account snapshots"
    );
    session.update(cx, |session, cx| {
        session.set_machines(
            vec![
                (MachineId("atlas".into()), "Atlas".into()),
                (MachineId("boreal".into()), "Boreal".into()),
            ],
            cx,
        )
    });
    fixture.call::<support::mock_fault::MockFault>(
        cx,
        serde_json::json!({"action":"hold","topic":"accounts"}),
    );
    let before = fixture
        .sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
        .filter(|frame| frame["t"] == "sub" && frame["topic"] == "accounts")
        .count();
    original.update(cx, |_, cx| {
        cx.emit(AccountEvent::Machine(MachineId("boreal".into())))
    });
    cx.run_until_parked();
    fixture.until_frames(cx, move |frames| {
        frames
            .iter()
            .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
            .filter(|frame| frame["t"] == "sub" && frame["topic"] == "accounts")
            .count()
            == before + ACCOUNT_PROVIDERS.len()
    });
    let canceled = session.read_with(cx, |session, _| session.accounts.downgrade());
    let subscriptions_start = fixture.sent.frames.lock().expect("sent frames").len();
    canceled
        .upgrade()
        .expect("the Boreal page")
        .update(cx, |_, cx| {
            cx.emit(AccountEvent::Machine(MachineId("atlas".into())))
        });
    cx.run_until_parked();
    let current = session.read_with(cx, |session, _| session.accounts.clone());
    fixture.call::<support::mock_fault::MockFault>(
        cx,
        serde_json::json!({"action":"release","topic":"accounts"}),
    );
    wait(cx, &current, accounts_loaded);
    current.read_with(cx, |accounts, _| {
        assert_eq!(accounts.machine.0, "atlas");
        let actual = accounts
            .f
            .providers
            .iter()
            .flat_map(|(_, snapshot)| snapshot.accounts.iter().map(|account| account.id.clone()))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(actual, expected);
    });
    cx.update(|_, _| {
        assert!(
            canceled.upgrade().is_none(),
            "the replaced account page is released, so its topics cannot publish into it"
        )
    });
    let current_topics: Vec<u64> = fixture.sent.frames.lock().expect("sent frames")
        [subscriptions_start..]
        .iter()
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
        .filter(|frame| frame["t"] == "sub" && frame["topic"] == "accounts")
        .map(|frame| frame["id"].as_u64().expect("subscription id"))
        .collect();
    assert_eq!(
        current_topics.len(),
        ACCOUNT_PROVIDERS.len(),
        "one account topic for each provider; scoped frames: {:?}",
        &fixture.sent.frames.lock().expect("sent frames")[subscriptions_start..]
    );
    fixture.sent.frames.lock().expect("sent frames").clear();
    let released = session.downgrade();
    drop((current, original));
    drop(session);
    cx.update(|_, _| {});
    cx.run_until_parked();
    cx.update(|_, _| {
        assert!(
            released.upgrade().is_none(),
            "Settings entity is released: {:?}",
            released.upgrade().map(|entity| entity.entity_id())
        )
    });
    let expected_closes = current_topics.clone();
    fixture.until_frames(cx, move |frames| {
        let closed: std::collections::HashSet<u64> = frames
            .iter()
            .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
            .filter(|frame| frame["t"] == "unsub")
            .filter_map(|frame| frame["id"].as_u64())
            .collect();
        expected_closes.iter().all(|id| closed.contains(id))
    });
    fixture.call::<BackendPermissionsGet>(cx, Default::default());
    let frames = fixture.sent.frames.lock().expect("sent frames");
    for id in current_topics {
        assert!(
            frames
                .iter()
                .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
                .any(|frame| frame["t"] == "unsub" && frame["id"] == id),
            "dropping Settings closes account topic {id}: {frames:?}"
        );
    }
}
