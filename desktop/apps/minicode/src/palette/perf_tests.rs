use std::time::Instant;

use gpui::{AppContext, TestAppContext};
use minicode_connection::minicode_protocol::sessions::{HostProject, HostSessionSummary};

use super::*;

fn synthetic_files(count: usize) -> Vec<String> {
    let mut files = Vec::with_capacity(count);
    let areas = [
        "desktop/apps/minicode/src",
        "desktop/crates/ui/src",
        "desktop/crates/client/src",
        "packages/core/src",
        "packages/host/src",
        "backend/crates/features",
    ];
    let exts = ["rs", "ts", "tsx", "json", "md"];
    files.push("desktop/apps/minicode/src/palette.rs".into());
    files.push("desktop/apps/minicode/src/palette/candidates.rs".into());
    files.push("desktop/apps/minicode/src/workspace/palette.rs".into());
    files.push("packages/core/src/alpha_target.ts".into());
    files.push("packages/core/src/omega_target.ts".into());
    for index in files.len()..count {
        let area = areas[index % areas.len()];
        let module = index / 25;
        let ext = exts[index % exts.len()];
        files.push(format!(
            "{area}/domain_{:03}/feature_{:04}_handler.{ext}",
            module % 200,
            index
        ));
    }
    files
}

fn synthetic_sessions(count: usize) -> Vec<HostSessionSummary> {
    let now = jiff::Timestamp::now().as_millisecond();
    (0..count)
        .map(|index| {
            let title = match index {
                0 => "Investigate palette typing freeze".to_owned(),
                1 => "Alpha deployment checklist".to_owned(),
                2 => "Omega release verification".to_owned(),
                _ => format!(
                    "Session {:04} refactor module_{:03} search indexing",
                    index,
                    index % 150
                ),
            };
            serde_json::from_value(serde_json::json!({
                "id": format!("sess-{index:04}"),
                "projectId": format!("proj-{:02}", index % 50),
                "revision": 1,
                "status": "idle",
                "createdAt": now - (index as i64) * 60_000,
                "updatedAt": now - (index as i64) * 30_000,
                "title": title,
                "harness": if index % 2 == 0 { "claude" } else { "codex" },
                "cwd": format!("/synthetic/repo-{:02}", index % 50),
                "model": "claude:sonnet",
                "runtimeMode": "supervised"
            }))
            .expect("synthetic session summary")
        })
        .collect()
}

fn synthetic_projects(count: usize) -> Vec<HostProject> {
    (0..count)
        .map(|index| HostProject {
            id: format!("proj-{index:02}"),
            name: format!("project-{index:02}"),
            cwd: format!("/synthetic/repo-{index:02}"),
            ..HostProject::default()
        })
        .collect()
}

fn synthetic_automations(count: usize) -> Vec<AutomationEntry> {
    (0..count)
        .map(|index| AutomationEntry {
            id: format!("auto-{index:02}"),
            name: format!("Nightly check {index:02}"),
            status: "Active".into(),
        })
        .collect()
}

fn large_palette(
    cx: &mut TestAppContext,
    file_count: usize,
    session_count: usize,
) -> (
    Entity<PaletteView>,
    Entity<PaletteSearch>,
    &mut gpui::VisualTestContext,
    tokio::runtime::Runtime,
) {
    let runtime = minicode_connection::runtime().expect("synthetic palette runtime");
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        minicode_ui::field::bind_keys(cx);
    });
    let machines = cx.new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let machine = Machine {
        machines,
        id: minicode_connection::machines::MachineId::local(),
    };
    let files = synthetic_files(file_count);
    let recents = files
        .iter()
        .take(20)
        .map(|rel| format!("/synthetic/repo-00/{rel}"))
        .collect();
    let sessions = synthetic_sessions(session_count);
    let projects = synthetic_projects(50);
    let automations = synthetic_automations(20);
    let model = cx.new(|cx| {
        let mut model = PaletteSearch::new(machine, String::new(), sessions, projects, cx);
        model.set_files("/synthetic/repo-00".into(), files, false);
        model.recents = recents;
        model.automations = automations;
        model
    });
    let built_model = model.clone();
    let (view, visual) = cx.add_window_view(move |window, cx| {
        let view = PaletteView::new(built_model, Mode::All, cx);
        window.focus(&view.focus_handle(cx), cx);
        view
    });
    visual.run_until_parked();
    (view, model, visual, runtime)
}

