use std::cell::RefCell;
use std::rc::Rc;

use gpui::{AppContext, Modifiers, TestAppContext};
use minibot_native::machine_choice::{
    MACHINE_FILE, MachineChoice, MachinePicker, MachineRow, Picked, THIS_MAC, chosen_machine,
    machine_rows, named_rows,
};
use minicode_app_client::rules::machine_status::LinkState;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::ClientOptions;
use minicode_connection::minicode_protocol::ClientKind;
use minicode_connection::peers::Peer;
use minicode_minibot_logic::rules::home::machine_status_label;
use minicode_theme::MiniMode;

const UNREACHABLE: &str = "ws://127.0.0.1:9/ws";

fn row(id: &str, status: LinkState) -> MachineRow {
    MachineRow {
        id: MachineId(id.into()),
        name: id.into(),
        status,
    }
}

#[test]
fn the_choice_survives_a_restart_and_an_unreadable_file_names_itself() {
    let root = tempfile::tempdir().expect("temp");
    let choice = MachineChoice::new(root.path());
    assert_eq!(choice.read(), Ok(None), "nothing chosen yet");
    choice.write(Some("boreal")).expect("saved");
    assert_eq!(
        MachineChoice::new(root.path()).read(),
        Ok(Some("boreal".into()))
    );
    choice.write(None).expect("cleared");
    assert_eq!(choice.read(), Ok(None));
    std::fs::write(root.path().join(MACHINE_FILE), b"{not json").expect("corrupt");
    let error = choice.read().expect_err("a corrupt choice is an error");
    assert!(error.contains(MACHINE_FILE), "{error}");
}

#[test]
fn the_saved_machine_wins_while_listed_and_this_mac_otherwise() {
    let rows = vec![
        row("local", LinkState::Open),
        row("boreal", LinkState::Connecting),
    ];
    assert_eq!(
        chosen_machine(Some("boreal"), &rows),
        Some(MachineId("boreal".into()))
    );
    assert_eq!(
        chosen_machine(Some("gone"), &rows),
        Some(MachineId("local".into()))
    );
    assert_eq!(chosen_machine(None, &rows), Some(MachineId("local".into())));
    assert_eq!(chosen_machine(Some("boreal"), &[]), None);
}

#[test]
fn a_failed_machine_shows_its_own_message_and_others_the_shared_word() {
    assert_eq!(
        machine_status_label(&LinkState::Failed {
            reason: "stopped".into(),
            message: "The service is stopped".into(),
        }),
        "The service is stopped"
    );
    assert_eq!(
        machine_status_label(&LinkState::Failed {
            reason: "unpaired".into(),
            message: String::new(),
        }),
        "Needs pairing"
    );
    assert_eq!(machine_status_label(&LinkState::Open), "Online");
    assert_eq!(
        machine_status_label(&LinkState::Reconnecting {
            attempt: 1,
            message: "lost".into(),
        }),
        "Reconnecting…"
    );
}

#[gpui::test]
fn this_mac_lists_first_and_the_rest_by_name(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("runtime");
    let machines = cx.new(|cx| {
        let mut machines = Machines::new(
            runtime.handle().clone(),
            ClientOptions {
                device: None,
                version: None,
                stamp: None,
                id: "minibot-native-test".into(),
                kind: ClientKind::Desktop,
                name: "Mini".into(),
                app: None,
                grant: None,
                features: Vec::new(),
                observer: None,
            },
        );
        for id in ["zephyr", "atlas", "local"] {
            machines.connect_url(MachineId(id.into()), UNREACHABLE, "00", cx);
        }
        machines
    });
    let names: Vec<String> = cx.read(|cx| {
        machine_rows(&machines, cx)
            .into_iter()
            .map(|row| row.name)
            .collect()
    });
    assert_eq!(names, [THIS_MAC, "atlas", "zephyr"]);
    let peer = |id: &str, name: &str, state: &str| Peer {
        device_id: format!("device-{id}"),
        environment_id: id.into(),
        name: name.into(),
        base_url: "http://127.0.0.1:9".into(),
        state: state.into(),
    };
    let peers = [
        peer("atlas", "Studio", "paired"),
        peer("zephyr", "Attic", "unpaired"),
    ];
    let named: Vec<String> = cx.read(|cx| {
        named_rows(machines.read(cx), &peers)
            .into_iter()
            .map(|row| row.name)
            .collect()
    });
    assert_eq!(
        named,
        [THIS_MAC, "Studio"],
        "a paired machine reads by its own name and an unpaired one leaves the list"
    );
}

#[gpui::test]
fn picking_the_current_machine_changes_nothing(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
    let picked = Rc::new(RefCell::new(Vec::new()));
    let seen = picked.clone();
    let (picker, cx) = cx.add_window_view(move |_, cx| {
        cx.subscribe_self(move |_, Picked(id): &Picked, _| seen.borrow_mut().push(id.clone()))
            .detach();
        MachinePicker::default()
    });
    let rows = vec![
        row("local", LinkState::Open),
        row("boreal", LinkState::Open),
    ];
    let open = |cx: &mut gpui::VisualTestContext| {
        let rows = rows.clone();
        cx.update(|_, cx| {
            picker.update(cx, |picker, cx| {
                picker.show(rows, Some(MachineId("local".into())), cx)
            })
        });
        cx.run_until_parked();
    };
    let click = |cx: &mut gpui::VisualTestContext, id: &'static str| {
        let bounds = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    };
    open(cx);
    click(cx, "machine-option-local");
    assert!(picked.borrow().is_empty());
    assert!(!cx.update(|_, cx| picker.read(cx).is_open()));
    open(cx);
    click(cx, "machine-option-boreal");
    assert_eq!(*picked.borrow(), [MachineId("boreal".into())]);
}
