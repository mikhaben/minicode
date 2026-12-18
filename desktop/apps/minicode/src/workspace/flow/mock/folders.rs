use super::*;

const REACT_DEMO_DRIVE: [&str; 8] = [
    "session-2",
    "session-3",
    "session-4",
    "session-5",
    "session-6",
    "session-7",
    "session-8",
    "session-rich",
];

#[gpui::test]
fn guarded_folder_order_refreshes_after_conflict_and_never_falls_back(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::history::{FoldersAssign, FoldersAssignParams};
    use serde_json::json;

    use crate::support::mock_fault::{FaultControl, wire_error};

    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let faults = FaultControl::open(runtime.handle(), &server);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let (_, _, project) = flow.folder_header(REVIEW);
    let snapshot = |workspace: &Workspace| {
        let owner = workspace
            .sessions
            .projects()
            .iter()
            .find(|owner| owner.id == project)?;
        let members = &owner
            .folders
            .iter()
            .find(|folder| folder.id == REVIEW)?
            .session_ids;
        Some((owner.confirmed_folder_revision()?, members.clone()))
    };
    let (revision, old_members) =
        flow.until("confirmed folder", |workspace, _| snapshot(workspace));
    let reversed = |members: &[String]| members.iter().rev().cloned().collect::<Vec<_>>();
    flow.call::<FoldersAssign>(FoldersAssignParams {
        project_id: project.clone(),
        session_id: "session-3".into(),
        folder_id: Some(REVIEW.into()),
        sort: None,
        app: None,
    });
    flow.sent.frames.lock().expect("sent frames").clear();
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.save_folder_order(&project, REVIEW, reversed(&old_members), revision, cx);
    });
    let changed = format!("folder-order-changed-{project}");
    flow.until("folder revision conflict", |workspace, cx| {
        workspace
            .cards
            .action_keys(cx)
            .contains(&changed)
            .then_some(())
    });
    let (latest, members) = flow.until("current folders after conflict", |workspace, _| {
        let (seen, members) = snapshot(workspace)?;
        (seen > revision).then_some((seen, members))
    });
    assert!(members.iter().any(|id| id == "session-3"));
    faults.send(json!({
        "action": "fail", "method": "folders.reorder", "times": 1,
        "error": wire_error("not_found", "folders.reorder is unavailable")
    }));
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.save_folder_order(&project, REVIEW, reversed(&members), latest, cx);
    });
    let refused = format!("save-folders-{project}");
    flow.until("older daemon refusal", |workspace, cx| {
        workspace
            .cards
            .action_keys(cx)
            .contains(&refused)
            .then_some(())
    });
    let folders = flow.daemon_folders(&project);
    assert_eq!(
        folders
            .iter()
            .find(|folder| folder.id == REVIEW)
            .expect("Review folder")
            .session_ids,
        members
    );
    let frames = flow.sent.frames.lock().expect("sent frames");
    let methods = frames
        .iter()
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
        .filter(|frame| frame["t"] == "req")
        .filter(|frame| {
            frame["method"]
                .as_str()
                .is_some_and(|method| method.starts_with("folders."))
        })
        .collect::<Vec<_>>();
    assert_eq!(methods.len(), 2, "{methods:?}");
    for (request, (revision, desired)) in methods.iter().zip([
        (revision, reversed(&old_members)),
        (latest, reversed(&members)),
    ]) {
        assert_eq!(request["method"], "folders.reorder");
        assert_eq!(
            request["params"],
            json!({
                "projectId": project, "folderId": REVIEW,
                "expectedRevision": revision, "sessionIds": desired
            })
        );
    }
    drop(frames);
    let desired = reversed(&members);
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.save_folder_order(&project, REVIEW, desired.clone(), latest, cx);
    });
    flow.until("confirmed reordered folder", |workspace, _| {
        let (seen, ordered) = snapshot(workspace)?;
        (seen > latest && ordered == desired).then_some(())
    });
}

