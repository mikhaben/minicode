use super::*;
use gpui::{FocusHandle, InteractiveElement, TestAppContext, VisualTestContext};
use minicode_app_core::background::{Progress, State};
use minicode_app_core::testing::{MachineFixture as Fixture, until};

fn shown(background: &Background) -> Vec<(String, State, usize)> {
    background
        .shown()
        .map(|(_, work)| (work.title.to_string(), work.state, work.refusals.len()))
        .collect()
}

struct EmptyPicker;

impl Render for EmptyPicker {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn stub_picker(initial: String, _: PickProject, cx: &mut App) -> WorktreePicker {
    let view = cx.new(|_| EmptyPicker).into();
    let cwd = Rc::new(std::cell::RefCell::new(initial));
    let set_cwd_slot = cwd.clone();
    WorktreePicker {
        view,
        set_projects: Rc::new(|_, _| {}),
        set_cwd: Rc::new(move |next, _| *set_cwd_slot.borrow_mut() = next),
        display_label: Rc::new(move |_| {
            minicode_app_client::rules::paths::project_name(&cwd.borrow()).to_owned()
        }),
    }
}

struct Host {
    page: Entity<WorktreesPage>,
    focus: FocusHandle,
}

#[gpui::test]
fn worktree_creation_time_is_on_the_right_and_unknown_times_have_no_placeholder(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let page = cx.new(|cx| {
        WorktreesPage::new(
            fixture.machine.clone(),
            String::new(),
            true,
            stub_picker,
            cx,
        )
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Host {
            page: page.clone(),
            focus: cx.focus_handle(),
        }
    });
    cx.simulate_resize(gpui::size(px(1200.), px(1500.)));
    until(cx, "worktrees loaded", |cx| page.read(cx).data.is_some());
    page.update(cx, |page, cx| {
        page.data
            .as_mut()
            .expect("worktrees loaded")
            .worktrees
            .truncate(1);
        let tree = &mut page.data.as_mut().expect("worktrees loaded").worktrees[0];
        tree.is_main = false;
        tree.created_at = Some(jiff::Timestamp::now().as_millisecond() - 300_000);
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    let bounds = cx
        .debug_bounds("worktree-created-time")
        .expect("known creation time is rendered");
    assert!(
        bounds.origin.x > px(600.),
        "time belongs on the row's right"
    );
    page.update(cx, |page, cx| {
        page.data.as_mut().expect("worktrees loaded").worktrees[0].created_at = None;
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("worktree-created-time").is_none(),
        "unknown time has no placeholder"
    );
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(minicode_ui::focus::traverse)
            .child(self.page.clone())
    }
}

fn key(cx: &mut VisualTestContext, key: &str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(key).expect("valid key"),
    });
    cx.run_until_parked();
}

fn reach(cx: &mut VisualTestContext, label: &str) {
    for _ in 0..20 {
        key(cx, "tab");
        minicode_launch::testing::render_frame(cx);
        if cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .and_then(|tree| tree.focused())
                .is_some_and(|control| control.name == label)
        }) {
            return;
        }
    }
    panic!("Tab must reach {label} in the worktree controls");
}

