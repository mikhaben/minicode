use super::*;
use gpui::TestAppContext;
use minicode_app_core::testing::controls::{click, click_role, press};
use minicode_app_core::testing::{MachineFixture as Fixture, until};

fn fixture(cx: &mut TestAppContext) -> Fixture {
    let fixture = Fixture::new(cx);
    cx.update(|cx| minicode_app_core::resource::install_file_watch_invalidator(|_, _, _| {}, cx));
    fixture
}

#[gpui::test]
fn changes_visible_menus_sections_views_bulk_actions_and_commit_reach_their_targets(
    cx: &mut TestAppContext,
) {
    let fixture = fixture(cx);
    cx.update(minicode_ui::field::bind_keys);
    cx.update(minicode_ui::locator::start_locating);
    let (panel, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        ChangesPanel::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            false,
            HarnessId::new("claude"),
            window,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(280.), px(900.)));
    cx.simulate_a11y_activation();
    until(cx, "changes loaded", |cx| panel.read(cx).index.is_some());
    click_role(cx, "Button", "Branch actions");
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.menu),
        Some(MenuKind::Branch)
    );
    click_role(cx, "Button", "Branch actions");
    assert!(panel.read_with(cx, |panel, _| panel.menu.is_none()));
    click_role(cx, "Button", "Commit options");
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.menu),
        Some(MenuKind::Commit)
    );
    click_role(cx, "Button", "Commit options");
    assert!(panel.read_with(cx, |panel, _| panel.menu.is_none()));
    for side in [DiffSide::Staged, DiffSide::Unstaged] {
        let before = panel.read_with(cx, |panel, _| {
            if side == DiffSide::Staged {
                panel.staged_open
            } else {
                panel.changes_open
            }
        });
        click(cx, side_title(side));
        assert_ne!(
            panel.read_with(cx, |panel, _| if side == DiffSide::Staged {
                panel.staged_open
            } else {
                panel.changes_open
            }),
            before
        );
        click(cx, side_title(side));
        let before = panel.read_with(cx, |panel, _| panel.view);
        press(cx, &format!("changes-{}-view", side.as_str()));
        assert_ne!(panel.read_with(cx, |panel, _| panel.view), before);
    }
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&panel, move |_, event: &ChangesEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    let files = panel.read_with(cx, |panel, _| {
        panel.index.as_ref().expect("index").files.clone()
    });
    for file in &files {
        let before = events.borrow().len();
        click(cx, &file.relative);
        if file.status == GitFileStatus::Deleted {
            assert_eq!(
                events.borrow().len(),
                before,
                "deleted entries cannot open an editor"
            );
        } else {
            assert!(
                matches!(events.borrow().last(), Some(ChangesEvent::OpenFile { path, .. }) if path == &file.path)
            );
        }
    }
    for side in [DiffSide::Staged, DiffSide::Unstaged] {
        press(cx, &format!("changes-{}-open-all", side.as_str()));
        assert_eq!(
            events.borrow().last(),
            Some(&ChangesEvent::OpenAllChanges(side))
        );
    }
    press(cx, "changes-unstaged-discard-all");
    assert!(cx.pending_prompt().is_some());
    cx.simulate_prompt_answer("Cancel");
    assert!(fixture.calls("git.discardAll").is_empty());
    let faults = fixture.faults();
    let reads = fixture.calls("git.diffIndex").len();
    faults.send(serde_json::json!({ "action": "hold", "method": "git.diffIndex" }));
    press(cx, "changes-unstaged-stage-all");
    until(cx, "stage all sent", |_| {
        !fixture.calls("git.stageAll").is_empty()
    });
    until(cx, "post-stage index requested", |_| {
        fixture.calls("git.diffIndex").len() > reads
    });
    assert!(
        panel.read_with(cx, |panel, _| panel.busy.is_some()),
        "the mutation stays busy while its fresh index is held"
    );
    press(cx, "changes-unstaged-stage-all");
    assert_eq!(
        fixture.calls("git.stageAll").len(),
        1,
        "stale rows cannot stage twice"
    );
    faults.send(serde_json::json!({ "action": "release", "method": "git.diffIndex" }));
    until(cx, "stage all completed", |cx| {
        panel.read(cx).busy.is_none()
            && panel
                .read(cx)
                .index
                .as_ref()
                .is_some_and(|index| index.staged_total > 0 && index.unstaged_total == 0)
    });
    click(cx, "Generate commit message");
    until(cx, "commit context requested", |_| {
        !fixture.calls("git.stagedContext").is_empty()
    });
    until(cx, "message generation completed", |cx| {
        panel.read(cx).busy.is_none()
    });
    if cx.pending_prompt().is_some() {
        cx.simulate_prompt_answer("OK");
    }
    press(cx, "changes-staged-unstage-all");
    until(cx, "unstage all sent", |_| {
        !fixture.calls("git.unstageAll").is_empty()
    });
    until(cx, "unstage all completed", |cx| {
        panel.read(cx).busy.is_none()
            && panel
                .read(cx)
                .index
                .as_ref()
                .is_some_and(|index| index.staged_total == 0 && index.unstaged_total > 0)
    });
    press(cx, "changes-unstaged-stage-all");
    until(cx, "restaged for commit", |cx| {
        panel.read(cx).busy.is_none() && fixture.calls("git.stageAll").len() == 2
    });
    click(cx, "Commit message");
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input("Synthetic control audit commit");
    assert_eq!(
        panel.read_with(cx, |panel, cx| panel.message.read(cx).text().to_owned()),
        "Synthetic control audit commit"
    );
    click(cx, "Commit");
    until(cx, "commit sent", |_| {
        !fixture.calls("git.commit").is_empty()
    });
    assert_eq!(
        fixture.calls("git.commit")[0]["params"]["message"],
        "Synthetic control audit commit"
    );
}