fn clear_query(view: &Entity<PaletteView>, cx: &mut gpui::VisualTestContext) {
    let field = view.read_with(cx, |view, cx| view.palette.read(cx).field().clone());
    field.update(cx, |field, cx| field.set_text("", cx));
    view.update(cx, |view, cx| {
        view.query.clear();
        view.model
            .update(cx, |model, cx| model.query_content(String::new(), cx));
        view.refresh(cx);
    });
    cx.run_until_parked();
}

fn wait_for_rows(
    view: &Entity<PaletteView>,
    cx: &mut gpui::VisualTestContext,
    predicate: impl Fn(&[Row]) -> bool,
    label: &str,
) {
    cx.run_until_parked();
    assert!(
        view.read_with(cx, |view, _| predicate(&view.rows)),
        "expected {label} once palette ranking parked"
    );
}

fn counter(stats: &gpui::frame_stats::FrameStats, name: &str) -> u32 {
    stats
        .counters
        .iter()
        .find(|(key, _)| *key == name)
        .map_or(0, |(_, count)| *count)
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.;
    }
    let idx = (((sorted.len() - 1) as f64) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[gpui::test]
fn typing_in_large_palette_avoids_double_refresh_throwaway_candidates_and_main_thread_stall(
    cx: &mut TestAppContext,
) {
    gpui::frame_stats::enable();
    let (view, _model, cx, _runtime) = large_palette(cx, 20_000, 1_000);
    let _ = gpui::frame_stats::take();

    let chars = ["p", "a", "l", "e", "t", "t", "e"];
    for ch in chars {
        cx.simulate_input(ch);
    }
    let stats = gpui::frame_stats::take();
    let refreshes = counter(&stats, "palette refreshes");
    let candidate_scans = counter(&stats, "palette candidate scans");
    let sync_file_scans = counter(&stats, "palette sync file scans");

    assert_eq!(
        candidate_scans, 0,
        "non-command search must never clone/rank throwaway candidates (got {candidate_scans})"
    );
    assert!(
        refreshes <= chars.len() as u32,
        "typing {} keystrokes must not double-refresh (got {refreshes} refreshes)",
        chars.len()
    );
    assert_eq!(
        sync_file_scans, 0,
        "typing over 20k files must not rank files synchronously on the UI thread (got {sync_file_scans})"
    );

    wait_for_rows(
        &view,
        cx,
        |rows| {
            rows.iter()
                .any(|row| row.label == "palette.rs" && row.detail.ends_with("src/palette.rs"))
        },
        "palette.rs in final results",
    );
}

#[gpui::test]
#[ignore = "manual release benchmark for before/after palette typing timings"]
fn palette_perf_benchmark_20k_files_1k_sessions(cx: &mut TestAppContext) {
    gpui::frame_stats::enable();
    let (view, _model, cx, _runtime) = large_palette(cx, 20_000, 1_000);
    let _ = gpui::frame_stats::take();

    let sequences: [(&str, &str, &str); 2] = [
        ("path_typing_11_keys", "src/palette", "palette.rs"),
        ("short_broad_7_keys", "alpha_t", "alpha_target.ts"),
    ];

    for (name, query, expected_label) in sequences {
        clear_query(&view, cx);
        let _ = gpui::frame_stats::take();

        let chars: Vec<String> = query.chars().map(|ch| ch.to_string()).collect();
        let mut key_ms = Vec::with_capacity(chars.len());
        let total_start = Instant::now();
        for ch in &chars {
            let t0 = Instant::now();
            cx.simulate_input(ch);
            key_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        let ui_total_ms = total_start.elapsed().as_secs_f64() * 1000.0;
        let settle_start = Instant::now();
        wait_for_rows(
            &view,
            cx,
            |rows| rows.iter().any(|row| row.label == expected_label),
            expected_label,
        );
        let settle_ms = settle_start.elapsed().as_secs_f64() * 1000.0;
        let stats = gpui::frame_stats::take();
        let mut sorted = key_ms.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        eprintln!(
            "BENCH {name}: keys={} ui_total_ms={:.3} key_med_ms={:.3} key_p95_ms={:.3} key_max_ms={:.3} settle_ms={:.3} refreshes={} cand_scans={} sync_file_scans={}",
            chars.len(),
            ui_total_ms,
            percentile(&sorted, 0.5),
            percentile(&sorted, 0.95),
            sorted.last().copied().unwrap_or(0.),
            settle_ms,
            counter(&stats, "palette refreshes"),
            counter(&stats, "palette candidate scans"),
            counter(&stats, "palette sync file scans"),
        );
    }

    let scopes = [
        search::SearchScope::Conversations,
        search::SearchScope::Files,
        search::SearchScope::Projects,
        search::SearchScope::Automations,
        search::SearchScope::All,
    ];
    clear_query(&view, cx);
    cx.simulate_input("src/palette");
    wait_for_rows(
        &view,
        cx,
        |rows| rows.iter().any(|row| row.label == "palette.rs"),
        "scope switch seed",
    );
    let _ = gpui::frame_stats::take();
    let mut scope_ms = Vec::new();
    for scope in scopes {
        let t0 = Instant::now();
        view.update(cx, |view, cx| view.set_scope(scope, cx));
        scope_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    cx.run_until_parked();
    let stats = gpui::frame_stats::take();
    scope_ms.sort_by(|a, b| a.total_cmp(b));
    eprintln!(
        "BENCH scope_switches: count={} ui_med_ms={:.3} ui_max_ms={:.3} refreshes={} cand_scans={} sync_file_scans={}",
        scopes.len(),
        percentile(&scope_ms, 0.5),
        scope_ms.last().copied().unwrap_or(0.),
        counter(&stats, "palette refreshes"),
        counter(&stats, "palette candidate scans"),
        counter(&stats, "palette sync file scans"),
    );
}

#[gpui::test]
fn rapid_query_changes_never_apply_stale_results_or_pick_stale_rows(cx: &mut TestAppContext) {
    let (view, _model, cx, _runtime) = large_palette(cx, 20_000, 1_000);
    let picks = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Picked>::new()));
    let log = picks.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &PalettePicked, _| {
            if let PalettePicked::Picked(picked) = event {
                log.borrow_mut().push(picked.clone());
            }
        })
        .detach();
    });

    view.update(cx, |view, cx| {
        view.set_scope(search::SearchScope::Files, cx)
    });
    cx.simulate_input("alpha_target");
    wait_for_rows(
        &view,
        cx,
        |rows| {
            rows.first()
                .is_some_and(|row| row.label == "alpha_target.ts")
        },
        "alpha_target.ts settles",
    );

    let field = view.read_with(cx, |view, cx| view.palette.read(cx).field().clone());
    field.update(cx, |field, cx| field.set_text("", cx));
    cx.simulate_input("omega_target");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(
        matches!(
            picks.borrow().last(),
            Some(Picked::File { path, .. }) if path.ends_with("omega_target.ts")
        ),
        "pressing Enter before background ranking lands must pick omega_target.ts, never stale alpha_target.ts: {:?}",
        picks.borrow()
    );

    let before_empty_picks = picks.borrow().len();
    field.update(cx, |field, cx| field.set_text("", cx));
    cx.simulate_input("zzzz_definitely_no_match_999");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        picks.borrow().len(),
        before_empty_picks,
        "pressing Enter on a non-matching query must never pick a stale row"
    );

    field.update(cx, |field, cx| field.set_text("", cx));
    cx.simulate_input("palette");
    view.update(cx, |view, cx| {
        view.set_scope(search::SearchScope::Files, cx);
        view.set_scope(search::SearchScope::Conversations, cx);
        view.set_scope(search::SearchScope::Projects, cx);
        view.set_scope(search::SearchScope::Conversations, cx);
    });
    wait_for_rows(
        &view,
        cx,
        |rows| {
            !rows.is_empty()
                && rows.iter().all(|row| {
                    matches!(row.target, Picked::Session { .. } | Picked::Message { .. })
                })
        },
        "final Conversations scope results without stale file rows",
    );
    assert!(
        view.read_with(cx, |view, _| view
            .rows
            .iter()
            .any(|row| row.label == "Investigate palette typing freeze")),
        "Conversations scope finds matching session"
    );

    field.update(cx, |field, cx| field.set_text("", cx));
    cx.simulate_input(">reload");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        picks.borrow().last(),
        Some(&Picked::Command("View: Reload".into())),
        "command mode works synchronously and picks Reload Minicode"
    );
}