#[gpui::test]
fn keyboard_create_refresh_delete_and_cancel_reach_the_real_worktree_actions(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let page = cx.new(|cx| {
        WorktreesPage::new(
            fixture.machine.clone(),
            String::new(),
            true,
            stub_picker,
            cx,
        )
    });
    let (host, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Host {
            page: page.clone(),
            focus: cx.focus_handle(),
        }
    });
    cx.simulate_resize(gpui::size(px(1200.), px(1500.)));
    cx.simulate_a11y_activation();
    until(cx, "worktrees loaded", |cx| page.read(cx).data.is_some());
    cx.update(|window, cx| host.read(cx).focus.clone().focus(window, cx));
    reach(cx, "Create worktree");
    key(cx, "enter");
    assert!(page.read_with(cx, |page, _| page.creating.is_some()));
    reach(cx, "Cancel");
    key(cx, "enter");
    assert!(page.read_with(cx, |page, _| page.creating.is_none()));
    cx.update(|window, cx| host.read(cx).focus.clone().focus(window, cx));
    let before = fixture.calls("worktrees.list").len();
    reach(cx, "Refresh worktrees");
    key(cx, "enter");
    until(cx, "refresh routed", |_| {
        fixture.calls("worktrees.list").len() > before
    });
    until(cx, "worktrees reloaded", |cx| page.read(cx).data.is_some());
    page.update(cx, |page, cx| {
        page.data
            .as_mut()
            .expect("loaded worktrees")
            .worktrees
            .push(Worktree {
                path: "/synthetic/keyboard-tree".into(),
                branch: Some("keyboard-tree".into()),
                head: "synthetic".into(),
                is_main: false,
                locked: false,
                prunable: false,
                missing: false,
                dirty: Some(false),
                unpushed: Some(0),
                landed: Some(true),
                created_at: None,
                removal_identity: None,
                session_ids: Vec::new(),
            });
        cx.notify();
    });
    cx.update(|window, cx| host.read(cx).focus.clone().focus(window, cx));
    reach(cx, "Delete keyboard-tree");
    key(cx, "enter");
    assert!(page.read_with(cx, |page, _| page.deleting.is_some()));
    reach(cx, "Cancel");
    key(cx, "enter");
    assert!(page.read_with(cx, |page, _| page.deleting.is_none()));
}

#[gpui::test]
fn a_non_git_project_explains_how_to_recover_and_a_git_project_still_loads(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let _preflight = cx.update(|cx| {
        fixture.machine.machines.update(cx, |machines, cx| {
            machines.on_client_request::<minicode_connection::minicode_protocol::worktrees::EditorPreflight>(
                fixture.machine.id.clone(),
                |_, _, _| {
                    gpui::Task::ready(Ok(
                        minicode_connection::minicode_protocol::worktrees::EditorPreflightResult {
                            blockers: Vec::new(),
                        },
                    ))
                },
                cx,
            )
        })
    });
    let faults = fixture.faults();
    let projects = faults.call::<ProjectsList>(ProjectsListParams { app: None });
    let non_git = projects
        .iter()
        .find(|project| project.id == "project-notes")
        .expect("non-Git fixture");
    let page = cx.new(|cx| {
        WorktreesPage::new(
            fixture.machine.clone(),
            non_git.cwd.clone(),
            true,
            stub_picker,
            cx,
        )
    });
    until(cx, "non-Git project finished loading", |cx| {
        page.read(cx).load_error().is_some()
    });
    let error = page.read_with(cx, |page, _| {
        page.load_error().unwrap_or_default().to_owned()
    });
    assert_eq!(
        error,
        "No Git repository in this folder. Choose a Git project using the project picker."
    );
    let repository = projects
        .iter()
        .find(|project| project.id != non_git.id)
        .expect("Git fixture");
    page.update(cx, |page, cx| {
        page.select_project(repository.cwd.clone(), cx)
    });
    until(cx, "repository loaded", |cx| page.read(cx).data().is_some());
    assert!(page.read_with(cx, |page, _| page.load_error().is_none()));
}

