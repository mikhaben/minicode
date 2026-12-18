use std::cell::RefCell;

use gpui::{App, Context, IntoElement, canvas, prelude::*};

use super::super::Workspace;
use super::Part;

#[derive(Default)]
pub(in crate::workspace) struct Freshness {
    unchecked: std::cell::Cell<bool>,
    placed: std::cell::Cell<[bool; 2]>,
    renders: std::cell::Cell<[u32; 2]>,
    drawn: RefCell<[(u32, Vec<String>); 2]>,
}

impl Freshness {
    pub(super) fn placed(&self, part: Part) {
        let mut placed = self.placed.get();
        placed[part as usize] = true;
        self.placed.set(placed);
    }

    pub(super) fn rendered(&self, part: Part) {
        let mut renders = self.renders.get();
        renders[part as usize] += 1;
        self.renders.set(renders);
    }
}

impl Workspace {
    pub(in crate::workspace) fn time_cached_parts_unchecked(&self) {
        self.parts.freshness.unchecked.set(true);
    }

    pub(in crate::workspace) fn cached_parts_stay_fresh(
        &self,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if self.parts.freshness.unchecked.get() {
            return None;
        }
        let shown = self.parts.freshness.placed.take();
        let workspace = cx.weak_entity();
        let check = canvas(
            |_, _, _| {},
            move |_, _, _, cx| {
                let Some(workspace) = workspace.upgrade() else {
                    return;
                };
                let workspace = workspace.read(cx);
                for part in [Part::RailList, Part::TabStrip] {
                    if shown[part as usize] {
                        workspace.compare(part, cx);
                    }
                }
            },
        )
        .absolute()
        .size_0();
        Some(check)
    }

    fn compare(&self, part: Part, cx: &App) {
        let facts = match part {
            Part::RailList => self.rail_facts(cx),
            Part::TabStrip => self.strip_facts(cx),
        };
        let renders = self.parts.freshness.renders.get()[part as usize];
        let mut drawn = self.parts.freshness.drawn.borrow_mut();
        let kept = &mut drawn[part as usize];
        if kept.0 == renders {
            let stale: Vec<_> = facts
                .iter()
                .zip(&kept.1)
                .filter(|(now, was)| now != was)
                .take(3)
                .collect();
            assert!(
                facts.len() == kept.1.len() && stale.is_empty(),
                "STALE {part:?}: the window drew older facts (now, drawn): {stale:?}, {} facts now, {} drawn",
                facts.len(),
                kept.1.len()
            );
        }
        *kept = (renders, facts);
    }

    fn strip_facts(&self, cx: &App) -> Vec<String> {
        let statuses = self.tab_statuses();
        let active = self.decks.active_id();
        let mut facts = vec![format!(
            "{:?}",
            (
                self.title_bar_above(cx),
                self.title_tab_strip_visible(cx),
                self.can_rail_back(),
                self.can_rail_forward(),
                self.layout.rail_open,
                self.layout.sessions_open,
                self.layout.panel_open,
                self.deck_shown(),
                self.sessions_in_rail(cx),
                self.tree_root(cx),
                self.new_session_draft()
                    .map(|draft| draft.read(cx).cwd().to_owned()),
                self.sessions.projects().len(),
            )
        )];
        facts.push(format!(
            "{:?}",
            self.shown_toolbar_plugins(cx)
                .map(|buttons| buttons.read(cx).drawn(cx))
        ));
        facts.extend(self.decks.tabs().iter().map(|tab| {
            let dirty = tab
                .editor_panes
                .iter()
                .flat_map(|pane| &pane.files)
                .any(|file| self.file_dirty(&file.id, cx));
            let shown = active == Some(tab.id.as_str());
            let session = statuses.session(&tab.content_id, shown);
            let presented =
                super::super::title_tabs::present(tab, session.as_ref().map(|(row, _)| row), dirty);
            let (env, _) = crate::scope::unscoped(&tab.content_id);
            format!(
                "{:?}",
                (
                    &tab.id,
                    presented.label,
                    presented.tooltip,
                    session.map(|(row, activity)| (row.archived, activity)),
                    self.saved_tabs
                        .get(&tab.content_id)
                        .map(|saved| saved.title.clone()),
                    self.decks.preview_file_id(&tab.id),
                    dirty,
                    shown,
                    self.machine_presentation
                        .facts()
                        .get(&env.unwrap_or_default())
                        .map(|info| info.described()),
                )
            )
        }));
        facts
    }

    fn rail_facts(&self, cx: &App) -> Vec<String> {
        let open = self.open_row_id(cx);
        let mut facts = Vec::new();
        if self.chrome_in_rail_list(cx) {
            facts.push(format!(
                "{:?}",
                (
                    matches!(self.menu, Some(super::super::Menu::New { .. })),
                    self.notes.open,
                    self.automations.is_some(),
                    self.inbox.is_some(),
                    self.inbox_unseen(cx),
                    self.automations_dot(cx),
                    self.sessions_title(),
                    self.load_failures.lines(self.sessions.projects()),
                    self.scope_trigger(cx).map(|trigger| (
                        trigger.label,
                        trigger.note,
                        trigger.open,
                        trigger.active
                    )),
                )
            ));
        }
        facts.push(format!("{:?}", self.dragging.is_lifting()));
        facts.extend(self.rail_items.iter().map(|item| {
            let drag = self.row_drag(item, cx);
            let session = match &item.item {
                crate::rail::Item::Session(card) => Some(card.id.as_str()),
                _ => None,
            };
            format!(
                "{:?}",
                (
                    &item.key,
                    item.row().signature,
                    session.is_some() && session == open.as_deref(),
                    session.is_some_and(|id| self.picks.selected.contains(id)),
                    session.is_some_and(|id| self.linked_update_shown(id, cx)),
                    self.session_rename_field(&item.item).is_some(),
                    self.renaming
                        .as_ref()
                        .map(|renaming| renaming.folder_id.clone()),
                    self.item_unreachable(&item.item),
                    (drag.lifted, drag.target, drag.whole),
                )
            )
        }));
        facts
    }
}
