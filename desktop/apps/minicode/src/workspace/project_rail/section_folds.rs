use gpui::AnyElement;
use minicode_app_client::rules::navigator::SessionSort;

use super::*;

const SLOTS: [(&str, &str); 2] = [
    ("pinned", "monocode.pinnedSessionsCollapsed"),
    ("reminders", "monocode.reminderSessionsCollapsed"),
];

impl Workspace {
    fn project_folds(&self) -> Vec<(String, bool)> {
        self.rail_items
            .iter()
            .filter_map(|item| match (&item.key, &item.item) {
                (
                    crate::rail::RailKey::Header(section),
                    crate::rail::Item::Header {
                        kind: crate::rail::SectionKind::Project { .. },
                        expanded,
                        ..
                    },
                ) => Some((section.clone(), *expanded)),
                _ => None,
            })
            .collect()
    }

    pub(in crate::workspace) fn fold_projects_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let folds = self.project_folds();
        (self.narrow.sort == SessionSort::Project && !folds.is_empty()).then(|| {
            crate::rail::fold_projects_button(folds.iter().all(|(_, expanded)| !expanded), cx)
        })
    }

    pub(in crate::workspace) fn header_buttons(
        &self,
        theme: &minicode_theme::Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if let Some(actions) = self.selection_buttons(cx) {
            return actions;
        }
        let fold = self.fold_projects_button(cx);
        crate::rail::narrow_buttons(&self.narrow, fold, theme, cx)
    }

    pub fn fold_all_projects(&mut self, cx: &mut Context<Self>) {
        let folds = self.project_folds();
        let unfold = folds.iter().all(|(_, expanded)| !expanded);
        for (section, _) in folds {
            if unfold {
                self.folded.remove(&section);
            } else {
                self.folded.insert(section);
            }
        }
        self.save_section_folds(cx);
        self.refresh_rail(cx);
        cx.notify();
    }

    pub(in crate::workspace) fn saved_section_folds(settings: &DeviceSettings) -> HashSet<String> {
        SLOTS
            .into_iter()
            .filter(|(_, slot)| settings.get(slot) == Some("true"))
            .map(|(section, _)| section.to_owned())
            .collect()
    }

    pub(in crate::workspace) fn save_section_folds(&mut self, cx: &mut Context<Self>) {
        for (section, slot) in SLOTS {
            let folded = self.folded.contains(section).to_string();
            let saved = self.settings.set(slot, &folded);
            self.device_saved(saved, cx);
        }
    }
}