#[gpui::test]
fn stale_row_click_while_ranking_does_not_open_unrelated_result(cx: &mut TestAppContext) {
    let (view, _model, cx, _runtime) = large_palette(cx, 20_000, 1_000);
    let picks = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Picked>::new()));
    let log = picks.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &PalettePicked, _| {
            if let PalettePicked::Picked(picked) = event {
                log.borrow_mut().push(picked.clone());
            }
        })
        .detach();
    });

    view.update(cx, |view, cx| {
        view.set_scope(search::SearchScope::Files, cx)
    });
    cx.simulate_input("alpha_target");
    wait_for_rows(
        &view,
        cx,
        |rows| {
            rows.first()
                .is_some_and(|row| row.label == "alpha_target.ts")
        },
        "alpha_target.ts settles",
    );
    let stale_gen = view.read_with(cx, |view, _| view.applied_generation);
    cx.run_until_parked();
    let row0_center = cx
        .debug_bounds("minicode-palette-row-0")
        .expect("settled alpha_target row")
        .center();
    cx.simulate_click(row0_center, gpui::Modifiers::none());
    assert!(
        matches!(
            picks.borrow().as_slice(),
            [Picked::File { path, .. }] if path.ends_with("alpha_target.ts")
        ),
        "clicking a settled row must open that row: {:?}",
        picks.borrow()
    );
    picks.borrow_mut().clear();

    view.update(cx, |view, cx| {
        view.query = "omega_target".into();
        view.refresh(cx);
        assert_ne!(
            view.applied_generation, view.rank_generation,
            "background ranking for omega_target must still be in flight"
        );
        let palette = view.palette.clone();
        palette.update(cx, |_, cx| {
            cx.emit(KitEvent::Pick(format!("{stale_gen}:0").into()));
        });
    });
    cx.simulate_click(row0_center, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(
        picks.borrow().is_empty(),
        "clicking a stale rendered row while ranking must not open an unrelated result: {:?}",
        picks.borrow()
    );
}