#[gpui::test]
fn cancelling_commit_message_generation_sends_text_cancel_before_and_after_admission(
    cx: &mut TestAppContext,
) {
    let fixture = fixture(cx);
    let faults = fixture.faults();
    cx.update(minicode_ui::field::bind_keys);
    cx.update(minicode_ui::locator::start_locating);
    let (panel, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        ChangesPanel::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            false,
            HarnessId::new("claude"),
            window,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(280.), px(900.)));
    cx.simulate_a11y_activation();
    until(cx, "changes loaded", |cx| panel.read(cx).index.is_some());
    press(cx, "changes-unstaged-stage-all");
    until(cx, "something is staged", |cx| {
        panel.read(cx).busy.is_none()
            && panel
                .read(cx)
                .index
                .as_ref()
                .is_some_and(|index| index.staged_total > 0)
    });
    let cancels = |fixture: &Fixture| {
        fixture
            .calls("text.cancel")
            .iter()
            .map(|call| {
                call["params"]["runId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect::<Vec<_>>()
    };

    faults.send(serde_json::json!({ "action": "hold", "method": "text.run" }));
    click(cx, "Generate commit message");
    until(cx, "the run is requested", |_| {
        !fixture.calls("text.run").is_empty()
    });
    click(cx, "Cancel commit message generation");
    assert!(panel.read_with(cx, |panel, _| panel.busy.is_none()));
    assert!(cancels(&fixture).is_empty(), "no run ID before admission");
    faults.send(serde_json::json!({ "action": "release", "method": "text.run" }));
    until(cx, "the admitted run is cancelled", |_| {
        cancels(&fixture).len() == 1
    });
    assert!(!cancels(&fixture)[0].is_empty());

    faults.send(serde_json::json!({ "action": "hold", "topic": "text.run" }));
    click(cx, "Generate commit message");
    until(cx, "the second run is admitted", |_| {
        fixture.calls("text.run").len() == 2
    });
    until(cx, "the second run is followed", |cx| {
        panel
            .read(cx)
            .generating
            .as_ref()
            .is_some_and(|(_, ticket)| ticket.admitted())
    });
    click(cx, "Cancel commit message generation");
    assert_eq!(
        cancels(&fixture).len(),
        2,
        "cancelling a running generation calls text.cancel, as React's AbortSignal does"
    );
    assert_ne!(cancels(&fixture)[0], cancels(&fixture)[1]);
    faults.send(serde_json::json!({ "action": "clear", "topic": "text.run" }));
}

#[gpui::test]
fn every_changes_control_works_from_the_keyboard(cx: &mut TestAppContext) {
    use minicode_app_core::testing::keyboard::{key, press, tab_to};
    let fixture = fixture(cx);
    cx.update(minicode_ui::field::bind_keys);
    let (panel, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        ChangesPanel::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            false,
            HarnessId::new("claude"),
            window,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(280.), px(900.)));
    cx.simulate_a11y_activation();
    until(cx, "changes loaded", |cx| panel.read(cx).index.is_some());

    press(cx, "Button", "Branch actions");
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.menu),
        Some(MenuKind::Branch)
    );
    panel.update(cx, |panel, cx| panel.toggle_menu(MenuKind::Branch, cx));
    press(cx, "Button", "Changes");
    assert!(!panel.read_with(cx, |panel, _| panel.changes_open));
    key(cx, "space");
    assert!(panel.read_with(cx, |panel, _| panel.changes_open));
    let view = panel.read_with(cx, |panel, _| panel.view);
    press(cx, "Button", "View as Tree");
    assert_ne!(panel.read_with(cx, |panel, _| panel.view), view);
    press(cx, "Button", "View as List");
    assert_eq!(panel.read_with(cx, |panel, _| panel.view), view);

    let file = panel.read_with(cx, |panel, _| {
        panel
            .index
            .as_ref()
            .expect("index")
            .files
            .iter()
            .find(|file| file.unstaged && file.status != GitFileStatus::Deleted)
            .expect("an unstaged file")
            .relative
            .clone()
    });
    tab_to(cx, "Button", &file);
    cx.update(|window, cx| window.focus_next(cx));
    cx.update(|window, cx| window.focus_next(cx));
    assert_eq!(
        minicode_app_core::testing::keyboard::focused(cx).map(|control| control.name),
        Some("Stage changes".to_owned()),
        "focusing the row reveals its actions, as React's focus-within does"
    );
    key(cx, "enter");
    until(cx, "the file is staged", |_| {
        !fixture.calls("git.stageFile").is_empty()
    });
    until(cx, "staging settles", |cx| panel.read(cx).busy.is_none());
    press(cx, "Button", "Unstage all changes");
    until(cx, "unstage all sent", |_| {
        !fixture.calls("git.unstageAll").is_empty()
    });
    until(cx, "unstage all settles", |cx| {
        panel.read(cx).busy.is_none()
    });
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&panel, move |_, event: &ChangesEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    press(cx, "Button", "Open all changes");
    assert_eq!(
        events.borrow().last(),
        Some(&ChangesEvent::OpenAllChanges(DiffSide::Unstaged))
    );
    press(cx, "Button", "Generate commit message");
    until(cx, "generation sent", |_| {
        !fixture.calls("text.run").is_empty()
    });
    until(cx, "generation finishes", |cx| {
        panel.read(cx).generating.is_none()
    });

    press(cx, "Button", "Stage all changes");
    until(cx, "stage all sent", |_| {
        !fixture.calls("git.stageAll").is_empty()
    });
    until(cx, "stage all settles", |cx| panel.read(cx).busy.is_none());
    press(cx, "Button", "Staged Changes");
    assert!(!panel.read_with(cx, |panel, _| panel.staged_open));
    key(cx, "enter");
    press(cx, "Button", "Commit options");
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.menu),
        Some(MenuKind::Commit)
    );
    panel.update(cx, |panel, cx| panel.toggle_menu(MenuKind::Commit, cx));
    panel.update(cx, |panel, cx| {
        panel
            .message
            .update(cx, |field, cx| field.set_text("Keyboard commit", cx))
    });
    press(cx, "Button", "Commit");
    until(cx, "commit sent", |_| {
        !fixture.calls("git.commit").is_empty()
    });
}

