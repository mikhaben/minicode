#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_native::automations::AutomationsView;
use minicode_native::machine::Machine;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

fn until<T>(
    view: &Entity<AutomationsView>,
    cx: &mut VisualTestContext,
    label: &str,
    mut probe: impl FnMut(&AutomationsView) -> Option<T>,
) -> T {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if let Some(found) = view.read_with(cx, |view, _| probe(view)) {
            return found;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{label} did not happen: {:?} rows, error {:?}",
            view.read_with(cx, |view, _| view.rows().map(<[_]>::len)),
            view.read_with(cx, |view, _| view.error().map(str::to_owned))
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn enabled(view: &AutomationsView, id: &str) -> Option<bool> {
    view.rows()?
        .iter()
        .find(|row| row.definition.id == id)
        .map(|row| row.definition.enabled)
}

#[gpui::test]
fn pausing_reaches_the_daemon_and_only_a_confirmed_delete_removes_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let machine = cx.update(|cx| {
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), support::options()));
        Machine::local(machines, source, cx)
    });
    let machine_id = machine.id.clone();
    let local = machine.clone();
    let machine_for: minicode_native::automations::MachineFor =
        std::rc::Rc::new(move |_, _| Some(local.clone()));
    let (view, cx) = cx.add_window_view(|_, cx| {
        AutomationsView::new(
            machine,
            machine_for,
            std::rc::Rc::new(|_, _| None),
            None,
            cx,
        )
    });
    let ids = until(&view, cx, "the automations load", |view| {
        view.rows().filter(|rows| !rows.is_empty()).map(|rows| {
            rows.iter()
                .map(|row| row.definition.id.clone())
                .collect::<Vec<_>>()
        })
    });
    let first = ids[0].clone();
    let definition = view
        .read_with(cx, |view, _| {
            view.rows()
                .and_then(|rows| rows.first())
                .map(|row| row.definition.clone())
        })
        .expect("a listed automation");
    let catalogs = cx.update(|_, cx| ModelCatalogs::shared(cx));
    let started = Instant::now();
    let expected = loop {
        cx.run_until_parked();
        let name = catalogs.read_with(cx, |catalogs, _| {
            catalogs
                .state(&machine_id, None)?
                .catalog
                .models
                .get(&definition.harness)?
                .iter()
                .find(|model| model.id == definition.model)
                .map(|model| model.name.clone())
        });
        if let Some(name) = name {
            break name;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the model catalog did not load"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_ne!(
        expected, definition.model,
        "the catalog has a display name for the demo model"
    );
    assert_eq!(
        view.read_with(cx, |view, cx| view.model_name(&definition, cx)),
        expected,
        "the card names the model as the machine's catalog does"
    );
    assert_eq!(
        view.read_with(cx, |view, _| view.selected_id().map(str::to_owned)),
        Some(first.clone()),
        "the first automation is shown when none was chosen"
    );

    let was = view
        .read_with(cx, |view, _| enabled(view, &first))
        .expect("listed");
    view.update(cx, |view, cx| view.set_enabled(&first, !was, cx));
    until(&view, cx, "the switch comes back from the daemon", |view| {
        (enabled(view, &first) == Some(!was)).then_some(())
    });
    assert_eq!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned)),
        None
    );

    view.update_in(cx, |view, window, cx| view.ask_delete(window, cx));
    assert!(
        view.read_with(cx, |view, _| view.confirming_delete()),
        "delete asks in the app's own dialog"
    );
    view.update(cx, |view, cx| view.cancel_delete(cx));
    cx.run_until_parked();
    assert!(
        view.read_with(cx, |view, _| enabled(view, &first).is_some()),
        "Cancel keeps it"
    );

    view.update_in(cx, |view, window, cx| view.ask_delete(window, cx));
    view.update(cx, |view, cx| view.confirm_delete(cx));
    let selected = until(&view, cx, "the automation leaves the list", |view| {
        enabled(view, &first)
            .is_none()
            .then(|| view.selected_id().map(str::to_owned))
    });
    assert_eq!(
        selected,
        ids.get(1).cloned(),
        "the selection moves to the next automation, or to none"
    );
}
