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
