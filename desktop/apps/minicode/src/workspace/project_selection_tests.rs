use super::*;

#[gpui::test]
fn choosing_a_new_chats_project_does_not_visit_that_projects_existing_tab(cx: &mut TestAppContext) {
    let (fixture, view, cx) = mounted(cx);
    crate::workspace::narrow::tests::explorer_window(cx);
    let workspace = fixture.workspace().clone();
    let original = view.read_with(cx, |view, _| {
        view.live().value().expect("session").session.cwd.clone()
    });
    let target = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| unscoped(&row.id).0.is_none() && row.cwd != original)
            .expect("a conversation in another project")
            .clone()
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open(&target, window, cx);
        workspace.new_session(Some(original.clone()), window, cx);
    });
    let (draft, tab, tabs, filter) = workspace.read_with(cx, |workspace, _| {
        (
            workspace.new_session_draft().expect("new chat").clone(),
            workspace.decks.active_id().expect("draft tab").to_owned(),
            workspace.decks.tabs().len(),
            workspace.projects.selected.clone(),
        )
    });
    until(cx, "draft defaults load", |cx| {
        draft.read(cx).start().is_some()
    });
    let composer = draft.read_with(cx, |draft, _| draft.composer().clone());
    composer.update(cx, |composer, cx| composer.set_text("keep my question", cx));
    let creates = fixture.calls("sessions.create").len();
    press_debug(cx, "project-picker");
    let project = fixture
        .faults()
        .call::<ProjectsList>(Default::default())
        .into_iter()
        .find(|p| p.id == target.project_id)
        .expect("project");
    let label = crate::project_picker::PickerProject::of_host(&project).label;
    click(cx, &label);
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(
            workspace.decks.active_id(),
            Some(tab.as_str()),
            "stay in the new chat tab"
        );
        assert_eq!(
            workspace.new_session_draft(),
            Some(&draft),
            "retarget the draft, not the remembered conversation"
        );
        assert_eq!(draft.read(cx).cwd(), target.cwd);
        assert_eq!(workspace.decks.tabs().len(), tabs);
        assert_eq!(
            workspace.projects.selected, filter,
            "do not change the rail's project filter"
        );
        assert_eq!(
            composer.read(cx).draft(cx).expect("unsent text").text,
            "keep my question"
        );
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("project-picker").is_some(),
        "the new-chat heading remains drawn"
    );
    assert_eq!(
        fixture.calls("sessions.create").len(),
        creates,
        "selection does not create a conversation"
    );
}

#[gpui::test]
fn choosing_an_empty_live_chats_project_replaces_that_chat_without_visiting_another(
    cx: &mut TestAppContext,
) {
    let (fixture, view, cx) = mounted(cx);
    crate::workspace::narrow::tests::explorer_window(cx);
    let workspace = fixture.workspace().clone();
    let original = view.read_with(cx, |view, _| view.row_id().to_owned());
    let (source, target) = workspace.read_with(cx, |workspace, _| {
        let source = workspace
            .sessions
            .rows()
            .find(|row| row.id == original)
            .expect("source")
            .clone();
        let target = workspace
            .sessions
            .rows()
            .find(|row| unscoped(&row.id).0.is_none() && row.cwd != source.cwd)
            .expect("another project")
            .clone();
        (source, target)
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open(&target, window, cx);
        workspace.open(&source, window, cx);
    });
    view.update(cx, |view, cx| {
        let mut host = view.live().value().expect("session").clone();
        host.session.blocks.clear();
        view.seed(host, cx);
        view.composer()
            .update(cx, |composer, cx| composer.set_text("unsent question", cx));
    });
    let (tab, tabs, filter) = workspace.read_with(cx, |workspace, _| {
        (
            workspace.decks.active_id().expect("current tab").to_owned(),
            workspace.decks.tabs().len(),
            workspace.projects.selected.clone(),
        )
    });
    let project = fixture
        .faults()
        .call::<ProjectsList>(Default::default())
        .into_iter()
        .find(|p| p.id == target.project_id)
        .expect("project");
    press_debug(cx, "project-picker");
    click(
        cx,
        &crate::project_picker::PickerProject::of_host(&project).label,
    );
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(
            workspace.decks.active_id(),
            Some(tab.as_str()),
            "the empty chat's tab is reused"
        );
        let draft = workspace
            .new_session_draft()
            .expect("new chat for the chosen project")
            .read(cx);
        assert_eq!(draft.cwd(), target.cwd);
        assert_eq!(
            draft
                .composer()
                .read(cx)
                .draft(cx)
                .expect("draft text")
                .text,
            "unsent question"
        );
        assert_eq!(workspace.decks.tabs().len(), tabs);
        assert_eq!(workspace.projects.selected, filter);
    });
}

#[gpui::test]
fn choosing_a_palette_project_returns_to_its_remembered_tab_and_filters_the_rail(
    cx: &mut TestAppContext,
) {
    let (fixture, view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let project_id = view.read_with(cx, |view, _| {
        view.live().value().expect("session").project_id.clone()
    });
    let (remembered, other) = workspace.read_with(cx, |workspace, _| {
        let rows = workspace
            .sessions
            .rows()
            .filter(|row| row.project_id == project_id)
            .collect::<Vec<_>>();
        let remembered = rows.last().expect("project conversations");
        assert_ne!(
            rows[0].id, remembered.id,
            "the remembered conversation is not the first listed one"
        );
        let other = workspace
            .sessions
            .rows()
            .find(|row| unscoped(&row.id).0.is_none() && row.project_id != project_id)
            .expect("other project");
        ((*remembered).clone(), other.clone())
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open(&remembered, window, cx);
        let separate = gpui::Modifiers {
            alt: true,
            ..Default::default()
        };
        workspace.open_clicked(&other, separate, window, cx);
        workspace.open_palette(crate::palette::Mode::All, window, cx);
    });
    let project = fixture
        .faults()
        .call::<ProjectsList>(Default::default())
        .into_iter()
        .find(|p| p.id == project_id)
        .expect("project");
    press_debug(cx, "palette-scope-projects");
    cx.simulate_input(&crate::project_picker::PickerProject::of_host(&project).label);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("key"),
    });
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(
            workspace.decks.active_session(),
            Some(remembered.id.as_str()),
            "project navigation honors the remembered conversation"
        );
        assert_eq!(
            workspace.projects.selected, remembered.cwd,
            "project navigation filters the rail"
        );
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("minicode-palette-search").is_none(),
        "the palette closes after activation"
    );
}
