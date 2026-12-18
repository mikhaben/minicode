use super::*;
use crate::rail::{SectionKind, Sidebar};
use minicode_app_client::rules::navigator::SessionSort;

#[gpui::test]
fn rail_new_search_inbox_notes_and_automations_clicks_open_their_real_surfaces(
    cx: &mut TestAppContext,
) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    prepare(&mut flow);
    flow.open(SAVED);
    rail_to_top(&mut flow);
    press(&mut flow, "rail-new");
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| matches!(
        workspace.menu,
        Some(crate::workspace::Menu::New { .. })
    )));
    minicode_launch::testing::render_frame(flow.cx);
    assert!(
        minicode_launch::testing::locate(
            flow.cx,
            &minicode_ui::locator::Find::Label("New session".into()),
            None
        )
        .is_some()
    );
    flow.cx.simulate_keystrokes("escape");
    press(&mut flow, "rail-search");
    assert!(flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.overlays.read(cx).top().is_some_and(|view| {
            view.clone()
                .downcast::<crate::palette::PaletteView>()
                .is_ok()
        })
    }));
    flow.cx.simulate_keystrokes("escape");
    press(&mut flow, "rail-inbox");
    flow.until("Inbox opens", |workspace, _| workspace.inbox().map(|_| ()));
    press(&mut flow, "rail-notes");
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.notes.open)
    );
    press(&mut flow, "rail-automations");
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.automations.is_some())
    );
}

#[gpui::test]
fn navigator_tabs_sort_folder_disclosure_new_row_and_session_row_change_the_target(
    cx: &mut TestAppContext,
) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    prepare(&mut flow);
    flow.open(SAVED);
    for (label, expected) in [
        ("Explorer", Sidebar::Explorer),
        ("Changes", Sidebar::Changes),
        ("Sessions", Sidebar::Sessions),
    ] {
        role_prefix(&mut flow, "Tab", label);
        assert_eq!(
            flow.workspace
                .read_with(flow.cx, |workspace, _| workspace.sidebar),
            expected
        );
    }
    named(&mut flow, "Group by");
    named(&mut flow, "Project");
    assert_eq!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.narrow.sort),
        SessionSort::Project
    );
    let (key, section, folder, cwd) =
        flow.until("an expanded folder is rendered", |workspace, _| {
            workspace
                .rail_items
                .iter()
                .find_map(|row| match (&row.key, &row.item) {
                    (
                        RailKey::Header(section),
                        Item::Header {
                            kind: SectionKind::Folder { folder_id, .. },
                            expanded: true,
                            ..
                        },
                    ) => {
                        let cwd = workspace.rail_items.iter().find_map(|row| {
                            match (&row.key, &row.item) {
                                (RailKey::Session { section: found, .. }, Item::Session(card))
                                    if found == section =>
                                {
                                    Some(card.cwd.clone())
                                }
                                _ => None,
                            }
                        })?;
                        Some((
                            rail::selector(&row.key),
                            section.clone(),
                            folder_id.clone(),
                            cwd,
                        ))
                    }
                    _ => None,
                })
        });
    press(&mut flow, &key);
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| workspace.rail_items.iter().any(|row| matches!((&row.key, &row.item), (RailKey::Header(found), Item::Header { expanded: false, .. }) if found == &section))));
    let sent = flow.sent.clone();
    flow.until("folder collapse is saved", |_, _| {
        requests(&sent, "folders.upsert")
            .iter()
            .any(|call| {
                call["params"]["folder"]["id"] == folder
                    && call["params"]["folder"]["collapsed"] == true
            })
            .then_some(())
    });
    press(&mut flow, &key);
    flow.until("the folder expands again", |workspace, _| workspace.rail_items.iter().any(|row| matches!((&row.key, &row.item), (RailKey::Header(found), Item::Header { expanded: true, .. }) if found == &section)).then_some(()));
    reveal_rail(&mut flow, &RailKey::NewSession(section.clone()));
    minicode_launch::testing::render_frame(flow.cx);
    let target = flow.cx.update(|window, _| {
        let mut rows = minicode_ui::a11y::Tree::read(window)
            .expect("reader")
            .measurements()
            .into_iter()
            .filter(|row| {
                row.control.role == "Button"
                    && row.control.name == "New session"
                    && row.bounds[1] >= row.clip[1]
                    && row.bounds[1] + row.bounds[3] <= row.clip[1] + row.clip[3]
            })
            .collect::<Vec<_>>();
        rows.sort_by(|a, b| a.bounds[1].total_cmp(&b.bounds[1]));
        rows.first()
            .expect("the revealed folder's New session button")
            .bounds
    });
    flow.cx.simulate_click(
        gpui::point(
            px((target[0] + target[2] / 2.) as f32),
            px((target[1] + target[3] / 2.) as f32),
        ),
        Modifiers::none(),
    );
    flow.until(
        "folder New session opens its project draft",
        |workspace, cx| {
            workspace
                .new_session_draft()
                .filter(|draft| draft.read(cx).cwd() == cwd)
                .map(|_| ())
        },
    );
    let (selector, session) = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .find_map(|row| match (&row.key, &row.item) {
                (RailKey::Session { section: found, id }, Item::Session(_))
                    if found == &section =>
                {
                    Some((rail::selector(&row.key), id.clone()))
                }
                _ => None,
            })
            .expect("folder session row")
    });
    let row_key = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .find(|row| rail::selector(&row.key) == selector)
            .expect("session row")
            .key
            .clone()
    });
    reveal_rail(&mut flow, &row_key);
    press(&mut flow, &selector);
    flow.until("clicked session opens", |workspace, cx| {
        (open_view(workspace).read(cx).row_id() == session).then_some(())
    });
}

