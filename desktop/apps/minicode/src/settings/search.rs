use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::controls::SettingsRow;
use minicode_ui::popover::AnchorSlot;
use minicode_ui::reveal_light::RevealLit;

#[derive(Clone, Default)]
pub(crate) struct Reveal {
    pub selected: Rc<Cell<Option<&'static str>>>,
    pub since: Rc<Cell<Option<Instant>>>,
    pub targets: Rc<RefCell<HashMap<&'static str, AnchorSlot>>>,
}

impl Reveal {
    pub fn control(
        &self,
        id: &'static str,
        control: impl IntoElement,
        cx: &gpui::App,
    ) -> AnyElement {
        div()
            .relative()
            .child(self.target(id, control))
            .children(self.lit(id, cx).map(|lit| lit.layer(RADIUS_DESKTOP.lg)))
            .into_any_element()
    }

    pub fn row(
        &self,
        id: &'static str,
        row: SettingsRow,
        control: impl IntoElement,
        cx: &gpui::App,
    ) -> SettingsRow {
        row.revealed(self.lit(id, cx))
            .control(self.target(id, control))
    }

    fn target(&self, id: &'static str, control: impl IntoElement) -> AnyElement {
        let slot = self.targets.borrow_mut().entry(id).or_default().clone();
        div()
            .relative()
            .child(control)
            .child(slot.probe())
            .into_any_element()
    }

    fn lit(&self, id: &'static str, cx: &gpui::App) -> Option<RevealLit> {
        let since = self
            .since
            .get()
            .filter(|_| self.selected.get() == Some(id))?;
        Some(RevealLit {
            since,
            accent: minicode_ui::theme(cx).accent,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Result {
    pub page: &'static str,
    pub label: &'static str,
    pub setting: Option<&'static str>,
}

#[path = "search_index.rs"]
mod index;

pub(super) fn search(query: &str) -> Vec<Result> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut scored = index::ROWS
        .iter()
        .filter_map(|(page, label, setting, keywords)| {
            if !cfg!(target_os = "macos") && *setting == Some("quick-composer") {
                return None;
            }
            let lower = label.to_lowercase();
            let rank = if lower.starts_with(&needle) {
                0
            } else if lower.contains(&needle) {
                2
            } else if keywords.to_lowercase().contains(&needle) {
                4
            } else {
                return None;
            };
            Some((
                rank + usize::from(setting.is_none()),
                Result {
                    page,
                    label,
                    setting: *setting,
                },
            ))
        })
        .collect::<Vec<_>>();
    scored.sort_by(|(rank_a, a), (rank_b, b)| {
        rank_a
            .cmp(rank_b)
            .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
    });
    scored
        .into_iter()
        .take(8)
        .map(|(_, result)| result)
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_react_setting_has_the_same_native_label_target_and_keywords() {
        let source = include_str!("settings-contract.txt");
        let entries = source
            .split_once("export const SETTINGS_INDEX:")
            .expect("React index")
            .1
            .split_once("= [")
            .expect("React index array")
            .1
            .split_once("\n];")
            .expect("React index end")
            .0;
        for record in entries.split('{').skip(1) {
            let record = record.split('}').next().expect("React setting");
            let field = |key: &str| {
                record
                    .split_once(&format!("{key}:"))
                    .expect("React field")
                    .1
                    .trim_start()
                    .strip_prefix('"')
                    .expect("React string")
                    .split('"')
                    .next()
                    .expect("React string end")
            };
            let id = field("id");
            let page = match field("section") {
                "connections" => "machines",
                "providers" => "clis",
                page => page,
            };
            assert!(
                super::index::ROWS.iter().any(|row| row.0 == page
                    && row.1 == field("label")
                    && row.2 == Some(id)
                    && row.3 == field("keywords")),
                "missing or drifted React setting {id}"
            );
        }
    }

    #[test]
    fn worktrees_search_keeps_reacts_page_and_project_control_targets() {
        let results = super::search("working copy");
        assert!(
            results
                .iter()
                .any(|result| result.page == "worktrees" && result.setting.is_none())
        );
        assert!(results.iter().any(
            |result| result.page == "worktrees" && result.setting == Some("project-worktrees")
        ));
    }

    #[test]
    fn search_matches_reacts_contiguous_phrase_and_ranks_controls_before_sections() {
        let results = super::search("scroll position");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].page, "chat");
        assert_eq!(results[0].setting, Some("anchor-prompts"));
        let changes = super::search("Changed files card");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].page, "chat");
        assert_eq!(changes[0].setting, Some("changes-card"));
        let placement = super::search("sticky notes");
        assert_eq!(placement.len(), 1);
        assert_eq!(placement[0].page, "chat");
        assert_eq!(placement[0].setting, Some("tasks-placement"));
        assert!(super::search("not a setting").is_empty());
        assert!(super::search("anchor scroll").is_empty());
        let sounds = super::search("Sounds");
        assert_eq!(sounds[0].setting, Some("sounds"));
        assert_eq!(sounds[0].page, "general");
        let mcp = super::search("MCP servers");
        assert_eq!(mcp[0].setting, Some("mcp-servers"));
        assert_eq!(mcp[1].setting, None);
        assert_eq!(super::search("a").len(), 8);
        assert!(super::search(" ").is_empty());
    }
}
