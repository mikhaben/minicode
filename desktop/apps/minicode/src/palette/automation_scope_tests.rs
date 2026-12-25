use minicode_connection::leases::Leases;
use minicode_connection::minicode_protocol::automations::{
    AutomationIdParams, AutomationsDelete, AutomationsTopic,
};

use super::*;
use crate::settings::flow_tests::{Fixture, until};

#[gpui::test]
async fn losing_the_last_automation_on_the_automations_scope_falls_back_to_all(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = Fixture::with_scenario(cx, "agents");
    let machine = fixture.machine.clone();
    let model =
        cx.new(|cx| PaletteSearch::new(machine.clone(), String::new(), Vec::new(), Vec::new(), cx));
    let view = cx.new(|cx| PaletteView::new(model, Mode::All, cx));
    until(cx, "the palette offers the Automations scope", |cx| {
        view.read(cx).header.read(cx).automations
    });
    view.update(cx, |view, cx| {
        view.set_scope(search::SearchScope::Automations, cx);
        view.query = "alpha".into();
        view.model.update(cx, |model, cx| {
            model.set_query_content("alpha".into(), search::SearchScope::Automations, true, cx);
        });
    });
    let ids: Vec<String> = cx.update(|cx| {
        Leases::<AutomationsTopic>::shared(cx)
            .read(cx)
            .state(&machine.id, "")
            .value()
            .into_iter()
            .flatten()
            .map(|automation| automation.definition.id.clone())
            .collect()
    });
    assert!(!ids.is_empty());
    for id in ids {
        let deleted = cx.update(|cx| {
            machine.request::<AutomationsDelete>(AutomationIdParams { id, app: None }, cx)
        });
        deleted.await.expect("the automation is deleted");
    }
    until(
        cx,
        "the scope falls back to All and restarts query dispatch",
        |cx| {
            let view = view.read(cx);
            let model = view.model.read(cx);
            view.scope == search::SearchScope::All
                && view.header.read(cx).scope == search::SearchScope::All
                && !view.header.read(cx).automations
                && model.searching_messages
        },
    );
}