#[gpui::test]
fn dropping_a_plain_session_onto_another_creates_a_folder_on_the_daemon(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};
    use minicode_app_client::rules::navigator::SessionSort;

    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    let (from_key, to_key, project_id) =
        flow.until("two plain sessions in one project group", |workspace, _| {
            workspace.rail_items.windows(2).find_map(|pair| {
                let [from, to] = pair else { return None };
                let (RailKey::Session { id, section }, RailKey::Session { section: other, .. }) =
                    (&from.key, &to.key)
                else {
                    return None;
                };
                (section.starts_with("project:") && section == other).then(|| {
                    (
                        from.key.clone(),
                        to.key.clone(),
                        workspace
                            .menu_project(std::slice::from_ref(id))
                            .expect("project")
                            .id
                            .clone(),
                    )
                })
            })
        });
    flow.cx.run_until_parked();
    let from = flow
        .cx
        .debug_bounds(rail::selector(&from_key).leak())
        .expect("source drawn")
        .center();
    let to = flow
        .cx
        .debug_bounds(rail::selector(&to_key).leak())
        .expect("target drawn")
        .center();
    let command = Modifiers::command();
    flow.cx
        .simulate_mouse_down(from, MouseButton::Left, command);
    flow.cx
        .simulate_mouse_move(from + point(px(0.), px(6.)), MouseButton::Left, command);
    flow.cx.run_until_parked();
    flow.cx.simulate_mouse_move(to, MouseButton::Left, command);
    flow.cx.run_until_parked();
    flow.cx.simulate_mouse_move(to, MouseButton::Left, command);
    flow.cx.run_until_parked();
    let RailKey::Session { id: target, .. } = &to_key else {
        unreachable!("target session")
    };
    assert_eq!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.dragging.over()),
        Some(crate::workspace::folders::ListDrop::Session(target.clone())),
        "with the key held the session under the pointer is the folder target"
    );
    flow.cx.simulate_mouse_up(to, MouseButton::Left, command);
    flow.until_sent_as("folders.upsert", crate::workspace::folders::NEW_FOLDER);
    let ids = [&from_key, &to_key].map(|key| match key {
        RailKey::Session { id, .. } => unscoped(id).1,
        _ => unreachable!("session key"),
    });
    let folders = flow.daemon_folders(&project_id);
    assert!(
        folders
            .iter()
            .any(|folder| ids.iter().all(|id| folder.session_ids.contains(id))),
        "{folders:?}"
    );
    assert!(flow.problems().is_empty());
}

#[gpui::test]
fn the_demo_drive_cycles_the_sessions_reacts_drive_cycles(cx: &mut TestAppContext) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let mut cycled = flow.until(
        "the rail lists eight sessions on this Mac",
        |workspace, _| {
            let rows = workspace.drive_rows();
            (rows.len() >= REACT_DEMO_DRIVE.len()).then(|| {
                rows.into_iter()
                    .take(REACT_DEMO_DRIVE.len())
                    .map(|row| row.id)
                    .collect::<Vec<_>>()
            })
        },
    );
    cycled.sort();
    assert_eq!(cycled, REACT_DEMO_DRIVE);
}

