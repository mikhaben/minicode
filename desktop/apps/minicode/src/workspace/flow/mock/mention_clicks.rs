use gpui::{Modifiers, px};
use minicode_connection::leases::Leases;
use minicode_connection::minicode_protocol::automations::{
    AutomationUpsert, AutomationsTopic, AutomationsUpsert, AutomationsUpsertParams,
};

use super::journeys::{demo_flow, until_drawn};
use super::*;

fn opened_automation(flow: &mut Flow) -> Option<String> {
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .automations_view()
            .and_then(|view| view.read(cx).selected_id().map(str::to_owned))
    })
}

fn click_along_first_row(flow: &mut Flow, bubble: gpui::Bounds<gpui::Pixels>) {
    let row = bubble.top() + px(14.);
    let mut x = bubble.left() + px(4.);
    while x < bubble.right() && opened_automation(flow).is_none() {
        flow.cx
            .simulate_click(gpui::point(x, row), Modifiers::none());
        flow.cx.run_until_parked();
        x += px(6.);
    }
}

fn rename(flow: &mut Flow, id: &str, name: &str) {
    let wanted = id.to_owned();
    let leases = flow
        .cx
        .update(|_, cx| Leases::<AutomationsTopic>::shared(cx));
    let definition = flow.until(&format!("{id} is listed"), |workspace, cx| {
        let machine = workspace.machine.as_ref()?;
        leases
            .read(cx)
            .state(&machine.id, "")
            .value()?
            .iter()
            .find(|automation| automation.definition.id == wanted)
            .map(|automation| automation.definition.clone())
    });
    let mut renamed = serde_json::to_value(definition).expect("a definition");
    renamed["name"] = name.into();
    let automation: AutomationUpsert = serde_json::from_value(renamed).expect("an upsert");
    flow.call::<AutomationsUpsert>(AutomationsUpsertParams {
        automation,
        must_exist: true,
        app: None,
    });
}

#[gpui::test]
fn a_sent_mention_opens_its_automation_by_id_after_a_rename(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    rename(&mut flow, "nightly-triage", "Triage at night");
    flow.open("auto-mention");
    let bubble = until_drawn(&mut flow, "bubble-user:auto-mention-ask");
    let leases = flow
        .cx
        .update(|_, cx| Leases::<AutomationsTopic>::shared(cx));
    flow.until("the renamed automation is listed", |workspace, cx| {
        let machine = workspace.machine.as_ref()?;
        leases
            .read(cx)
            .state(&machine.id, "")
            .value()?
            .iter()
            .any(|automation| automation.definition.name == "Triage at night")
            .then_some(())
    });
    click_along_first_row(&mut flow, bubble);
    assert_eq!(
        opened_automation(&mut flow).as_deref(),
        Some("nightly-triage"),
        "the mention opens the automation it names by id"
    );
}

#[gpui::test]
fn a_mention_of_a_deleted_automation_has_no_link_and_a_click_opens_nothing(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    flow.open("auto-mention-gone");
    let bubble = until_drawn(&mut flow, "bubble-user:auto-mention-gone-ask");
    let leases = flow
        .cx
        .update(|_, cx| Leases::<AutomationsTopic>::shared(cx));
    flow.until("the machine's automations are listed", |workspace, cx| {
        let machine = workspace.machine.as_ref()?;
        leases.read(cx).state(&machine.id, "").value().map(|_| ())
    });
    click_along_first_row(&mut flow, bubble);
    assert_eq!(opened_automation(&mut flow), None);
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .automations_view()
            .is_none()),
        "no automation page opens"
    );
}
