use gpui::{KeyUpEvent, Keystroke, Modifiers, PlatformTextSystem, TestDispatcher, point, px};
use minicode_app_client::rules::inbox_start::linked_work_item;
use minicode_app_client::rules::session_list::RowIndicatorKind;
use minicode_connection::minicode_protocol::inbox::InboxKind;
use minicode_ui::a11y::Tree;
use minicode_ui::locator::{Find, find, located, start_locating};

use super::journeys::{demo_flow, shown_ids};
use super::*;
use crate::support::mock_fault::{FaultControl, wire_error};

fn frame(flow: &mut Flow) {
    flow.cx.update(|window, cx| {
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
        window.simulate_next_frame(cx);
    });
    flow.cx.run_until_parked();
}

fn age_glyphs(flow: &mut Flow, selector: &'static str) -> usize {
    let bounds = flow
        .cx
        .debug_bounds(selector)
        .expect("the age slot is drawn");
    glyphs_in(flow, bounds)
}

fn glyphs_in(flow: &mut Flow, bounds: gpui::Bounds<gpui::Pixels>) -> usize {
    flow.cx.update(|window, _| {
        window
            .painted_glyph_bounds()
            .iter()
            .filter(|glyph| {
                let center = glyph.center();
                let scale = window.scale_factor();
                bounds.contains(&point(px(center.x.0 / scale), px(center.y.0 / scale)))
            })
            .count()
    })
}

fn inter_context() -> TestAppContext {
    let text = gpui_apple::AppleTextSystem::new();
    text.add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/ui/tests/fixtures/inter-latin-opsz-normal.ttf"
    )))])
    .expect("the rendered row uses the shared Inter test font");
    TestAppContext::build_with_text_system(TestDispatcher::new(0), None, Arc::new(text))
}

fn idle_rows(flow: &mut Flow) -> Vec<(String, String, bool)> {
    flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .filter_map(|item| match &item.item {
                Item::Session(card) if card.indicator.kind == RowIndicatorKind::Time => Some((
                    rail::selector(&item.key),
                    card.id.clone(),
                    card.linked.is_some() || card.branch.is_some() || card.automation,
                )),
                _ => None,
            })
            .collect()
    })
}

fn drawn_archive(flow: &mut Flow, selector: &str) -> Option<gpui::Bounds<gpui::Pixels>> {
    flow.cx.read(|cx| {
        find(located(cx), &Find::Id(format!("{selector}-archive")), None).map(|found| found.bounds)
    })
}

#[test]
fn every_archive_button_centers_on_its_rows_title_line() {
    let mut context = inter_context();
    let cx = &mut context;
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
    flow.cx.update(|_, cx| start_locating(cx));
    flow.first_idle();
    frame(&mut flow);
    let linked_row = idle_rows(&mut flow)
        .into_iter()
        .find(|(selector, id, _)| {
            unscoped(id).0.is_none() && drawn_archive(&mut flow, selector).is_some()
        })
        .map(|(_, id, _)| id)
        .expect("the demo rail draws a local idle row");
    let item = super::inbox_activity::snapshot_item(&mut flow, InboxKind::Pr);
    let linked = linked_work_item(&item).expect("a GitHub PR links");
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_linked_work_item(&linked_row, Some(linked), cx)
    });
    flow.until("the linked row grows its second line", |workspace, _| {
        workspace
            .rail_items
            .iter()
            .any(|item| matches!(&item.item, Item::Session(card) if card.id == linked_row && card.linked.is_some()))
            .then_some(())
    });
    frame(&mut flow);
    let mut measured = Vec::new();
    let mut misaligned = Vec::new();
    for (selector, _, footer) in idle_rows(&mut flow) {
        let Some(button) = drawn_archive(&mut flow, &selector) else {
            continue;
        };
        let title_selector: &'static str = format!("{selector}-title").leak();
        let title = flow
            .cx
            .debug_bounds(title_selector)
            .unwrap_or_else(|| panic!("{selector} draws its title"));
        let offset = button.center().y - title.center().y;
        if offset.abs() > px(0.5) {
            misaligned.push(format!(
                "{selector}: Archive centre {:?}, title centre {:?}, off by {offset:?}",
                button.center().y,
                title.center().y
            ));
        }
        measured.push(footer);
    }
    assert!(
        misaligned.is_empty(),
        "Archive must sit on its row title's vertical centre:\n{}",
        misaligned.join("\n")
    );
    assert!(
        measured.iter().filter(|footer| !**footer).count() > 1 && measured.contains(&true),
        "idle rows with and without a second line are measured, second lines: {measured:?}"
    );
}