#[gpui::test]
fn enter_while_groups_are_empty_resolves_latest_query_and_picks_top_result(
    cx: &mut TestAppContext,
) {
    let (view, _model, cx, _runtime) = large_palette(cx, 20_000, 1_000);
    let picks = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Picked>::new()));
    let log = picks.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &PalettePicked, _| {
            if let PalettePicked::Picked(picked) = event {
                log.borrow_mut().push(picked.clone());
            }
        })
        .detach();
    });

    view.update(cx, |view, cx| {
        view.set_scope(search::SearchScope::Files, cx)
    });
    cx.simulate_input("zzzz_no_match_999");
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.rows.is_empty()));
    cx.simulate_keystrokes("enter");
    assert!(
        picks.borrow().is_empty(),
        "pressing Enter on a settled empty result set must emit no pick: {:?}",
        picks.borrow()
    );

    view.update(cx, |view, cx| {
        view.query = "omega_target".into();
        view.refresh(cx);
        assert!(view.rows.is_empty());
        let field = view.palette.read(cx).field().clone();
        field.update(cx, |_, cx| cx.emit(minicode_ui::field::FieldEvent::Submit));
    });
    cx.run_until_parked();
    assert!(
        matches!(
            picks.borrow().last(),
            Some(Picked::File { path, .. }) if path.ends_with("omega_target.ts")
        ),
        "pressing Enter while previous groups were empty must resolve omega_target.ts: {:?}",
        picks.borrow()
    );

    picks.borrow_mut().clear();
    view.update(cx, |view, cx| {
        view.query = "Investigate palette typing freeze".into();
        view.set_scope(search::SearchScope::Conversations, cx);
        assert!(
            view.rows.is_empty(),
            "scope switch clears old rows while new scope ranks"
        );
        let field = view.palette.read(cx).field().clone();
        field.update(cx, |_, cx| cx.emit(minicode_ui::field::FieldEvent::Submit));
    });
    cx.run_until_parked();
    assert!(
        matches!(
            picks.borrow().last(),
            Some(Picked::Session { session_id, .. }) if session_id == "sess-0000"
        ),
        "pressing Enter right after a scope switch cleared groups must resolve matching session: {:?}",
        picks.borrow()
    );
}