#[gpui::test]
fn title_tab_click_selects_its_session_and_close_removes_only_that_tab(cx: &mut TestAppContext) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    prepare(&mut flow);
    flow.open(SAVED);
    let other = flow.workspace.read_with(flow.cx, |workspace, _| {
        let cwd = &workspace
            .sessions
            .rows()
            .find(|row| row.id == SAVED)
            .expect("saved session")
            .cwd;
        workspace
            .sessions
            .rows()
            .find(|row| row.id != SAVED && &row.cwd == cwd)
            .expect("another conversation in the project")
            .id
            .clone()
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_agent(&other, window, cx)
    });
    flow.until("both title tabs are ready", |workspace, cx| {
        (workspace.decks.tabs().len() == 2
            && open_view(workspace).read(cx).row_id() == other
            && live_value(workspace, cx).is_some())
        .then_some(())
    });
    let first = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .decks
            .tabs()
            .iter()
            .find(|tab| tab.content_id == SAVED)
            .expect("saved tab")
            .id
            .clone()
    });
    let index = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .strip_tabs()
            .iter()
            .position(|tab| tab.id == first)
            .expect("saved visible title tab")
    });
    press(&mut flow, &format!("title-tabs-tab-{index}"));
    flow.until(
        "the title tab selects the saved conversation",
        |workspace, cx| (open_view(workspace).read(cx).row_id() == SAVED).then_some(()),
    );
    press(&mut flow, &format!("title-tabs-tab-{index}-close"));
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.decks.tabs().iter().all(|tab| tab.id != first)
    }));
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .decks
            .tabs()
            .iter()
            .any(|tab| tab.content_id == other)
    }));
}

fn rail_to_top(flow: &mut Flow) {
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.rail.state().scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
        cx.notify();
    });
}

pub(super) fn reveal_rail(flow: &mut Flow, key: &RailKey) {
    flow.workspace.update(flow.cx, |workspace, cx| {
        let index = workspace
            .rail_items
            .iter()
            .position(|row| &row.key == key)
            .expect("listed rail row");
        workspace.rail.state().scroll_to(gpui::ListOffset {
            item_ix: index,
            offset_in_item: px(0.),
        });
        cx.notify();
    });
}
