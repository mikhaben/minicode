mod support;

use std::sync::Arc;

use futures::StreamExt;
use gpui::{App, AppContext, Entity, TestAppContext};
use minicode_app_client::accounts::Op;
use minicode_connection::accounts::{AccountsSession, MemoryLedger, Scope, Wording};
use minicode_connection::link::MachineStatus;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::accounts::{
    AccountProvider, AccountRotationSetParams, UsageSource,
};
use serde_json::json;
use support::flow::{Sent, observed, until_frames};
use support::mock_fault::{FaultControl, wire_error};
use support::{MockServer, options, serve};

const WORDING: Wording = Wording {
    incomplete_secret: "Enter a complete token",
    no_destination: "Choose an available destination.",
    offline: "This machine is offline. Reconnect before changing accounts.",
};

struct Mounted {
    machines: Entity<Machines>,
    session: Entity<AccountsSession>,
    sent: Arc<Sent>,
    server: MockServer,
    runtime: tokio::runtime::Runtime,
}

fn mount(cx: &mut TestAppContext, scope: Scope) -> Option<Mounted> {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let (options, sent) = observed(options());
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
    machines.update(cx, |machines, cx| {
        machines.connect_url(
            MachineId::local(),
            server.url.clone(),
            server.ticket.clone(),
            cx,
        )
    });
    until(cx, &machines, "the machine opens", |machines| {
        matches!(
            machines.status(&MachineId::local()),
            Some(MachineStatus::Open { .. })
        )
    });
    let session = open_session(cx, &machines, scope);
    Some(Mounted {
        machines,
        session,
        sent,
        server,
        runtime,
    })
}

fn open_session(
    cx: &mut TestAppContext,
    machines: &Entity<Machines>,
    scope: Scope,
) -> Entity<AccountsSession> {
    cx.new(|cx| {
        AccountsSession::new(
            machines.clone(),
            MachineId::local(),
            scope,
            WORDING,
            Box::new(MemoryLedger::default()),
            cx,
        )
    })
}

fn until<T: 'static>(
    cx: &mut TestAppContext,
    entity: &Entity<T>,
    what: &str,
    done: impl Fn(&T) -> bool,
) {
    until_in(cx, entity, what, |value, _| done(value));
}

fn until_in<T: 'static>(
    cx: &mut TestAppContext,
    entity: &Entity<T>,
    what: &str,
    done: impl Fn(&T, &App) -> bool,
) {
    let mut changed = cx.notifications(entity);
    cx.foreground_executor().clone().block_test(async {
        while !entity.read_with(cx, |value, cx| done(value, cx)) {
            changed
                .next()
                .await
                .unwrap_or_else(|| panic!("{what}: the entity was dropped"));
        }
    });
}

fn until_sent_frames(
    mounted: &Mounted,
    cx: &mut TestAppContext,
    what: &'static str,
    ready: impl Fn(&[String]) -> bool + Send + Sync + 'static,
) {
    let sent = mounted.sent.clone();
    let waiting = mounted
        .runtime
        .spawn(async move { until_frames(&sent, what, ready).await });
    cx.foreground_executor()
        .block_test(waiting)
        .expect("the frame observation completes");
}

fn frames(sent: &Sent, field: &str, name: &str) -> Vec<serde_json::Value> {
    sent.frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
        .filter(|frame| frame[field].as_str() == Some(name))
        .collect()
}

fn calls(sent: &Sent, method: &str) -> Vec<serde_json::Value> {
    frames(sent, "method", method)
}

fn opens_topic(frame: &str, topic: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(frame)
        .is_ok_and(|frame| frame["topic"].as_str() == Some(topic))
}

fn opens(sent: &Sent, topic: &str) -> usize {
    frames(sent, "topic", topic).len()
}

fn claude() -> Scope {
    Scope::Logins {
        providers: vec![AccountProvider::Claude],
    }
}

fn claude_footer() -> Scope {
    Scope::Source(UsageSource::Place {
        provider: AccountProvider::Claude,
        place_id: "default".into(),
    })
}

fn refuse(mounted: &Mounted, method: &str) {
    FaultControl::open(mounted.runtime.handle(), &mounted.server).send(json!({
        "action": "fail",
        "method": method,
        "error": wire_error("unavailable", "synthetic refusal"),
    }));
}

