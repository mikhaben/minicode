use gpui::TestAppContext;
use minicode_connection::minicode_protocol::history::{SearchHitKind, SessionSearchHit};
use minicode_connection::minicode_protocol::sessions::{HostProject, HostSessionSummary};

use crate::machine::Machine;

use super::*;

fn synthetic_session() -> HostSessionSummary {
    serde_json::from_value(serde_json::json!({
        "id":"chat", "projectId":"p", "revision":1, "status":"idle", "createdAt":0, "updatedAt":0,
        "title":"Synthetic chat", "harness":"claude", "cwd":"/synthetic", "model":"claude:model", "runtimeMode":"supervised"
    }))
    .expect("synthetic session summary")
}

fn kind(target: &Picked) -> &'static str {
    match target {
        Picked::File { line: None, .. } => "file",
        Picked::File { .. } => "content",
        Picked::Session { .. } => "session",
        Picked::Message { .. } => "message",
        Picked::Project(_) => "project",
        Picked::Automation(_) => "automation",
        Picked::Note(_) => "note",
        Picked::Job(_) => "job",
        Picked::Command(_) => "command",
    }
}

fn row_insets(index: usize, cx: &mut gpui::VisualTestContext) -> (gpui::Pixels, gpui::Pixels) {
    let selector = |part: &str| -> &'static str {
        Box::leak(format!("minicode-palette-row-{index}{part}").into_boxed_str())
    };
    let row = cx.debug_bounds(selector("")).expect("the row is drawn");
    let icon = cx
        .debug_bounds(selector("-icon"))
        .unwrap_or_else(|| panic!("row {index} draws an icon in its leading slot"));
    let text = cx
        .debug_bounds(selector("-text"))
        .expect("the row's text is drawn");
    (icon.left() - row.left(), row.right() - text.right())
}

#[gpui::test]
fn every_palette_result_kind_draws_an_icon_and_ends_at_the_rows_left_inset(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("synthetic palette runtime");
    cx.update(|cx| crate::settings::appearance::Preferences::default().apply(cx));
    let (view, cx) = cx.add_window_view(|_, cx| {
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        let model = cx.new(|cx| {
            let mut model = PaletteSearch::new(
                Machine {
                    machines,
                    id: minicode_connection::machines::MachineId::local(),
                },
                "/synthetic".into(),
                vec![synthetic_session()],
                vec![HostProject {
                    id: "p".into(),
                    name: "Synthetic".into(),
                    cwd: "/synthetic".into(),
                    ..HostProject::default()
                }],
                cx,
            );
            model.set_files("/synthetic".into(), vec!["src/synthetic.rs".into()], false);
            std::sync::Arc::make_mut(&mut model.messages).hits = vec![SessionSearchHit {
                kind: SearchHitKind::Message,
                session_id: "chat".into(),
                cwd: "/synthetic".into(),
                harness: minicode_connection::minicode_protocol::HarnessId::new("codex"),
                title: "Synthetic chat".into(),
                updated_at: 0,
                block_id: Some("b1".into()),
                role: Some("assistant".into()),
                preview: "a synthetic reply".into(),
                archived: false,
                match_tier: Some(1),
            }];
            model
        });
        PaletteView::new(model, Mode::All, cx)
    });
    view.update(cx, |view, cx| {
        view.query = "synthetic".into();
        view.set_scope(search::SearchScope::All, cx);
    });
    cx.run_until_parked();
    let kinds = view.read_with(cx, |view, _| {
        view.rows
            .iter()
            .map(|row| kind(&row.target))
            .collect::<Vec<_>>()
    });
    for wanted in ["session", "message", "file", "project"] {
        assert!(
            kinds.contains(&wanted),
            "the search lists a {wanted}: {kinds:?}"
        );
    }
    for (index, kind) in kinds.iter().enumerate() {
        let (left, right) = row_insets(index, cx);
        assert_eq!(
            right, left,
            "the {kind} row's text ends at the inset its icon starts at"
        );
    }
    view.update(cx, |view, cx| {
        view.query = COMMAND_PREFIX.into();
        view.refresh(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view
            .rows
            .iter()
            .map(|row| kind(&row.target))
            .collect::<Vec<_>>()),
        ["command"]
    );
    row_insets(0, cx);
}