#[gpui::test]
fn remove_all_revalidates_approved_worktrees_across_pages_and_reports_partial_removal(
    cx: &mut TestAppContext,
) {
    use minicode_app_core::testing::controls::press;
    use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
    use minicode_connection::minicode_protocol::worktrees::{
        WorktreesCreate, WorktreesCreateParams,
    };

    let fixture = Fixture::new(cx);
    let background = cx.update(Background::shared);
    let _preflight = cx.update(|cx| {
        fixture.machine.machines.update(cx, |machines, cx| {
            machines.on_client_request::<minicode_connection::minicode_protocol::worktrees::EditorPreflight>(
                fixture.machine.id.clone(),
                |_, _, _| {
                    gpui::Task::ready(Ok(
                        minicode_connection::minicode_protocol::worktrees::EditorPreflightResult {
                            blockers: Vec::new(),
                        },
                    ))
                },
                cx,
            )
        })
    });
    let faults = fixture.faults();
    let projects = faults.call::<ProjectsList>(ProjectsListParams { app: None });
    let atlas = projects
        .iter()
        .find(|project| project.id == "project-atlas")
        .expect("Git fixture");
    let other = projects
        .iter()
        .find(|project| project.id == "project-minicode")
        .expect("other project");
    let create = |project: &str, branch: String| {
        faults
            .call::<WorktreesCreate>(WorktreesCreateParams {
                project_id: project.into(),
                branch,
                ..Default::default()
            })
            .worktree
    };
    let other_tree = create(&other.id, "keep-other-project".into());
    let trees = (1..=6)
        .map(|number| create(&atlas.id, format!("bulk-{number}")))
        .collect::<Vec<_>>();
    let page = cx.new(|cx| {
        WorktreesPage::new(
            fixture.machine.clone(),
            atlas.cwd.clone(),
            true,
            stub_picker,
            cx,
        )
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Host {
            page: page.clone(),
            focus: cx.focus_handle(),
        }
    });
    cx.simulate_resize(gpui::size(px(1200.), px(1500.)));
    until(cx, "six auxiliary worktrees", |cx| {
        page.read(cx)
            .data()
            .is_some_and(|list| list.worktrees.len() == 7)
    });
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("worktree-delete-bulk-6").is_none());
    press(cx, "worktrees-pages-next");
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("worktree-delete-bulk-6").is_some());

    press(cx, "worktrees-remove-all");
    press(cx, "worktrees-remove-all-cancel");
    assert!(fixture.calls("worktrees.removeReviewed").is_empty());
    press(cx, "worktrees-remove-all");
    faults.call::<FilesWriteText>(WriteTextParams {
        path: format!("{}/new-local-file", trees[1].path),
        content: "Keep unsaved work on disk".into(),
        expected: None,
    });
    faults.send(serde_json::json!({
        "action": "fail", "method": "worktrees.removeReviewed", "times": 1,
        "error": minicode_app_core::testing::support::mock_fault::wire_error("forbidden", "Permission denied")
    }));
    press(cx, "worktrees-remove-all-confirm");
    page.read_with(cx, |page, cx| {
        assert!(page.bulk.is_none(), "the window closes while removal runs");
        assert!(page.removing(&trees[5], cx));
        assert!(!page.bulk_eligible(&trees[5], cx));
    });
    assert_eq!(
        background.read_with(cx, |background, _| shown(background)),
        [("Removing worktrees".to_owned(), State::Running, 0)]
    );
    background.read_with(cx, |background, _| {
        let (_, work) = background.shown().next().expect("the running removal");
        assert_eq!(work.progress, Progress::Counted { done: 0, total: 6 });
    });
    until(cx, "remaining worktrees are loaded", |cx| {
        !shown(background.read(cx))
            .iter()
            .any(|(_, state, _)| matches!(state, State::Running))
            && page
                .read(cx)
                .data()
                .is_some_and(|list| list.worktrees.len() == 3)
    });
    let calls = fixture.calls("worktrees.removeReviewed");
    assert_eq!(calls.len(), 5);
    assert!(calls.iter().all(|call| {
        call["params"]["projectId"] == atlas.id
            && call["params"]["review"]["kind"] == "clean"
            && call["params"]["review"]["identity"].is_string()
            && call["params"]["path"] != trees[1].path
    }));
    assert!(fixture.calls("sessions.delete").is_empty());
    assert_eq!(page.read_with(cx, |page, _| page.page), 0);
    page.read_with(cx, |page, _| {
        let list = page.data().expect("remaining rows");
        assert!(list.worktrees.iter().any(|tree| tree.path == trees[0].path));
        assert!(list.worktrees.iter().any(|tree| tree.path == trees[1].path));
    });
    let other_list = faults.call::<WorktreesList>(WorktreesListParams {
        project_id: other.id.clone(),
        app: None,
    });
    assert!(
        other_list
            .worktrees
            .iter()
            .any(|tree| tree.path == other_tree.path)
    );
    assert_eq!(
        background.read_with(cx, |background, _| shown(background)),
        [("Removed 4 of 6 worktrees".to_owned(), State::Done, 2)]
    );
}

