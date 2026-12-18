use super::*;
use minicode_ui::locator::Find;

fn press(cx: &mut VisualTestContext, id: &str) {
    let found = minicode_launch::testing::locate(cx, &Find::Id(id.into()), None)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    cx.simulate_click(found.bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

fn column_shown(cx: &mut VisualTestContext) -> bool {
    minicode_launch::testing::render_frame(cx);
    cx.debug_bounds("rail-sessions-header").is_some()
}

fn selected(cx: &mut VisualTestContext) -> gpui::Hsla {
    cx.read(|cx| minicode_ui::theme(cx).fill_selected)
}

fn collapse(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    cx.run_until_parked();
}

#[gpui::test]
fn collapsed_sessions_is_a_destination_each_page_replaces(cx: &mut TestAppContext) {
    let (fixture, _view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    collapse(&workspace, cx);
    let fill = selected(cx);
    assert!(column_shown(cx));
    let pages: [(&str, OpenPage); 3] = [
        ("compact-notes", |workspace, window, cx| {
            workspace.open_notes(window, cx)
        }),
        ("compact-inbox", |workspace, window, cx| {
            workspace.open_inbox(window, cx)
        }),
        ("compact-automations", |workspace, window, cx| {
            workspace.open_automations(None, window, cx)
        }),
    ];
    for (item, open) in pages {
        workspace.update_in(cx, open);
        cx.run_until_parked();
        assert!(
            !column_shown(cx),
            "{item}'s page replaces the sessions column"
        );
        assert_eq!(painted_at(cx, Drawn::Located(item), fill), Some(true));
        assert_eq!(
            painted_at(cx, Drawn::Located("compact-sessions"), fill),
            Some(false),
            "{item} is the only selection"
        );
        press(cx, "compact-sessions");
        assert!(
            workspace.read_with(cx, |workspace, cx| workspace.deck_shown()
                && workspace
                    .open
                    .as_ref()
                    .is_some_and(|view| view.read(cx).row_id() == "session-rich")),
            "Sessions returns to the last session"
        );
        assert!(column_shown(cx), "and brings its column back");
        assert_eq!(
            painted_at(cx, Drawn::Located("compact-sessions"), fill),
            Some(true)
        );
        assert_eq!(painted_at(cx, Drawn::Located(item), fill), Some(false));
    }
}

#[gpui::test]
fn collapsed_sessions_opens_a_new_session_when_none_was_selected(cx: &mut TestAppContext) {
    let (fixture, cx) = windowed(cx);
    let workspace = fixture.workspace().clone();
    collapse(&workspace, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.decks = Default::default();
        workspace.open_notes(window, cx);
    });
    cx.run_until_parked();
    press(cx, "compact-sessions");
    until(cx, "Sessions opens the new-session view", |cx| {
        let workspace = workspace.read(cx);
        workspace.deck_shown() && workspace.new_session_draft().is_some()
    });
    assert!(column_shown(cx));
}

#[gpui::test]
fn collapsed_explorer_mode_has_the_same_sessions_destination(cx: &mut TestAppContext) {
    let (fixture, _view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    cx.update(|_, cx| {
        crate::settings::appearance::lay_out_sessions_in(
            crate::settings::appearance::SESSIONS_IN_EXPLORER,
            cx,
        )
    });
    collapse(&workspace, cx);
    let fill = selected(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.show_sidebar(crate::rail::Sidebar::Explorer, window, cx);
        workspace.open_notes(window, cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tab-sessions").is_none(),
        "Notes replace the column"
    );
    assert_eq!(
        painted_at(cx, Drawn::Located("compact-notes"), fill),
        Some(true)
    );
    press(cx, "compact-sessions");
    assert!(workspace.read_with(cx, |workspace, _| workspace.deck_shown()));
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace.sidebar),
        crate::rail::Sidebar::Sessions,
        "Sessions shows its tab"
    );
    assert!(column_shown(cx));
    assert_eq!(
        painted_at(cx, Drawn::Located("compact-sessions"), fill),
        Some(true)
    );
    assert_eq!(
        painted_at(cx, Drawn::Located("compact-notes"), fill),
        Some(false)
    );
}