#[gpui::test]
fn the_demo_folders_fold_rename_and_ungroup_through_the_daemon(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let (key, place, project_id) = flow.folder_header(REVIEW);

    flow.workspace
        .update(flow.cx, |workspace, cx| workspace.toggle_section(&key, cx));
    flow.until_sent_as("folders.upsert", REVIEW);
    let folded = flow.daemon_folders(&project_id);
    assert!(
        folded
            .iter()
            .any(|folder| folder.id == REVIEW && folder.collapsed)
    );

    let field = |flow: &mut Flow| {
        flow.workspace.read_with(flow.cx, |workspace, _| {
            workspace
                .renaming
                .as_ref()
                .expect("a folder being renamed")
                .field
                .clone()
        })
    };
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.start_rename(&place, REVIEW, window, cx)
    });
    let renamed = field(&mut flow);
    renamed.update(flow.cx, |field, cx| field.set_text("Not this", cx));
    flow.cx.simulate_keystrokes("escape");
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.renaming.is_none())
    );

    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.start_rename(&place, REVIEW, window, cx)
    });
    let renamed = field(&mut flow);
    renamed.update(flow.cx, |field, cx| field.set_text("  Reviewed ", cx));
    flow.cx.simulate_keystrokes("enter");
    flow.until_sent_as("folders.upsert", "Reviewed");
    let names = flow
        .daemon_folders(&project_id)
        .into_iter()
        .map(|folder| folder.name)
        .collect::<Vec<_>>();
    assert!(names.contains(&"Reviewed".to_owned()), "{names:?}");
    assert!(!names.iter().any(|name| name == "Not this"), "{names:?}");

    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_folder_color(&place, REVIEW, 4, cx)
    });
    flow.until_sent_with("\"folders.upsert\"", &[REVIEW, "\"colorIndex\":4"]);
    let coloured = flow.daemon_folders(&project_id);
    assert!(
        coloured
            .iter()
            .any(|folder| folder.id == REVIEW && folder.color_index == Some(4)),
        "{coloured:?}"
    );
    flow.until("the Review header is tinted and marked", |workspace, _| {
        workspace
            .rail_items
            .iter()
            .find_map(|item| match &item.item {
                Item::Header {
                    kind:
                        rail::SectionKind::Folder {
                            folder_id,
                            mark: Some(_),
                            ..
                        },
                    ..
                } if folder_id == REVIEW && item.tint == Some(Paint::Palette(4)) => Some(()),
                _ => None,
            })
    });

    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.ungroup_folder(&place, ACTIVE, cx)
    });
    flow.until_sent_as("folders.delete", ACTIVE);
    let left = flow.daemon_folders(&project_id);
    assert!(!left.iter().any(|folder| folder.id == ACTIVE), "{left:?}");
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn dragging_files_a_session_in_another_folder_and_reorders_folders_on_the_daemon(
    cx: &mut TestAppContext,
) {
    use gpui::{Modifiers, MouseButton, point, px};
    use minicode_app_client::rules::navigator::SessionSort;

    use crate::workspace::folders::ListDrop;

    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    let (header, _, project_id) = flow.folder_header(REVIEW);
    let none = Modifiers::none();
    let (active, _, _) = flow.folder_header(ACTIVE);
    let (review, _, _) = flow.folder_header(REVIEW);
    let header_at = |flow: &mut Flow, key: &str| {
        flow.cx
            .debug_bounds(rail::selector(&RailKey::Header(key.to_owned())).leak())
            .expect("a folder header is drawn")
    };
    let first_is_review = header_at(&mut flow, &review).top() < header_at(&mut flow, &active).top();
    let (moving, past) = match first_is_review {
        true => (review, active.clone()),
        false => (active.clone(), review),
    };
    let from = header_at(&mut flow, &moving).center();
    let below = header_at(&mut flow, &past).bottom() + px(2.);
    let to = point(from.x, below);
    flow.cx.simulate_mouse_down(from, MouseButton::Left, none);
    flow.cx
        .simulate_mouse_move(from + point(px(0.), px(6.)), MouseButton::Left, none);
    flow.cx.simulate_mouse_move(to, MouseButton::Left, none);
    flow.cx.simulate_mouse_up(to, MouseButton::Left, none);
    flow.cx
        .executor()
        .advance_clock(minicode_ui::reorder::MAKE_ROOM.duration);
    flow.cx.update(|window, cx| window.simulate_next_frame(cx));
    let moved_id = if first_is_review { REVIEW } else { ACTIVE };
    flow.until_sent_with("\"folders.upsert\"", &[moved_id, "\"sort\":1"]);
    let order = flow
        .daemon_folders(&project_id)
        .into_iter()
        .filter(|folder| folder.id == REVIEW || folder.id == ACTIVE)
        .map(|folder| (folder.id, folder.sort))
        .collect::<Vec<_>>();
    assert!(order.contains(&(moved_id.to_owned(), 1)), "{order:?}");
    let card = flow.until(
        "a session of the Review project outside it",
        |workspace, _| {
            workspace
                .rail_items
                .iter()
                .find_map(|item| match (&item.key, &item.item) {
                    (RailKey::Session { section, id }, Item::Session(_))
                        if *section != header
                            && !workspace.is_reminders(section)
                            && workspace
                                .menu_project(std::slice::from_ref(id))
                                .is_some_and(|project| project.id == project_id) =>
                    {
                        Some(item.key.clone())
                    }
                    _ => None,
                })
        },
    );
    let RailKey::Session { id: dragged, .. } = &card else {
        unreachable!("a session key")
    };
    let from = flow
        .cx
        .debug_bounds(rail::selector(&card).leak())
        .expect("the session is drawn")
        .center();
    let to = flow
        .cx
        .debug_bounds(rail::selector(&RailKey::Header(header.clone())).leak())
        .expect("the Review header is drawn")
        .center();
    let command = Modifiers::command();
    flow.cx
        .simulate_mouse_down(from, MouseButton::Left, command);
    flow.cx
        .simulate_mouse_move(from + point(px(0.), px(6.)), MouseButton::Left, command);
    flow.cx.simulate_mouse_move(to, MouseButton::Left, command);
    flow.cx.simulate_mouse_move(to, MouseButton::Left, command);
    let over = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.dragging.over());
    assert_eq!(over, Some(ListDrop::Folder(REVIEW.into())));
    flow.cx.simulate_mouse_up(to, MouseButton::Left, command);
    flow.until_sent_with("\"folders.assign\"", &[REVIEW]);
    let filed = flow.daemon_folders(&project_id);
    let raw = unscoped(dragged).1;
    assert!(
        filed
            .iter()
            .any(|folder| folder.id == REVIEW && folder.session_ids.contains(&raw)),
        "{filed:?}"
    );

    assert_eq!(flow.problems(), Vec::<String>::new());
}