#[gpui::test]
fn stopping_a_bulk_removal_keeps_the_worktrees_it_has_not_reached(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::worktrees::{
        WorktreesCreate, WorktreesCreateParams,
    };
    let fixture = Fixture::new(cx);
    let background = cx.update(Background::shared);
    let faults = fixture.faults();
    let atlas = faults
        .call::<ProjectsList>(ProjectsListParams { app: None })
        .into_iter()
        .find(|project| project.id == "project-atlas")
        .expect("Git fixture");
    for number in 1..=3 {
        faults.call::<WorktreesCreate>(WorktreesCreateParams {
            project_id: atlas.id.clone(),
            branch: format!("stop-{number}"),
            ..Default::default()
        });
    }
    let page = cx.new(|cx| {
        WorktreesPage::new(
            fixture.machine.clone(),
            atlas.cwd.clone(),
            true,
            stub_picker,
            cx,
        )
    });
    until(cx, "three auxiliary worktrees", |cx| {
        page.read(cx)
            .data()
            .is_some_and(|list| list.worktrees.len() == 4)
    });
    page.update(cx, |page, cx| {
        page.start_bulk(cx);
        page.confirm_bulk(cx);
    });
    drop(page);
    cx.update(|cx| {
        let (id, _) = background
            .read(cx)
            .shown()
            .next()
            .expect("removal outlives its page");
        background::stop(id, cx);
    });
    until(cx, "the removal stops", |cx| {
        shown(background.read(cx))
            .iter()
            .all(|(_, state, _)| !matches!(state, State::Running))
    });
    assert_eq!(
        background.read_with(cx, |background, _| shown(background))[0].0,
        "Removed 0 of 3 worktrees"
    );
    assert!(fixture.calls("worktrees.removeReviewed").is_empty());
}

#[gpui::test]
fn closing_the_create_window_keeps_creating_and_tells_how_it_ended(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let background = cx.update(Background::shared);
    cx.update(minicode_ui::field::bind_keys);
    let cwd = "/Users/demo/code/minicode".to_owned();
    let (dialog, cx) = cx.add_window_view(|window, cx| {
        CreateWorktree::new(fixture.machine.clone(), cwd.clone(), cwd, None, window, cx)
    });
    let cancelled = Rc::new(std::cell::Cell::new(false));
    let seen = cancelled.clone();
    let events = cx.update(|_, cx| {
        cx.subscribe(&dialog, move |_, event, _| {
            seen.set(matches!(event, CreateWorktreeEvent::Cancelled));
        })
    });
    dialog.update(cx, |dialog, cx| {
        dialog.set_name("mc/in-background", cx);
        dialog.confirm(cx);
        dialog.cancel(cx);
    });
    assert!(cancelled.get(), "a busy window closes");
    drop(events);
    assert!(
        background
            .read_with(cx, |background, _| shown(background))
            .is_empty()
    );
    let window = cx.windows()[0];
    drop(dialog);
    cx.update_window(window, |_, window, _| window.remove_window())
        .expect("the window closes");
    cx.run_until_parked();
    until(cx, "the notice names the new worktree", |cx| {
        shown(background.read(cx))
            .first()
            .is_some_and(|(title, state, _)| {
                title == "Created worktree mc/in-background" && *state == State::Done
            })
    });
    assert_eq!(fixture.calls("worktrees.create").len(), 1);
}
