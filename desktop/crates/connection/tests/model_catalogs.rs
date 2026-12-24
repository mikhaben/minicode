mod support;

use std::time::{Duration, Instant};

use gpui::{AppContext, TestAppContext};
use minicode_app_client::rules::models::CatalogPhase;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::model_catalogs::{ModelCatalogs, RESUBSCRIBE};
use serde_json::json;
use support::mock_fault::{FaultControl, wire_error};
use support::{options, serve};

const WAIT: Duration = Duration::from_secs(20);

#[gpui::test]
fn a_catalog_asked_for_before_the_machine_opens_loads_once_it_does_and_names_its_models(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options()));
    let local = MachineId::local();
    machines.update(cx, |machines, cx| {
        machines.connect_url(local.clone(), server.url.clone(), server.ticket.clone(), cx)
    });
    let catalogs = cx.update(ModelCatalogs::shared);
    assert_eq!(
        cx.update(ModelCatalogs::shared).entity_id(),
        catalogs.entity_id(),
        "every view reads the one shared store"
    );
    catalogs.update(cx, |catalogs, cx| catalogs.ensure(&machines, &local, cx));
    let claude = HarnessId::new("claude");
    let phase = catalogs.read_with(cx, |catalogs, _| {
        catalogs
            .state(&local, None)
            .map(|state| state.phase(&claude))
    });
    assert_eq!(phase, Some(CatalogPhase::Loading));
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let overall = catalogs.read_with(cx, |catalogs, _| {
            catalogs.state(&local, None).map(|state| state.kind)
        });
        if overall == Some(CatalogPhase::Ready) {
            break;
        }
        assert!(
            started.elapsed() < WAIT,
            "the catalog did not load: {overall:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    catalogs.read_with(cx, |catalogs, _| {
        assert_eq!(
            catalogs.display_name(&local, "claude:opus-5-5"),
            "Claude Opus 5.5"
        );
        assert_eq!(catalogs.display_name(&local, "claude:gone-1"), "gone-1");
        assert_eq!(
            catalogs.display_name(&MachineId("never-asked".into()), "codex:gpt-9"),
            "gpt-9"
        );
    });
}

#[gpui::test]
fn a_project_scoped_catalog_loads_for_that_project_and_leaves_the_machine_wide_one_unasked(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options()));
    let local = MachineId::local();
    machines.update(cx, |machines, cx| {
        machines.connect_url(local.clone(), server.url.clone(), server.ticket.clone(), cx)
    });
    let catalogs = cx.update(ModelCatalogs::shared);
    catalogs.update(cx, |catalogs, cx| {
        catalogs.ensure_project(&machines, &local, "project-atlas", cx)
    });
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let overall = catalogs.read_with(cx, |catalogs, _| {
            catalogs
                .state(&local, Some("project-atlas"))
                .map(|state| state.kind)
        });
        if overall == Some(CatalogPhase::Ready) {
            break;
        }
        assert!(
            started.elapsed() < WAIT,
            "the project catalog did not load: {overall:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    catalogs.read_with(cx, |catalogs, _| {
        let state = catalogs
            .state(&local, Some("project-atlas"))
            .expect("the project scope");
        assert_eq!(state.display_name("claude:opus-5-5"), "Claude Opus 5.5");
        assert!(
            catalogs.state(&local, None).is_none(),
            "a project read does not start the machine-wide one"
        );
    });
}

