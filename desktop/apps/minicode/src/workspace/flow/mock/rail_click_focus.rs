use gpui::Modifiers;
use minicode_app_client::rules::session_list::RowIndicatorKind;
use minicode_ui::a11y::Tree;

use super::journeys::demo_flow;
use super::*;

fn frame(flow: &mut Flow) {
    flow.cx.update(|window, cx| {
        window.refresh();
        window.simulate_next_frame(cx);
    });
    flow.cx.run_until_parked();
}

fn focused_name(flow: &mut Flow) -> Option<String> {
    frame(flow);
    flow.cx
        .update(|window, _| Tree::read(window).and_then(|tree| tree.focused()))
        .map(|control| control.name)
}

#[gpui::test]
fn a_click_on_the_open_sessions_rail_row_focuses_it_without_a_ring_and_tab_continues_from_it(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let workspace = flow.workspace.clone();
    flow.cx.update(move |window, cx| {
        let machine = workspace.read(cx).machine.clone();
        window.replace_root(cx, move |_, cx| {
            crate::offline::Shell::new(machine, workspace, cx)
        });
    });
    let active = flow.first_idle();
    flow.open(&active);
    let (id, key, row_label) =
        flow.until("the open session's idle row is drawn", |workspace, _| {
            workspace
                .rail_items
                .iter()
                .find_map(|item| match &item.item {
                    Item::Session(card)
                        if card.id == active && card.indicator.kind == RowIndicatorKind::Time =>
                    {
                        Some((card.id.clone(), item.key.clone(), card.label.clone()))
                    }
                    _ => None,
                })
        });
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.reveal(&id);
        cx.notify();
    });
    flow.cx.simulate_a11y_activation();
    let held = focused_name(&mut flow);
    assert!(
        held.as_ref().is_some_and(|held| *held != row_label),
        "another accessible control holds focus before the click"
    );
    let selector: &'static str = rail::selector(&key).leak();
    let row = flow
        .cx
        .debug_bounds(selector)
        .expect("the idle row is drawn");
    flow.cx.simulate_click(row.center(), Modifiers::none());
    assert_eq!(
        focused_name(&mut flow),
        Some(row_label.clone()),
        "a click focuses the row, as WebKit focuses React's role=button div with tabIndex 0"
    );
    let ringed = flow.cx.update(|window, cx| {
        let accent = minicode_ui::theme(cx).accent;
        let scale = window.scale_factor();
        window.painted_quads().iter().any(|quad| {
            let center = quad.bounds.center();
            quad.border_color == accent
                && quad.border_widths.top.0 > 0.
                && row.contains(&gpui::point(
                    gpui::px(center.x.0 / scale),
                    gpui::px(center.y.0 / scale),
                ))
        })
    });
    assert!(!ringed, "a mouse focus draws no ring");
    flow.cx.simulate_keystrokes("tab");
    let next = focused_name(&mut flow);
    assert!(
        next.as_ref()
            .is_some_and(|next| *next != row_label && Some(next) != held.as_ref()),
        "Tab moves on from the clicked row, not from where focus was before: {next:?}"
    );
    flow.cx.simulate_keystrokes("shift-tab");
    assert_eq!(
        focused_name(&mut flow),
        Some(row_label),
        "Shift-Tab comes back to the clicked row"
    );
}