fn error(session: &Entity<AccountsSession>, cx: &mut TestAppContext) -> Option<String> {
    session.read_with(cx, |session, _| session.flow().error.clone())
}

fn refused_where_it_started(
    cx: &mut TestAppContext,
    page: Scope,
    method: &str,
    provider: AccountProvider,
    op: Op,
    start: impl FnOnce(&mut AccountsSession, &mut gpui::Context<AccountsSession>),
) {
    let Some(mounted) = mount(cx, claude_footer()) else {
        return;
    };
    let page = open_session(cx, &mounted.machines, page);
    refuse(&mounted, method);
    page.update(cx, start);
    until_in(cx, &page, "the refused job ends", |session, cx| {
        !session.running(provider, &op, cx)
    });
    cx.run_until_parked();
    assert!(
        error(&page, cx).is_some_and(|error| error.contains("synthetic refusal")),
        "the page that started {method} shows its refusal, not {:?}",
        error(&page, cx)
    );
    assert_eq!(
        error(&mounted.session, cx),
        None,
        "the footer did not start {method}"
    );
}

#[gpui::test]
fn a_refused_rotation_toggle_shows_on_the_page_that_started_it_not_the_footer(
    cx: &mut TestAppContext,
) {
    refused_where_it_started(
        cx,
        claude(),
        "accounts.rotation.set",
        AccountProvider::Claude,
        Op::Rotation,
        |session, cx| {
            session.set_rotation(
                AccountRotationSetParams::Provider {
                    provider: AccountProvider::Claude,
                    enabled: true,
                },
                cx,
            )
        },
    );
}

#[gpui::test]
fn a_refused_credentials_toggle_shows_on_the_codex_page_that_started_it(cx: &mut TestAppContext) {
    refused_where_it_started(
        cx,
        Scope::Logins {
            providers: vec![AccountProvider::Codex],
        },
        "settings.set",
        AccountProvider::Claude,
        Op::ManageCredentials,
        |session, cx| session.manage_credentials(true, cx),
    );
}

#[gpui::test]
fn a_session_follows_its_providers_accounts_and_each_logins_usage(cx: &mut TestAppContext) {
    let Some(mounted) = mount(cx, claude()) else {
        return;
    };
    until(
        cx,
        &mounted.session,
        "the Claude snapshot arrives",
        |session| session.store().snapshot(AccountProvider::Claude).is_some(),
    );
    let sources = mounted.session.read_with(cx, |session, _| {
        session.store().login_sources(&[AccountProvider::Claude])
    });
    assert!(!sources.is_empty(), "the demo machine has Claude logins");
    let wanted = sources.len();
    until_sent_frames(
        &mounted,
        cx,
        "each login's usage topic is followed",
        move |frames| {
            frames
                .iter()
                .filter(|frame| opens_topic(frame, "usage"))
                .count()
                >= wanted
        },
    );
    assert_eq!(opens(&mounted.sent, "accounts.signin"), 1);
}

#[gpui::test]
fn a_pressed_refresh_keeps_the_logins_alive_and_asks_each_usage_source_once(
    cx: &mut TestAppContext,
) {
    let Some(mounted) = mount(cx, claude()) else {
        return;
    };
    until(
        cx,
        &mounted.session,
        "the Claude snapshot arrives",
        |session| session.store().snapshot(AccountProvider::Claude).is_some(),
    );
    mounted
        .session
        .update(cx, |session, cx| session.refresh(cx));
    until(cx, &mounted.session, "the refresh ends", |session| {
        !session.flow().refreshing
    });
    assert_eq!(calls(&mounted.sent, "accounts.keepAlive").len(), 1);
    let reads = calls(&mounted.sent, "usage.get");
    let mut asked = reads
        .iter()
        .map(|frame| frame["params"]["source"].to_string())
        .collect::<Vec<_>>();
    let total = asked.len();
    asked.sort();
    asked.dedup();
    assert!(total > 0);
    assert_eq!(asked.len(), total, "no source is asked twice: {reads:?}");
    let methods = mounted
        .sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
        .filter_map(|frame| frame["method"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    let first = |method: &str| methods.iter().position(|sent| sent == method);
    assert!(
        first("accounts.keepAlive") < first("usage.get"),
        "the logins are kept alive before their usage is read"
    );
}