#[test]
fn an_idle_rows_age_yields_to_archive_on_hover_and_keyboard_focus_without_opening_it() {
    archive_from_idle_row(false);
}

#[test]
fn a_scheduled_rows_orb_and_time_stay_visible_while_archive_is_used() {
    archive_from_idle_row(true);
}

fn glyph_right(flow: &mut Flow, bounds: gpui::Bounds<gpui::Pixels>) -> f32 {
    flow.cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_glyph_bounds()
            .iter()
            .filter(|glyph| {
                let center = glyph.center();
                bounds.contains(&point(px(center.x.0 / scale), px(center.y.0 / scale)))
            })
            .map(|glyph| glyph.right().0 / scale)
            .fold(f32::MIN, f32::max)
    })
}

#[test]
fn a_scheduled_rows_long_title_runs_up_to_its_status_and_yields_only_to_archive() {
    let mut context = inter_context();
    let cx = &mut context;
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.cx.update(|_, cx| start_locating(cx));
    let active = flow.first_idle();
    flow.open(&active);
    let idle_rows = |workspace: &Workspace| -> Vec<(String, RailKey)> {
        workspace
            .rail_items
            .iter()
            .filter_map(|item| match &item.item {
                Item::Session(card)
                    if card.id != active
                        && card.indicator.kind == RowIndicatorKind::Time
                        && unscoped(&card.id).0.is_none() =>
                {
                    Some((card.id.clone(), item.key.clone()))
                }
                _ => None,
            })
            .collect()
    };
    let rows = flow.until("two other idle rows are drawn", |workspace, _| {
        let rows = idle_rows(workspace);
        (rows.len() > 1).then_some(rows)
    });
    let ((id, key), (other, plain)) = (rows[0].clone(), rows[1].clone());
    let title = "Fix machine login detection for every harness after a usage limit resets";
    flow.workspace.update(flow.cx, |workspace, cx| {
        let mut session = workspace
            .sessions
            .rows()
            .find(|row| row.id == id)
            .expect("listed idle session")
            .clone();
        let project = session.project_id.clone();
        session.revision += 1;
        session.title = title.to_owned();
        session.scheduled_resume_at = Some(crate::usage_limit::unix_ms() + 60 * 60 * 1000);
        workspace
            .sessions
            .apply_event(
                &project,
                minicode_connection::minicode_protocol::sessions::SessionsListEvent::Upsert {
                    session: Box::new(session),
                },
            )
            .expect("update the rail row");
        workspace.refresh_rail(cx);
        workspace.reveal(&id);
        workspace.reveal(&other);
        cx.notify();
    });
    flow.cx
        .simulate_mouse_move(point(px(0.), px(0.)), None, Modifiers::none());
    frame(&mut flow);
    let selector = |key: &RailKey, part: &str| -> &'static str {
        format!("{}-{part}", rail::selector(key)).leak()
    };
    let bounds = |flow: &mut Flow, selector: &'static str| {
        flow.cx
            .debug_bounds(selector)
            .expect("the row part is drawn")
    };
    let title_bounds = |flow: &mut Flow| {
        flow.cx
            .debug_bounds(selector(&key, "title"))
            .or_else(|| flow.cx.debug_bounds(selector(&key, "title-morph")))
            .expect("the title is drawn")
    };
    let status = bounds(&mut flow, selector(&key, "age"));
    let shown = title_bounds(&mut flow);
    let resting = glyph_right(&mut flow, status);
    let plain_age = bounds(&mut flow, selector(&plain, "age"));
    let age_ends = glyph_right(&mut flow, plain_age);
    assert!(
        (resting - age_ends).abs() <= 1.,
        "the resting Resumes status ends where an age ends: {resting} vs {age_ends}"
    );
    assert!(
        status.left() - shown.right() <= px(rail::CARD_GAP + 1.),
        "the title runs up to the status: title ends at {:?}, status starts at {:?}",
        shown.right(),
        status.left()
    );
    let button = flow.cx.read(|cx| {
        find(located(cx), &Find::Label(format!("Archive {title}")), None)
            .expect("the scheduled row has an Archive button")
            .bounds
    });
    flow.cx
        .simulate_mouse_move(button.center(), None, Modifiers::none());
    frame(&mut flow);
    let hovered = bounds(&mut flow, selector(&key, "age"));
    let narrowed = title_bounds(&mut flow);
    assert!(
        px(glyph_right(&mut flow, hovered)) <= button.left(),
        "the revealed Archive button stays clear of the status"
    );
    assert_eq!(
        glyphs_in(&mut flow, button),
        0,
        "Archive covers no status glyph"
    );
    assert!(
        hovered.left() - narrowed.right() <= px(rail::CARD_GAP + 1.),
        "the title still runs up to the status beside Archive"
    );
}

