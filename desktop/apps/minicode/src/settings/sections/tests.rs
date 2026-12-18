use super::*;

const REACT: &str = include_str!("../settings-contract.txt");

fn records(name: &str) -> Vec<&'static str> {
    REACT
        .split_once(&format!("export const {name}:"))
        .expect("React settings source list")
        .1
        .split_once("= [")
        .expect("React settings array")
        .1
        .split_once("\n];")
        .expect("React settings array end")
        .0
        .split('{')
        .skip(1)
        .map(|record| record.split_once('}').expect("React settings record").0)
        .collect()
}

fn field(record: &'static str, key: &str) -> &'static str {
    record
        .split_once(&format!("{key}:"))
        .expect("React settings field")
        .1
        .trim_start()
        .strip_prefix('"')
        .expect("React settings string")
        .split_once('"')
        .expect("React settings string end")
        .0
}

fn native_page(react: &str) -> &str {
    match react {
        "connections" => "machines",
        "providers" => "clis",
        page => page,
    }
}

#[test]
fn navigation_labels_and_groups_match_reacts_source_list() {
    let groups = records("SETTINGS_GROUPS");
    let sections = records("SETTINGS_SECTIONS");
    let expected: Vec<_> = groups
        .iter()
        .map(|group| {
            let id = field(group, "id");
            let sections: Vec<_> = sections
                .iter()
                .filter(|section| field(section, "group") == id)
                .map(|section| (native_page(field(section, "id")), field(section, "label")))
                .collect();
            (Some(field(group, "label")), sections)
        })
        .collect();
    let nav = navigation();
    let actual: Vec<_> = nav
        .iter()
        .map(|group| {
            (
                group.heading.as_deref(),
                group
                    .items
                    .iter()
                    .map(|item| (item.id.as_ref(), item.label.as_ref()))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn page_titles_and_section_search_results_match_reacts_source_labels() {
    for section in records("SETTINGS_SECTIONS") {
        let page = native_page(field(section, "id"));
        let expected = field(section, "label");
        assert_eq!(label(page), expected, "page title for {page}");
        if matches!(
            page,
            "general" | "appearance" | "keybindings" | "chat" | "inbox" | "archive" | "worktrees"
        ) {
            assert_eq!(
                description(page),
                field(section, "description"),
                "description for {page}"
            );
        }
        let results = crate::settings::search::search(expected);
        assert!(
            results.iter().any(|result| result.page == page
                && result.setting.is_none()
                && result.label == expected),
            "{expected} must find its section"
        );
        assert!(
            results
                .iter()
                .filter(|result| result.page == page && result.setting.is_none())
                .all(|result| result.label == expected),
            "section results must use {expected}"
        );
    }
}

#[gpui::test]
fn canonical_navigation_labels_open_their_pages(cx: &mut gpui::TestAppContext) {
    use crate::settings::view::{SettingsTarget, SettingsView};
    use minicode_ui::locator::{Find, find, located};

    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let runtime = cx
            .global::<crate::settings::runtime::SettingsRuntime>()
            .clone();
        SettingsView::new(
            vec![SettingsTarget {
                name: "Synthetic machine".into(),
                machine: fixture.machine.clone(),
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        )
    });
    for (page, label) in [
        ("mcp", "MCP servers"),
        ("archive", "Archived"),
        ("permissions", "Permissions"),
    ] {
        cx.run_until_parked();
        minicode_launch::testing::render_frame(cx);
        let bounds = cx.read(|cx| {
            let row = find(
                located(cx),
                &Find::Id(format!("settings-navigation-{page}")),
                None,
            )
            .expect("settings tab is visible");
            assert_eq!(row.label.as_ref(), label);
            row.bounds
        });
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        minicode_launch::testing::render_frame(cx);
        assert_eq!(view.read_with(cx, |view, _| view.page().to_owned()), page);
        if page != "permissions" {
            assert!(
                cx.debug_bounds("settings-page-heading").is_some(),
                "visible page header for {page}"
            );
        }
        let current = cx.read(|cx| {
            find(located(cx), &Find::Id("settings-current".into()), None)
                .map(|current| current.label.clone())
        });
        assert_eq!(current.as_deref(), Some(label), "selected tab for {page}");
    }
    assert!(cx.read(|cx| {
        find(
            located(cx),
            &Find::Id("settings-navigation-pair".into()),
            None,
        )
        .is_none()
    }));
}
