use std::sync::Arc;

use gpui::{AppContext, TestAppContext};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::history::{SearchHitKind, SessionSearchHit};
use minicode_connection::minicode_protocol::sessions::HostSessionSummary;

use crate::machine::Machine;

use super::*;

fn session(
    id: &str,
    title: &str,
    updated_at: i64,
    archived: bool,
    auto_archived: bool,
) -> HostSessionSummary {
    let mut value = serde_json::json!({
        "id": id,
        "projectId": "p",
        "revision": 1,
        "status": "idle",
        "createdAt": updated_at,
        "updatedAt": updated_at,
        "title": title,
        "harness": "claude",
        "cwd": "/synthetic/repo",
        "model": "claude:sonnet",
        "runtimeMode": "supervised",
        "archived": archived,
    });
    if auto_archived {
        value["archivedBy"] = serde_json::json!({ "kind": "daemon" });
    }
    serde_json::from_value(value).expect("synthetic summary")
}

#[gpui::test]
fn recent_exact_phrase_message_beats_old_loose_titles_and_subsequence_noise_is_dropped(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("ranking runtime");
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
    let day = 24 * 60 * 60 * 1_000_i64;
    let now = 1_800_000_000_000_i64;
    let sessions = vec![
        session(
            "old-subseq-noise",
            "Refactor ui matrix and theme refresh",
            now - 60 * day,
            false,
            false,
        ),
        session(
            "old-loose-title",
            "Fix broken token logic and auth flow refresh",
            now - 60 * day,
            false,
            false,
        ),
        session(
            "old-exact-title",
            "Fix auth refresh token",
            now - 45 * day,
            false,
            false,
        ),
        session(
            "recent-auto-archived",
            "Auto archived session",
            now - day,
            true,
            true,
        ),
    ];

    let model = cx.new(|cx| {
        let mut model = PaletteSearch::new(machine, String::new(), sessions, Vec::new(), cx);
        Arc::make_mut(&mut model.messages).hits = vec![
            SessionSearchHit {
                kind: SearchHitKind::Message,
                session_id: "recent-msg".into(),
                cwd: "/synthetic/repo".into(),
                harness: HarnessId::new("claude"),
                title: "Two days ago chat".into(),
                updated_at: now - 2 * day,
                block_id: Some("b1".into()),
                role: Some("user".into()),
                preview: "we need to fix auth refresh token before deploy".into(),
                archived: false,
                match_tier: Some(1),
            },
            SessionSearchHit {
                kind: SearchHitKind::Message,
                session_id: "recent-auto-archived".into(),
                cwd: "/synthetic/repo".into(),
                harness: HarnessId::new("claude"),
                title: "Auto archived session".into(),
                updated_at: now - day,
                block_id: Some("b2".into()),
                role: Some("user".into()),
                preview: "fix auth refresh token in oauth flow".into(),
                archived: true,
                match_tier: Some(1),
            },
            SessionSearchHit {
                kind: SearchHitKind::Message,
                session_id: "old-msg".into(),
                cwd: "/synthetic/repo".into(),
                harness: HarnessId::new("claude"),
                title: "Two months ago chat".into(),
                updated_at: now - 60 * day,
                block_id: Some("b3".into()),
                role: Some("user".into()),
                preview: "fix auth refresh token old note".into(),
                archived: false,
                match_tier: Some(1),
            },
        ];
        model
    });

    let rows = model.update(cx, |model, _| {
        let mut snap = model.snapshot(
            "fix auth refresh token",
            search::SearchScope::Conversations,
            Mode::All,
            true,
        );
        snap.now_ms = now;
        index::rank_snapshot(&snap).expect("ranked")
    });

    let ids: Vec<String> = rows
        .iter()
        .map(|entry| match &entry.row.target {
            Picked::Session { session_id, .. } => format!("s:{session_id}"),
            Picked::Message { session_id, .. } => format!("m:{session_id}"),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        ids,
        vec![
            "s:old-exact-title",
            "m:recent-auto-archived",
            "m:recent-msg",
            "m:old-msg",
            "s:old-loose-title",
        ],
        "exact title > recent exact-phrase messages > old exact-phrase message > old loose title; subsequence noise dropped"
    );
    assert!(
        rows[1].row.detail.starts_with("Archived · "),
        "archived message hits carry an Archived badge: {:?}",
        rows[1].row.detail
    );

    let live_only = model.update(cx, |model, _| {
        let mut snap = model.snapshot(
            "fix auth refresh token",
            search::SearchScope::Conversations,
            Mode::All,
            false,
        );
        snap.now_ms = now;
        index::rank_snapshot(&snap).expect("ranked")
    });
    assert!(
        live_only
            .iter()
            .all(|entry| !entry.row.detail.starts_with("Archived"))
    );
    assert!(!live_only.iter().any(|entry| matches!(
        &entry.row.target,
        Picked::Message { session_id, .. } if session_id == "recent-auto-archived"
    )));
}

#[gpui::test]
fn archived_toggle_persists_and_conversations_scope_skips_file_content_search(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated archive toggle settings");
    let runtime = minicode_connection::runtime().expect("toggle runtime");
    cx.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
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
    let model = cx.new(|cx| {
        PaletteSearch::new(
            machine,
            "/synthetic/repo".into(),
            vec![session(
                "archived-1",
                "Recent archived chat",
                1_800_000_000_000,
                true,
                true,
            )],
            Vec::new(),
            cx,
        )
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let view = PaletteView::new(model.clone(), Mode::All, cx);
        window.focus(&view.focus_handle(cx), cx);
        view
    });
    cx.run_until_parked();

    assert!(view.read_with(cx, |view, _| view.include_archived()));
    view.update(cx, |view, cx| {
        view.set_scope(search::SearchScope::Conversations, cx);
    });
    cx.simulate_input("archived");
    cx.run_until_parked();

    assert!(
        !model.read_with(cx, |model, _| model.searching_content),
        "Conversations scope must never start a file-content search"
    );
    assert!(
        view.read_with(cx, |view, _| view.rows.iter().any(|row| {
            matches!(&row.target, Picked::Session { session_id, .. } if session_id == "archived-1")
        })),
        "archived session appears when Archived toggle is on"
    );

    minicode_launch::testing::render_frame(cx);
    let toggle = cx
        .debug_bounds("palette-toggle-archived")
        .expect("Archived toggle button rendered in Conversations scope")
        .center();
    cx.simulate_click(toggle, gpui::Modifiers::none());
    cx.run_until_parked();

    assert!(!view.read_with(cx, |view, _| view.include_archived()));
    let saved = cx.read(|cx| {
        cx.global::<crate::settings::runtime::SettingsRuntime>()
            .store
            .borrow()
            .get(ARCHIVED_SETTING_KEY)
            .map(str::to_owned)
    });
    assert_eq!(saved.as_deref(), Some("false"));
    assert!(
        view.read_with(cx, |view, _| view.rows.is_empty()),
        "toggling Archived off hides archived sessions immediately"
    );
}

#[gpui::test]
fn partial_word_titles_do_not_outrank_exact_message_and_manual_archive_loses_to_auto_archive(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("boundary ranking runtime");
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
    let day = 24 * 60 * 60 * 1_000_i64;
    let now = 1_800_000_000_000_i64;
    let sessions = vec![
        session(
            "old-midword",
            "prefix authorization cleanup",
            now - 30 * day,
            false,
            false,
        ),
        session(
            "old-prefix",
            "Fix authorization header",
            now - 30 * day,
            false,
            false,
        ),
        session(
            "old-boundary",
            "Please fix auth now",
            now - 30 * day,
            false,
            false,
        ),
        session("auto-arch", "Auto archived chat", now - day, true, true),
        session(
            "manual-arch",
            "Manually archived chat",
            now - day / 2,
            true,
            false,
        ),
    ];
    let model = cx.new(|cx| {
        let mut model = PaletteSearch::new(machine, String::new(), sessions, Vec::new(), cx);
        Arc::make_mut(&mut model.messages).hits = vec![
            SessionSearchHit {
                kind: SearchHitKind::Message,
                session_id: "recent-msg".into(),
                cwd: "/synthetic/repo".into(),
                harness: HarnessId::new("claude"),
                title: "Two days ago".into(),
                updated_at: now - 2 * day,
                block_id: Some("b1".into()),
                role: Some("user".into()),
                preview: "we need to fix auth soon".into(),
                archived: false,
                match_tier: Some(1),
            },
            SessionSearchHit {
                kind: SearchHitKind::Message,
                session_id: "auto-arch".into(),
                cwd: "/synthetic/repo".into(),
                harness: HarnessId::new("claude"),
                title: "Auto archived chat".into(),
                updated_at: now - day,
                block_id: Some("b2".into()),
                role: Some("user".into()),
                preview: "fix auth in background".into(),
                archived: true,
                match_tier: Some(1),
            },
            SessionSearchHit {
                kind: SearchHitKind::Message,
                session_id: "manual-arch".into(),
                cwd: "/synthetic/repo".into(),
                harness: HarnessId::new("claude"),
                title: "Manually archived chat".into(),
                updated_at: now - day / 2,
                block_id: Some("b3".into()),
                role: Some("user".into()),
                preview: "fix auth experiment".into(),
                archived: true,
                match_tier: Some(1),
            },
        ];
        model
    });

    let rows = model.update(cx, |model, _| {
        let mut snap = model.snapshot(
            "fix auth",
            search::SearchScope::Conversations,
            Mode::All,
            true,
        );
        snap.now_ms = now;
        index::rank_snapshot(&snap).expect("ranked")
    });
    let ids: Vec<String> = rows
        .iter()
        .map(|entry| match &entry.row.target {
            Picked::Session { session_id, .. } => format!("s:{session_id}"),
            Picked::Message { session_id, .. } => format!("m:{session_id}"),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        ids,
        vec![
            "s:old-boundary",
            "m:auto-arch",
            "m:recent-msg",
            "m:manual-arch",
            "s:old-prefix",
            "s:old-midword",
        ],
        "word-bounded title > recent/auto-archived exact messages > manual-archived message > prefix title > midword title"
    );
}

#[gpui::test]
fn enter_opens_newly_arrived_top_message_without_navigation_but_preserves_explicit_navigation(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("selection runtime");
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
    let day = 24 * 60 * 60 * 1_000_i64;
    let now = jiff::Timestamp::now().as_millisecond();
    let sessions = vec![
        session(
            "loose-title-1",
            "Fix authorization header",
            now - 30 * day,
            false,
            false,
        ),
        session(
            "loose-title-2",
            "prefix authorization note",
            now - 40 * day,
            false,
            false,
        ),
    ];
    let model = cx.new(|cx| PaletteSearch::new(machine, String::new(), sessions, Vec::new(), cx));
    let built_model = model.clone();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let view = PaletteView::new(built_model, Mode::All, cx);
        window.focus(&view.focus_handle(cx), cx);
        view
    });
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
    cx.run_until_parked();

    view.update(cx, |view, cx| {
        view.set_scope(search::SearchScope::Conversations, cx);
    });
    cx.simulate_input("fix auth");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.rows[0].target.clone()),
        Picked::Session {
            project_id: "p".into(),
            session_id: "loose-title-1".into(),
        }
    );

    model.update(cx, |model, cx| {
        Arc::make_mut(&mut model.messages).hits = vec![SessionSearchHit {
            kind: SearchHitKind::Message,
            session_id: "exact-msg".into(),
            cwd: "/synthetic/repo".into(),
            harness: HarnessId::new("claude"),
            title: "Recent chat".into(),
            updated_at: now - day,
            block_id: Some("b1".into()),
            role: Some("user".into()),
            preview: "please fix auth flow".into(),
            archived: false,
            match_tier: Some(1),
        }];
        cx.notify();
    });
    cx.run_until_parked();

    assert_eq!(
        view.read_with(cx, |view, cx| view.palette.read(cx).active()),
        0,
        "without explicit navigation, active stays at row 0 when a better RPC message arrives"
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        picks.borrow().last(),
        Some(&Picked::Message {
            session_id: "exact-msg".into(),
            block_id: "b1".into(),
        }),
        "Enter opens the newly arrived top exact message instead of the old loose title"
    );

    picks.borrow_mut().clear();
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, cx| view.palette.read(cx).active()),
        1
    );
    model.update(cx, |model, cx| {
        Arc::make_mut(&mut model.messages).hits.insert(
            0,
            SessionSearchHit {
                kind: SearchHitKind::Message,
                session_id: "newer-msg".into(),
                cwd: "/synthetic/repo".into(),
                harness: HarnessId::new("claude"),
                title: "Newest chat".into(),
                updated_at: now,
                block_id: Some("b2".into()),
                role: Some("user".into()),
                preview: "fix auth right now".into(),
                archived: false,
                match_tier: Some(1),
            },
        );
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        picks.borrow().last(),
        Some(&Picked::Session {
            project_id: "p".into(),
            session_id: "loose-title-1".into(),
        }),
        "after explicit Down navigation, Enter preserves the user-selected row even when a newer message inserts above"
    );
}

#[test]
fn recency_decay_halves_every_fourteen_days() {
    let day = 24 * 60 * 60 * 1_000_i64;
    let now = 1_800_000_000_000_i64;
    assert_eq!(recency_decay(0, now), 0);
    assert_eq!(recency_decay(now, now), 50_000);
    assert_eq!(recency_decay(now - 14 * day, now), 25_000);
    assert_eq!(recency_decay(now - 28 * day, now), 12_500);
    assert!(recency_decay(now - 2 * day, now) > recency_decay(now - 60 * day, now));
}