fn archive_from_idle_row(scheduled: bool) {
    let mut context = inter_context();
    let cx = &mut context;
    let Some((mut flow, server, runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let workspace = flow.workspace.clone();
    flow.cx.update(move |window, cx| {
        let machine = workspace.read(cx).machine.clone();
        window.replace_root(cx, move |_, cx| {
            crate::offline::Shell::new(machine, workspace, cx)
        });
    });
    flow.cx.update(|_, cx| start_locating(cx));
    let active = flow.first_idle();
    flow.open(&active);
    let (id, title, key) = flow.until("another idle row is drawn", |workspace, _| {
        workspace
            .rail_items
            .iter()
            .find_map(|item| match &item.item {
                Item::Session(card)
                    if card.id != active
                        && card.indicator.kind == RowIndicatorKind::Time
                        && unscoped(&card.id).0.is_none() =>
                {
                    Some((card.id.clone(), card.title.clone(), item.key.clone()))
                }
                _ => None,
            })
    });
    flow.workspace.update(flow.cx, |workspace, cx| {
        if scheduled {
            let mut session = workspace
                .sessions
                .rows()
                .find(|row| row.id == id)
                .expect("listed idle session")
                .clone();
            let project = session.project_id.clone();
            session.revision += 1;
            session.scheduled_resume_at = Some(crate::usage_limit::unix_ms() + 60 * 60 * 1000);
            workspace
                .sessions
                .apply_event(
                    &project,
                    minicode_connection::minicode_protocol::sessions::SessionsListEvent::Upsert {
                        session: Box::new(session),
                    },
                )
                .expect("update the unopened rail row");
            workspace.refresh_rail(cx);
        }
        workspace.reveal(&id);
        cx.notify();
    });
    frame(&mut flow);
    let row_label = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .find_map(|item| match &item.item {
                Item::Session(card) if card.id == id => Some(card.label.clone()),
                _ => None,
            })
            .expect("the idle row remains listed")
    });
    assert_eq!(row_label.contains("Resumes"), scheduled);
    let label = format!("Archive {title}");
    let button = flow.cx.read(|cx| {
        find(located(cx), &Find::Label(label.clone()), None)
            .expect("the idle row has an Archive button")
            .bounds
    });
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        for item in &workspace.rail_items {
            if let Item::Session(card) = &item.item
                && card.indicator.kind != RowIndicatorKind::Time
            {
                assert!(
                    find(
                        located(cx),
                        &Find::Id(format!("{}-archive", rail::selector(&item.key))),
                        None
                    )
                    .is_none(),
                    "a status row keeps its status instead of Archive"
                );
            }
        }
    });
    let age: &'static str = format!("{}-age", rail::selector(&key)).leak();
    flow.cx
        .simulate_mouse_move(point(px(0.), px(0.)), None, Modifiers::none());
    frame(&mut flow);
    let resting = age_glyphs(&mut flow, age);
    assert!(resting > 1, "the resting row shows its time");
    let revealed = if scheduled { resting } else { 0 };
    flow.cx
        .simulate_mouse_move(button.center(), None, Modifiers::none());
    frame(&mut flow);
    assert_eq!(
        age_glyphs(&mut flow, age),
        revealed,
        "hover alongside Archive preserves a reset time and replaces an age"
    );
    assert_eq!(
        glyphs_in(&mut flow, button),
        0,
        "Archive stays clear of the time"
    );
    assert!(
        flow.cx.update(|window, cx| {
            let fill = minicode_ui::theme(cx).fill_control;
            window.painted_quads().iter().any(|quad| {
                let center = quad.bounds.center();
                let scale = window.scale_factor();
                quad.background.as_solid() == Some(fill)
                    && button.contains(&point(px(center.x.0 / scale), px(center.y.0 / scale)))
            })
        }),
        "the hovered Archive control paints its background"
    );
    flow.cx
        .simulate_mouse_move(point(px(0.), px(0.)), None, Modifiers::none());
    frame(&mut flow);
    flow.cx.simulate_a11y_activation();
    frame(&mut flow);
    let stops = flow.cx.update(|window, _| {
        Tree::read(window)
            .expect("accessible rail")
            .tab_stop_count()
    });
    let mut reached = false;
    for _ in 0..=stops {
        flow.cx.simulate_keystrokes("tab");
        frame(&mut flow);
        if flow
            .cx
            .update(|window, _| Tree::read(window).and_then(|tree| tree.focused()))
            .is_some_and(|control| control.name == row_label)
        {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab reaches the session row");
    assert_eq!(
        age_glyphs(&mut flow, age),
        revealed,
        "row focus alongside Archive preserves a reset time and replaces an age"
    );
    flow.cx.simulate_keystrokes("tab");
    frame(&mut flow);
    assert_eq!(
        flow.cx
            .update(|window, _| Tree::read(window).and_then(|tree| tree.focused()))
            .map(|control| control.name),
        Some(label)
    );
    assert_eq!(
        age_glyphs(&mut flow, age),
        revealed,
        "Archive focus keeps the same rail status as row focus"
    );
    assert!(
        flow.cx.update(|window, cx| {
            let ink = minicode_ui::theme(cx).accent.opacity(0.5);
            window.painted_quads().iter().any(|quad| {
                let center = quad.bounds.center();
                let scale = window.scale_factor();
                quad.border_color == ink
                    && quad.border_widths.top.0 == scale
                    && button.contains(&point(px(center.x.0 / scale), px(center.y.0 / scale)))
            })
        }),
        "the keyboard-focused Archive control paints its focus ring"
    );
    let faults = FaultControl::open(runtime.handle(), &server);
    faults.send(serde_json::json!({
        "action": "fail", "method": "sessions.update", "match": {"sessionId": id},
        "error": wire_error("conflict", "Archive refused by the machine")
    }));
    let wait_prompt = |flow: &mut Flow, why: &str| {
        let started = Instant::now();
        while !flow.cx.has_pending_prompt() {
            assert!(started.elapsed() < WAIT, "{why}");
            flow.cx.run_until_parked();
            std::thread::sleep(POLL);
        }
    };
    flow.cx.simulate_keystrokes("enter");
    flow.cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").expect("Enter"),
    });
    if scheduled {
        wait_prompt(&mut flow, "scheduled archive confirmation appears");
        assert_eq!(
            flow.cx.pending_prompt().map(|(title, _)| title),
            Some(crate::workspace::session_menu::SCHEDULED_ARCHIVE_TITLE.to_owned()),
            "scheduled archive confirms before touching the machine"
        );
        flow.cx
            .simulate_prompt_answer(crate::workspace::session_menu::KEEP);
        frame(&mut flow);
        assert!(
            flow.workspace
                .read_with(flow.cx, |workspace, _| shown_ids(workspace).contains(&id)),
            "cancelling scheduled archive keeps the row"
        );
        flow.cx.simulate_keystrokes("enter");
        flow.cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse("enter").expect("Enter"),
        });
        wait_prompt(&mut flow, "scheduled archive confirmation reappears");
        flow.cx
            .simulate_prompt_answer(crate::workspace::session_menu::ARCHIVE_YES);
    }
    wait_prompt(&mut flow, "archive refusal is reported");
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| shown_ids(workspace).contains(&id))
    );
    flow.cx.simulate_prompt_answer("OK");
    frame(&mut flow);
    let button = flow.cx.read(|cx| {
        find(located(cx), &Find::Label(format!("Archive {title}")), None)
            .expect("refused Archive remains available")
            .bounds
    });
    flow.cx
        .simulate_mouse_move(button.center(), None, Modifiers::none());
    flow.cx.simulate_click(button.center(), Modifiers::none());
    if scheduled {
        wait_prompt(&mut flow, "clicked scheduled archive confirmation appears");
        assert_eq!(
            flow.cx.pending_prompt().map(|(title, _)| title),
            Some(crate::workspace::session_menu::SCHEDULED_ARCHIVE_TITLE.to_owned())
        );
        flow.cx
            .simulate_prompt_answer(crate::workspace::session_menu::ARCHIVE_YES);
    }
    flow.until_sent_with(
        "\"sessions.update\"",
        &[&format!("\"sessionId\":\"{id}\""), "\"archived\":true"],
    );
    flow.until("the archived row leaves the navigator", |workspace, _| {
        (!shown_ids(workspace).contains(&id)).then_some(())
    });
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .decks
            .active_session()
            .map(str::to_owned)),
        Some(active)
    );
    assert!(
        !flow
            .workspace
            .read_with(flow.cx, |workspace, _| workspace.views.contains_key(&id)),
        "Archive never opens or prefetches the row"
    );
}
