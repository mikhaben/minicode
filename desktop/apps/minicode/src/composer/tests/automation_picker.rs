use super::*;
use crate::composer_menus::PickerSource;
use crate::settings::flow_tests::{Fixture, until};
use minicode_connection::leases::Leases;
use minicode_connection::minicode_protocol::automations::AutomationsTopic;

fn typed_after_listing<'a>(
    scenario: &str,
    typed: &str,
    cx: &'a mut TestAppContext,
) -> (Fixture, Entity<Host>, &'a mut VisualTestContext) {
    let fixture = Fixture::with_scenario(cx, scenario);
    let machine = fixture.machine.clone();
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    cx.update(|cx| {
        field::bind_keys(cx);
        cx.set_global(FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        let composer = cx.new(|cx| Composer::new(None, false, machine, cx));
        cx.subscribe(&composer, |host: &mut Host, _, event, _| {
            host.events.push(event.clone())
        })
        .detach();
        Host {
            composer,
            events: Vec::new(),
            width: px(480.),
        }
    });
    host.update_in(cx, |host, window, cx| {
        window.focus(&host.composer.focus_handle(cx), cx);
    });
    cx.simulate_input(typed);
    let id = fixture.machine.id.clone();
    let leases = cx.update(|_, cx| Leases::<AutomationsTopic>::shared(cx));
    until(cx, "the machine's automations are listed", |cx| {
        leases.read(cx).state(&id, "").value().is_some()
    });
    cx.run_until_parked();
    (fixture, host, cx)
}

fn shown_source(host: &Entity<Host>, cx: &mut VisualTestContext) -> Option<PickerSource> {
    composer(host, cx).read_with(cx, |composer, cx| composer.menus.read(cx).source(cx))
}

#[gpui::test]
fn double_at_on_a_machine_without_automations_opens_no_picker_and_sends_the_text_as_typed(
    cx: &mut TestAppContext,
) {
    let (_fixture, host, cx) = typed_after_listing("empty", "Ask @@Rel", cx);
    assert_eq!(shown_source(&host, cx), None, "no picker opens");
    cx.simulate_keystrokes("enter");
    let sent = host.read_with(cx, |host, _| host.events.clone());
    assert!(
        matches!(sent.as_slice(), [ComposerEvent::Send { text, .. }] if text == "Ask @@Rel"),
        "Enter sends the text exactly as typed: {sent:?}"
    );
}

#[gpui::test]
fn double_at_on_a_machine_with_automations_opens_their_picker(cx: &mut TestAppContext) {
    let (_fixture, host, cx) = typed_after_listing("agents", "Ask @@Nig", cx);
    assert_eq!(shown_source(&host, cx), Some(PickerSource::Automations));
}