#[gpui::test]
fn a_long_change_list_pages_down_from_its_scrollbar(cx: &mut TestAppContext) {
    let fixture = fixture(cx);
    let (panel, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        ChangesPanel::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            false,
            HarnessId::new("claude"),
            window,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(280.), px(260.)));
    until(cx, "changes loaded", |cx| panel.read(cx).index.is_some());
    minicode_app_core::testing::scrolling::page_down_at_the_windows_right_edge(cx);
    assert!(
        panel.read_with(cx, |panel, _| panel
            .list
            .state()
            .logical_scroll_top()
            .item_ix
            > 0),
        "a press below the thumb scrolls a page, as React's overflow-y-auto list does"
    );
}

#[gpui::test]
fn a_new_changes_panel_keeps_the_view_sections_and_folders_the_last_one_chose(
    cx: &mut TestAppContext,
) {
    let fixture = fixture(cx);
    let open = |cx: &mut TestAppContext| {
        let machine = fixture.machine.clone();
        cx.add_window_view(move |window, cx| {
            ChangesPanel::new(
                machine,
                "/Users/demo/code/minicode".into(),
                false,
                HarnessId::new("claude"),
                window,
                cx,
            )
        })
        .0
    };
    let first = open(cx);
    first.update(cx, |panel, cx| {
        panel.toggle_view(cx);
        panel.toggle_section(DiffSide::Staged, cx);
        panel.toggle_dir(DiffSide::Unstaged, "src", cx);
    });
    let chosen = first.read_with(cx, |panel, _| {
        (
            panel.view,
            panel.staged_open,
            panel.changes_open,
            panel.collapsed.clone(),
        )
    });
    let second = open(cx);
    assert_eq!(
        second.read_with(cx, |panel, _| (
            panel.view,
            panel.staged_open,
            panel.changes_open,
            panel.collapsed.clone(),
        )),
        chosen,
        "React keeps changesView, stagedOpen, changesOpen and collapsedDirs at module scope"
    );
    assert_eq!(chosen.0, ChangesView::Tree);
    assert!(!chosen.1);
}

#[gpui::test]
fn an_unchanged_refresh_leaves_the_change_list_where_it_was_scrolled(cx: &mut TestAppContext) {
    let fixture = fixture(cx);
    let (panel, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        ChangesPanel::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            false,
            HarnessId::new("claude"),
            window,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(280.), px(260.)));
    until(cx, "changes loaded", |cx| panel.read(cx).index.is_some());
    minicode_app_core::testing::scrolling::page_down_at_the_windows_right_edge(cx);
    let scrolled = panel.read_with(cx, |panel, _| panel.list.state().logical_scroll_top());
    assert!(scrolled.item_ix > 0, "the list scrolled a page");
    panel.update(cx, |panel, cx| panel.rebuild(cx));
    cx.run_until_parked();
    let after = panel.read_with(cx, |panel, _| panel.list.state().logical_scroll_top());
    assert_eq!(
        (after.item_ix, after.offset_in_item),
        (scrolled.item_ix, scrolled.offset_in_item),
        "a refresh with the same changes keeps the list where it was"
    );
}
