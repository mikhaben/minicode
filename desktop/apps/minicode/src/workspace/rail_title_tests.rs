use super::*;

#[gpui::test]
fn renaming_a_session_from_the_rail_sweeps_its_new_title_in_and_then_draws_it_still(
    cx: &mut TestAppContext,
) {
    let (fixture, cx) = windowed(cx);
    let workspace = fixture.workspace().clone();
    let (id, key) = workspace.read_with(cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .find_map(|item| match &item.item {
                crate::rail::Item::Session(card) if !card.needs_approval && !card.draft => {
                    Some((card.id.clone(), item.key.clone()))
                }
                _ => None,
            })
            .expect("a settled session row")
    });
    let morph: &'static str =
        Box::leak(format!("{}-title-morph", crate::rail::selector(&key)).into_boxed_str());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(morph).is_none(),
        "a row's first title draws still"
    );
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.start_session_rename(&id, window, cx)
    });
    cx.run_until_parked();
    cx.simulate_input("Sparkling title");
    cx.simulate_keystrokes("enter");
    let renamed = |cx: &gpui::App| {
        workspace.read(cx).rail_items.iter().any(|item| {
            matches!(&item.item, crate::rail::Item::Session(card)
                if card.id == id && card.title.contains("Sparkling title"))
        })
    };
    until(cx, "the daemon's renamed title reaches the rail", renamed);
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(morph).is_some(),
        "the renamed title sweeps in"
    );
    cx.executor().advance_clock(minicode_ui::title_morph::LASTS);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(morph).is_none(),
        "the sweep ends and the new title draws still"
    );
}

#[gpui::test]
fn renaming_a_session_covers_its_status_and_archive_slot_across_the_full_row(
    cx: &mut TestAppContext,
) {
    let (fixture, cx) = windowed(cx);
    let workspace = fixture.workspace().clone();
    let (id, key) = workspace.read_with(cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .find_map(|item| match &item.item {
                crate::rail::Item::Session(card)
                    if card.indicator.kind
                        == minicode_app_client::rules::session_list::RowIndicatorKind::Time =>
                {
                    Some((card.id.clone(), item.key.clone()))
                }
                _ => None,
            })
            .expect("an archivable session row")
    });
    let row_sel: &'static str = Box::leak(crate::rail::selector(&key).into_boxed_str());
    let age_sel: &'static str = Box::leak(format!("{row_sel}-age").into_boxed_str());
    let archive_sel: &'static str = Box::leak(format!("{row_sel}-archive").into_boxed_str());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(age_sel).is_some(),
        "status draws before rename starts"
    );
    assert!(
        cx.debug_bounds(archive_sel).is_some(),
        "archive button draws before rename starts"
    );

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.start_session_rename(&id, window, cx)
    });
    cx.run_until_parked();

    let row = cx.debug_bounds(row_sel).expect("renaming session row");
    let input = cx
        .debug_bounds("session-rename-input")
        .expect("session rename input");
    assert!(
        cx.debug_bounds(age_sel).is_none(),
        "status hides while renaming so the input owns the row width"
    );
    assert!(
        cx.debug_bounds(archive_sel).is_none(),
        "archive button hides while renaming so it cannot cover the input"
    );
    assert!(
        (input.left() - row.left()).abs() <= gpui::px(12.)
            && (row.right() - input.right()).abs() <= gpui::px(12.),
        "rename input spans the full inner width of the row: row={row:?}, input={input:?}"
    );

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(age_sel).is_some(),
        "status returns after cancelling rename"
    );
}