#[gpui::test]
fn nonfirst_selection_preserved_across_same_query_refresh_before_and_after_settle(
    cx: &mut TestAppContext,
) {
    let (view, model, cx, _runtime) = large_palette(cx, 20_000, 1_000);
    let picks = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Picked>::new()));
    let log = picks.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &PalettePicked, _| {
            if let PalettePicked::Picked(picked) = event {
                log.borrow_mut().push(picked.clone());
            }
        })
        .detach();
    });

    cx.simulate_input("target");
    wait_for_rows(
        &view,
        cx,
        |rows| {
            rows.len() >= 2
                && rows.iter().any(|row| row.label == "alpha_target.ts")
                && rows.iter().any(|row| row.label == "omega_target.ts")
        },
        "target matches settle",
    );

    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    let selected_target = view.read_with(cx, |view, cx| {
        let active = view.palette.read(cx).active();
        assert_eq!(active, 1, "Down must highlight the second row");
        view.rows[active].target.clone()
    });

    let session_hit = |session_id: &str, block_id: &str, title: &str, updated_at: i64| {
        serde_json::from_value(serde_json::json!({
            "kind": "message",
            "sessionId": session_id,
            "title": title,
            "cwd": "/synthetic/repo-00",
            "harness": "claude",
            "updatedAt": updated_at,
            "blockId": block_id,
            "role": "assistant",
            "preview": title
        }))
        .expect("synthetic session search hit")
    };

    model.update(cx, |model, cx| {
        model.messages.hits = vec![session_hit(
            "sess-0000",
            "blk-1",
            "target exact top hit",
            jiff::Timestamp::now().as_millisecond(),
        )];
        cx.notify();
    });
    view.update(cx, |view, cx| {
        assert_ne!(
            view.applied_generation, view.rank_generation,
            "same-query model update must be ranking in flight"
        );
        let field = view.palette.read(cx).field().clone();
        field.update(cx, |_, cx| cx.emit(minicode_ui::field::FieldEvent::Submit));
    });
    cx.run_until_parked();
    assert_eq!(
        picks.borrow().last(),
        Some(&selected_target),
        "Enter during in-flight same-query refresh must open the highlighted non-first target, not rows[0]"
    );

    picks.borrow_mut().clear();
    let target_index = view.read_with(cx, |view, _| {
        view.rows
            .iter()
            .position(|row| row.target == selected_target)
            .expect("selected target still present")
    });
    let current_active = view.read_with(cx, |view, cx| view.palette.read(cx).active());
    assert_eq!(
        current_active, target_index,
        "after same-query refresh completes, highlight must follow selected target by identity"
    );

    model.update(cx, |model, cx| {
        model.messages.hits.insert(
            0,
            session_hit(
                "sess-0001",
                "blk-2",
                "target another top hit",
                jiff::Timestamp::now().as_millisecond() + 10_000,
            ),
        );
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        picks.borrow().last(),
        Some(&selected_target),
        "Enter after same-query refresh settles must still open the preserved non-first target"
    );

    picks.borrow_mut().clear();
    model.update(cx, |model, cx| {
        let mut next = synthetic_files(20_000);
        next.retain(|path| {
            !path.ends_with("omega_target.ts") && !path.ends_with("alpha_target.ts")
        });
        model.set_files("/synthetic/repo-00".into(), next, false);
        cx.notify();
    });
    view.update(cx, |view, cx| {
        assert_ne!(view.applied_generation, view.rank_generation);
        let field = view.palette.read(cx).field().clone();
        field.update(cx, |_, cx| cx.emit(minicode_ui::field::FieldEvent::Submit));
    });
    cx.run_until_parked();
    assert!(
        picks.borrow().is_empty(),
        "when the highlighted target disappears during a same-query refresh, Enter must not substitute another target: {:?}",
        picks.borrow()
    );
}

