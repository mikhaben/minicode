use std::hash::{DefaultHasher, Hash, Hasher};

use gpui::{AnyElement, FontWeight, Role, SharedString, Window, div, prelude::*, px};
use minicode_app_client::rules::paths::project_name;
use minicode_display::paths::looks_like_project;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::focus::TracksButton;
use minicode_ui::list::Row;
use minicode_ui::row_fill::{ROW_FILL_GROUP, row_fill};
use minicode_ui::theme;
use minicode_ui::type_scale::{LEADING_SNUG, PX_11, PX_12, PX_13, TypeScaled};

use super::*;
use crate::project_appearance::{MarkPlace, project_mark};

pub(super) const LIST_PAD: f32 = 6.;
pub(super) const OVERDRAW: f32 = 600.;
pub(super) const ESTIMATED_ROW: f32 = 76.;
const NOTE_ROW_BORDER: f32 = 1.;

impl Notes {
    pub(super) fn sync_rows(&mut self, query: &str) {
        let mut hasher = DefaultHasher::new();
        query.hash(&mut hasher);
        for note in &self.notes {
            (&note.id, note.updated_at, &note.title, &note.source_cwd).hash(&mut hasher);
            note.body.hash(&mut hasher);
        }
        let fingerprint = hasher.finish();
        if self.listed == Some(fingerprint) {
            return;
        }
        self.listed = Some(fingerprint);
        self.visible = self
            .notes
            .iter()
            .enumerate()
            .filter(|(_, note)| state::matches(note, query))
            .map(|(index, _)| index)
            .collect();
        let last = self.visible.len().saturating_sub(1);
        let rows = self
            .visible
            .iter()
            .enumerate()
            .map(|(at, &index)| {
                let note = &self.notes[index];
                let mut hasher = DefaultHasher::new();
                (state::preview(note).is_empty(), at == 0, at == last).hash(&mut hasher);
                Row {
                    key: note.id.clone(),
                    signature: hasher.finish(),
                }
            })
            .collect();
        self.rows.sync(rows);
    }

    pub(super) fn note_row(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = *theme(cx);
        let note = &self.notes[self.visible[row]];
        let id = note.id.clone();
        let target = SharedString::from(format!("saved-note-{id}"));
        let focus = minicode_ui::focus::tab_stop(target.clone(), window, cx);
        let click_focus = focus.clone();
        let keyed = id.clone();
        let active = self.selected.as_ref() == Some(&id);
        self.rows
            .reveal_when_focused(row, focus.is_focused(window), cx.entity_id(), cx);
        let preview = state::preview(note);
        let cwd = note
            .source_cwd
            .as_ref()
            .filter(|cwd| looks_like_project(cwd));
        let shown = div()
            .id(target)
            .track_button(&focus)
            .named(Role::Button, note.title.clone())
            .aria_selected(active)
            .mb(px(2.))
            .px(px(10. + NOTE_ROW_BORDER))
            .py(px(8. + NOTE_ROW_BORDER))
            .rounded(RADIUS_DESKTOP.sm)
            .text_color(look.text_secondary)
            .group(ROW_FILL_GROUP)
            .child(
                row_fill()
                    .rounded(RADIUS_DESKTOP.sm)
                    .group_hover(ROW_FILL_GROUP, |style| style.bg(look.fill_subtle))
                    .when(active, |fill| fill.bg(look.fill_selected)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_step(PX_11)
                    .text_color(look.text_tertiary)
                    .child(div().flex_1().min_w_0().children(cwd.map(|cwd| {
                        let mark = self
                            .projects
                            .iter()
                            .find(|project| project.path == *cwd)
                            .map(|project| project.mark.clone())
                            .unwrap_or_else(|| crate::project_picker::plain_mark(cwd));
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .children(project_mark(&mark, px(14.), MarkPlace::Leading, cx))
                            .child(div().truncate().child(project_name(cwd).to_owned()))
                    })))
                    .child(self.relative(note.updated_at)),
            )
            .child(
                div()
                    .mt_1()
                    .truncate()
                    .text_step(PX_13.with_leading(LEADING_SNUG))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.text)
                    .child(note.title.clone()),
            )
            .when(!preview.is_empty(), |row| {
                row.child(
                    div()
                        .mt_1()
                        .truncate()
                        .text_step(PX_12.with_leading(LEADING_SNUG))
                        .text_color(look.text_tertiary)
                        .child(preview),
                )
            })
            .on_click(cx.listener(move |notes, _, window, cx| {
                click_focus.focus(window, cx);
                notes.select(id.clone(), cx);
            }))
            .on_key_down(
                cx.listener(move |notes, event: &gpui::KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        notes.select(keyed.clone(), cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .into_any_element();
        div()
            .px(px(LIST_PAD))
            .when(row == 0, |shown| shown.pt(px(LIST_PAD)))
            .when(row + 1 == self.visible.len(), |shown| {
                shown.pb(px(LIST_PAD))
            })
            .child(shown)
            .into_any_element()
    }
}