#[gpui::test]
fn a_harness_error_clears_when_it_recovers_even_after_the_change_feed_ended_once(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let fault = FaultControl::open(runtime.handle(), &server);
    fault.send(json!({
        "action": "fail",
        "method": "models.list",
        "match": { "harnesses": ["codex"] },
        "error": wire_error("unavailable", "Codex didn't list its models within 15 s"),
    }));
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options()));
    let local = MachineId::local();
    machines.update(cx, |machines, cx| {
        machines.connect_url(local.clone(), server.url.clone(), server.ticket.clone(), cx)
    });
    let catalogs = cx.update(ModelCatalogs::shared);
    catalogs.update(cx, |catalogs, cx| catalogs.ensure(&machines, &local, cx));
    let codex = HarnessId::new("codex");
    let error = |cx: &mut TestAppContext| {
        catalogs.read_with(cx, |catalogs, _| {
            catalogs
                .state(&local, None)
                .and_then(|state| state.read_errors.get(&codex).cloned())
        })
    };
    let started = Instant::now();
    while error(cx).is_none() {
        cx.run_until_parked();
        assert!(
            started.elapsed() < WAIT,
            "the first Codex read did not fail"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        error(cx).as_deref(),
        Some("Codex didn't list its models within 15 s")
    );
    fault.send(json!({
        "action": "end",
        "topic": "models.changed",
        "error": wire_error("unavailable", "the daemon is stopping"),
    }));
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        cx.executor().advance_clock(RESUBSCRIBE);
        let phase = catalogs.read_with(cx, |catalogs, _| {
            catalogs
                .state(&local, None)
                .map(|state| state.phase(&codex))
        });
        if phase == Some(CatalogPhase::Ready) && error(cx).is_none() {
            break;
        }
        assert!(
            started.elapsed() < WAIT,
            "Codex kept its old error after the feed ended: {:?}",
            error(cx)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn retry_failed_recovers_only_failed_harnesses_without_flickering_and_manual_refresh_bypasses_backoff(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let fault = FaultControl::open(runtime.handle(), &server);
    fault.send(json!({
        "action": "fail",
        "method": "models.list",
        "times": 1,
        "match": { "harnesses": ["antigravity"] },
        "error": wire_error("unavailable", "agy fail 1"),
    }));
    fault.send(json!({
        "action": "fail",
        "method": "models.list",
        "times": 1,
        "match": { "harnesses": ["antigravity"] },
        "error": wire_error("unavailable", "agy fail 2"),
    }));
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options()));
    let local = MachineId::local();
    machines.update(cx, |machines, cx| {
        machines.connect_url(local.clone(), server.url.clone(), server.ticket.clone(), cx)
    });
    let catalogs = cx.update(ModelCatalogs::shared);
    catalogs.update(cx, |catalogs, cx| catalogs.ensure(&machines, &local, cx));
    let claude = HarnessId::new("claude");
    let agy = HarnessId::new("antigravity");
    let read_error = |cx: &mut TestAppContext| {
        catalogs.read_with(cx, |catalogs, _| {
            catalogs
                .state(&local, None)
                .and_then(|state| state.read_errors.get(&agy).cloned())
        })
    };
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let settled = catalogs.read_with(cx, |catalogs, _| {
            catalogs.state(&local, None).is_some_and(|state| {
                state.phase(&claude) == CatalogPhase::Ready
                    && state.phase(&agy) == CatalogPhase::Failed
            })
        });
        if settled && read_error(cx).as_deref() == Some("agy fail 1") {
            break;
        }
        assert!(
            started.elapsed() < WAIT,
            "initial mixed catalog did not settle"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    catalogs.update(cx, |catalogs, cx| {
        catalogs.retry_failed(&machines, &local, None, &[claude, agy], cx);
    });
    let phase_during_retry = catalogs.read_with(cx, |catalogs, _| {
        let state = catalogs.state(&local, None).expect("catalog state");
        (state.phase(&claude), state.phase(&agy))
    });
    assert_eq!(
        phase_during_retry,
        (CatalogPhase::Ready, CatalogPhase::Failed),
        "retry_failed must not transition a failed harness back to Loading"
    );
    let started = Instant::now();
    while read_error(cx).as_deref() != Some("agy fail 2") {
        cx.run_until_parked();
        assert!(started.elapsed() < WAIT, "first retry_failed did not run");
        std::thread::sleep(Duration::from_millis(10));
    }

    catalogs.update(cx, |catalogs, cx| {
        catalogs.load(&machines, &local, None, &[agy], true, cx);
    });
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let ready = catalogs.read_with(cx, |catalogs, _| {
            catalogs.state(&local, None).is_some_and(|state| {
                state.phase(&agy) == CatalogPhase::Ready && !state.models(&agy).is_empty()
            })
        });
        if ready {
            break;
        }
        assert!(
            started.elapsed() < WAIT,
            "explicit manual refresh must bypass backoff and recover immediately"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