#[gpui::test]
fn search_rows_parity_matches_reference_file_ranking_and_app_search(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("parity runtime");
    let machines = cx.new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let machine = Machine {
        machines,
        id: minicode_connection::machines::MachineId::local(),
    };
    let cwd = "/synthetic/parity";
    let mut files = synthetic_files(600);
    files.push("src/café_日本語.rs".into());
    files.push("src/CamelCaseWidget.tsx".into());
    let recents = vec![
        format!("{cwd}/{}", files[10]),
        format!("{cwd}/{}", files[0]),
        format!("{cwd}/src/café_日本語.rs"),
    ];
    let sessions = synthetic_sessions(120);
    let projects = synthetic_projects(20);
    let automations = synthetic_automations(10);

    let model = cx.new(|cx| {
        let mut model = PaletteSearch::new(
            machine,
            String::new(),
            sessions.clone(),
            projects.clone(),
            cx,
        );
        model.set_files(cwd.into(), files.clone(), false);
        model.recents = recents.clone();
        model.automations = automations.clone();
        model
    });

    let reference =
        |query: &str, scope: search::SearchScope, now: i64| -> Vec<(String, String, Picked)> {
            use search::{AppSearchHit, AutomationHit, ConversationHit, FileHit, ProjectHit};
            let mut hits = Vec::new();
            let mut rows = std::collections::HashMap::new();
            for session in sessions
                .iter()
                .filter(|session| !session.archived && !query.is_empty())
            {
                let title = minicode_app_client::rules::labels::session_display_title(
                    &session.title,
                    &session.harness,
                );
                let Some(hit) =
                    fuzzy_match(query, title).or_else(|| fuzzy_match(query, &session.title))
                else {
                    continue;
                };
                let id = format!("conversation:{}", session.id);
                rows.insert(
                    id.clone(),
                    (
                        title.to_owned(),
                        session.cwd.clone(),
                        Picked::Session {
                            project_id: session.project_id.clone(),
                            session_id: session.id.clone(),
                        },
                    ),
                );
                hits.push(AppSearchHit::Conversation(ConversationHit {
                    id,
                    session_id: session.id.clone(),
                    cwd: session.cwd.clone(),
                    harness: session.harness,
                    title: title.into(),
                    updated_at: session.updated_at,
                    score: hit.score + recency_bonus(session.updated_at, now),
                    positions: hit.positions,
                }));
            }
            let project_files: Vec<minicode_display::mentions::ProjectFile> = files
                .iter()
                .map(|relative| minicode_display::mentions::ProjectFile {
                    name: relative.rsplit('/').next().unwrap_or(relative).into(),
                    path: minicode_app_client::rules::paths::join_path(cwd, relative),
                    relative: relative.clone(),
                    is_dir: false,
                })
                .collect();
            for hit in file_ranking::rank_project_files(
                &project_files,
                query,
                &recents,
                file_ranking::MAX_RESULTS,
            ) {
                let file = hit.file;
                let id = format!("file:{}", file.path);
                rows.insert(
                    id.clone(),
                    (
                        file.name.clone(),
                        file.relative.clone(),
                        Picked::File {
                            path: file.path.clone(),
                            line: None,
                            column: None,
                        },
                    ),
                );
                hits.push(AppSearchHit::File(FileHit {
                    id,
                    path: file.path,
                    relative: file.relative,
                    name: file.name,
                    score: hit.score,
                    positions: hit.positions,
                }));
            }
            for project in projects
                .iter()
                .filter(|project| !project.archived && !project.unlisted && !query.is_empty())
            {
                let name = project.label.as_ref().unwrap_or(&project.name);
                let name_hit = fuzzy_match(query, name);
                let boost = if name_hit.is_some() { 80 } else { 0 };
                let Some(hit) = name_hit.or_else(|| fuzzy_match(query, &project.cwd)) else {
                    continue;
                };
                let id = format!("project:{}", project.id);
                rows.insert(
                    id.clone(),
                    (
                        name.clone(),
                        project.cwd.clone(),
                        Picked::Project(project.id.clone()),
                    ),
                );
                hits.push(AppSearchHit::Project(ProjectHit {
                    id,
                    path: project.cwd.clone(),
                    name: name.clone(),
                    score: hit.score + boost,
                    positions: hit.positions,
                }));
            }
            if !query.is_empty() {
                for automation in &automations {
                    let Some(hit) = fuzzy_match(query, &automation.name) else {
                        continue;
                    };
                    let id = format!("automation:{}", automation.id);
                    rows.insert(
                        id.clone(),
                        (
                            automation.name.clone(),
                            automation.status.clone(),
                            Picked::Automation(automation.id.clone()),
                        ),
                    );
                    hits.push(AppSearchHit::Automation(AutomationHit {
                        id,
                        automation_id: automation.id.clone(),
                        name: automation.name.clone(),
                        score: hit.score,
                        positions: hit.positions,
                    }));
                }
            }
            let merged = search::merge_hits([hits]);
            search::flatten_grouped(search::group_hits(merged, scope))
                .into_iter()
                .filter_map(|hit| rows.remove(hit.id()))
                .collect()
        };

    let queries = [
        "",
        "a",
        "s",
        "palette.rs",
        "src handler",
        "CCW",
        "café",
        "project-05",
        "Nightly",
    ];
    let scopes = [
        search::SearchScope::All,
        search::SearchScope::Conversations,
        search::SearchScope::Files,
        search::SearchScope::Projects,
        search::SearchScope::Automations,
    ];
    for query in queries {
        for scope in scopes {
            let now = jiff::Timestamp::now().as_millisecond();
            let actual: Vec<(String, String, Picked)> = model
                .update(cx, |model, _| {
                    let mut snap = model.snapshot(query, scope, Mode::All);
                    snap.now_ms = now;
                    index::rank_snapshot(&snap)
                })
                .expect("ranked snapshot")
                .into_iter()
                .map(|entry| (entry.row.label, entry.row.detail, entry.row.target))
                .collect();
            let expected = reference(query, scope, now);
            assert_eq!(
                actual, expected,
                "parity mismatch for query={query:?}, scope={scope:?}"
            );
        }
    }
}
