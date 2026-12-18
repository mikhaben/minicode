use super::*;

#[gpui::test]
fn a_folders_new_session_row_keeps_the_created_conversation_in_that_folder(
    cx: &mut TestAppContext,
) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    prepare(&mut flow);
    flow.open(SAVED);
    let existing = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .map(|row| row.id.clone())
            .collect::<std::collections::HashSet<_>>()
    });
    let (section, place, project) = flow.folder_header(REVIEW);
    let key = RailKey::NewSession(section.clone());
    let collapsed = flow.workspace.read_with(flow.cx, |workspace, _| {
        !workspace.rail_items.iter().any(|row| row.key == key)
    });
    if collapsed {
        navigator::reveal_rail(&mut flow, &RailKey::Header(section.clone()));
        press(&mut flow, &rail::selector(&RailKey::Header(section)));
    }
    flow.until("the folder's New session row is listed", |workspace, _| {
        workspace
            .rail_items
            .iter()
            .any(|row| row.key == key)
            .then_some(())
    });
    reveal_below_sticky_heading(&mut flow, &key);
    click_visible_new_row(&mut flow, &key);
    let composer = flow.until("the clicked row opens a ready draft", |workspace, cx| {
        let draft = workspace.new_session_draft()?.read(cx);
        draft.start().map(|_| draft.composer().clone())
    });
    minicode_launch::testing::render_frame(flow.cx);
    flow.until("the draft's model catalog is ready", |_, cx| {
        (composer.read(cx).models_phase(cx)
            == Some(minicode_app_client::rules::models::CatalogPhase::Ready))
        .then_some(())
    });
    composer.update_in(flow.cx, |composer, window, cx| {
        window.focus(&composer.focus_handle(cx), cx)
    });
    flow.cx
        .simulate_input("Synthetic folder-scoped conversation");
    press(&mut flow, "composer-send");
    let created = flow.until("the conversation is created", |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.project_id == project && !existing.contains(&row.id))
            .map(|row| row.id.clone())
    });
    flow.until(
        "the new conversation belongs to the clicked folder",
        |workspace, _| {
            workspace
                .sessions
                .folder(&place, REVIEW)
                .is_some_and(|folder| folder.session_ids.contains(&created))
                .then_some(())
        },
    );
    assert!(
        flow.daemon_folders(&project)
            .iter()
            .any(|folder| { folder.id == REVIEW && folder.session_ids.contains(&created) })
    );
}

#[gpui::test]
fn a_plain_project_new_session_keeps_the_folder_draft_independent(cx: &mut TestAppContext) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    prepare(&mut flow);
    flow.open(SAVED);
    let existing = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .map(|row| row.id.clone())
            .collect::<std::collections::HashSet<_>>()
    });
    let (section, _, project) = flow.folder_header(REVIEW);
    let key = RailKey::NewSession(section.clone());
    if !flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.rail_items.iter().any(|row| row.key == key)
    }) {
        navigator::reveal_rail(&mut flow, &RailKey::Header(section.clone()));
        press(&mut flow, &rail::selector(&RailKey::Header(section)));
    }
    reveal_below_sticky_heading(&mut flow, &key);
    click_visible_new_row(&mut flow, &key);
    let draft = flow.until("the folder draft is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update_in(flow.cx, |composer, window, cx| {
        window.focus(&composer.focus_handle(cx), cx)
    });
    flow.cx
        .simulate_input("A conversation opened outside the folder");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(Some(project.clone()), window, cx);
        assert_ne!(
            workspace.new_session_draft(),
            Some(&draft),
            "open an independent project draft"
        );
    });
    assert!(
        draft.read_with(flow.cx, |draft, _| draft.folder_id.is_some()),
        "the original draft keeps its folder intent"
    );
    let fresh = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.new_session_draft().expect("fresh draft").clone()
    });
    flow.until("the plain draft is ready", |_, cx| {
        fresh.read(cx).start().map(|_| ())
    });
    let composer = fresh.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.set_text("Outside the folder", cx)
    });
    press(&mut flow, "composer-send");
    let created = flow.until("the plain conversation is created", |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.project_id == project && !existing.contains(&row.id))
            .map(|row| row.id.clone())
    });
    assert!(
        flow.daemon_folders(&project)
            .iter()
            .all(|folder| !folder.session_ids.contains(&created))
    );
}

fn reveal_below_sticky_heading(flow: &mut Flow, key: &RailKey) {
    let above = flow.workspace.read_with(flow.cx, |workspace, _| {
        let index = workspace
            .rail_items
            .iter()
            .position(|row| &row.key == key)
            .expect("listed rail row");
        workspace.rail_items[index.saturating_sub(1)].key.clone()
    });
    navigator::reveal_rail(flow, &above);
}

fn click_visible_new_row(flow: &mut Flow, key: &RailKey) {
    minicode_launch::testing::render_frame(flow.cx);
    let row_box = flow.workspace.read_with(flow.cx, |workspace, _| {
        let index = workspace
            .rail_items
            .iter()
            .position(|row| &row.key == key)
            .expect("listed rail row");
        workspace
            .rail
            .state()
            .bounds_for_item(index)
            .expect("the revealed New session row is laid out")
    });
    let target = flow.cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("reader")
            .measurements()
            .into_iter()
            .find(|row| {
                row.control.role == "Button"
                    && row.control.name == "New session"
                    && row.bounds[1] >= row.clip[1]
                    && row.bounds[1] + row.bounds[3] <= row.clip[1] + row.clip[3]
                    && row_box.contains(&gpui::point(
                        px(row.bounds[0] as f32 + row.bounds[2] as f32 / 2.),
                        px(row.bounds[1] as f32 + row.bounds[3] as f32 / 2.),
                    ))
            })
            .expect("the folder's New session row is fully visible below the sticky heading")
            .bounds
    });
    flow.cx.simulate_click(
        gpui::point(
            px((target[0] + target[2] / 2.) as f32),
            px((target[1] + target[3] / 2.) as f32),
        ),
        Modifiers::none(),
    );
}
