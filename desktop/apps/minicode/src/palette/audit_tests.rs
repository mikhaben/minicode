use minicode_connection::minicode_protocol::sessions::HostProject;

use crate::machine::Machine;

use super::*;

#[gpui::test]
fn an_explorer_search_can_switch_to_project_results(cx: &mut gpui::TestAppContext) {
    let runtime = minicode_connection::runtime().expect("synthetic palette runtime");
    cx.update(|cx| crate::settings::appearance::Preferences::default().apply(cx));
    let model = cx.new(|cx| {
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        PaletteSearch::new(
            Machine {
                machines,
                id: minicode_connection::machines::MachineId::local(),
            },
            String::new(),
            Vec::new(),
            vec![HostProject {
                id: "p".into(),
                name: "Synthetic".into(),
                cwd: "/synthetic".into(),
                ..HostProject::default()
            }],
            cx,
        )
    });
    let view = cx.new(|cx| PaletteView::new(model, Mode::Content, cx));
    view.update(cx, |view, cx| {
        view.query = "Synthetic".into();
        view.set_scope(search::SearchScope::Projects, cx)
    });
    assert!(view.read_with(cx, |view, _| {
        view.rows
            .iter()
            .any(|row| row.target == Picked::Project("p".into()))
    }));
}

#[gpui::test]
fn search_notices_identify_the_limited_source_and_do_not_leak_between_scopes(
    cx: &mut gpui::TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("synthetic search runtime");
    let model = cx.new(|cx| {
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        PaletteSearch::new(
            Machine {
                machines,
                id: minicode_connection::machines::MachineId::local(),
            },
            "/synthetic".into(),
            Vec::new(),
            Vec::new(),
            cx,
        )
    });
    model.update(cx, |model, _| {
        model.query = "needle".into();
        model.truncated_files = true;
        std::sync::Arc::make_mut(&mut model.messages).truncated = true;
        assert_eq!(
            model.limit_notices(search::SearchScope::Projects),
            Vec::<String>::new()
        );
        assert_eq!(
            model.limit_notices(search::SearchScope::Conversations),
            ["Conversation search incomplete."]
        );
        assert_eq!(
            model.limit_notices(search::SearchScope::Files),
            [
                "File list incomplete",
                "Text search: 500 matches, 4 MiB output; fallback: 20,000 files, 512 KiB per file."
            ]
        );
        model.set_files(
            "/synthetic".into(),
            (0..20_000).map(|index| format!("{index}.rs")).collect(),
            true,
        );
        assert_eq!(
            model.limit_notices(search::SearchScope::Files)[0],
            "Showing the first 20,000 files"
        );
    });
}

#[gpui::test]
fn a_message_search_in_flight_reads_searching_until_its_answer_arrives(
    cx: &mut gpui::TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("synthetic search runtime");
    cx.update(|cx| crate::settings::appearance::Preferences::default().apply(cx));
    let model = cx.new(|cx| {
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        PaletteSearch::new(
            Machine {
                machines,
                id: minicode_connection::machines::MachineId::local(),
            },
            String::new(),
            Vec::new(),
            Vec::new(),
            cx,
        )
    });
    let view = cx.new(|cx| PaletteView::new(model.clone(), Mode::All, cx));
    let empty =
        |cx: &mut gpui::TestAppContext| view.read_with(cx, |view, cx| view.header.read(cx).empty);
    view.update(cx, |view, cx| {
        view.set_scope(search::SearchScope::Conversations, cx);
        view.query = "needle".into();
        view.model
            .update(cx, |model, cx| model.query_content("needle".into(), cx));
        view.refresh(cx);
    });
    assert_eq!(
        empty(cx),
        Some("Searching…"),
        "a pending sessions.search reads as Searching, not No results"
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    cx.run_until_parked();
    view.update(cx, |view, cx| view.refresh(cx));
    assert!(!model.read_with(cx, |model, _| model.searching_messages));
    assert_eq!(empty(cx), Some("No results"));
}
