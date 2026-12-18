use std::hash::{DefaultHasher, Hash, Hasher};

use gpui::{
    AnyElement, Context, HighlightStyle, Role, SharedString, StyledText, Window, div, prelude::*,
    px,
};
use minicode_ui::a11y::Named;
use minicode_ui::file_icon::file_type_icon;
use minicode_ui::focus::{TracksButton, tab_stop};
use minicode_ui::font::mono_family;
use minicode_ui::list::Row;
use minicode_ui::locator::{Target, locator};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_10, PX_11, PX_12, TypeScaled};

use super::{ProjectSearch, Shown};

fn hashed(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl ProjectSearch {
    pub(super) fn sync_results(&mut self) {
        let mut shown = Vec::new();
        let mut rows = Vec::new();
        for (group_index, group) in self.groups.iter().enumerate() {
            shown.push(Shown::Group(group_index));
            rows.push(Row {
                key: (group_index, None),
                signature: hashed((&group.relative, group.matches.len())),
            });
            for (index, (matched, found)) in group.matches.iter().zip(&group.found).enumerate() {
                shown.push(Shown::Match(group_index, index));
                rows.push(Row {
                    key: (group_index, Some(index)),
                    signature: hashed((
                        found,
                        matched.line,
                        matched.column,
                        index + 1 == group.matches.len(),
                    )),
                });
            }
        }
        self.shown = shown;
        self.results.sync(rows);
    }

    pub(super) fn render_result(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme(cx);
        let (group_index, index) = match self.shown[row] {
            Shown::Group(group_index) => return self.render_group(group_index, cx),
            Shown::Match(group_index, index) => (group_index, index),
        };
        let group = &self.groups[group_index];
        let matched = &group.matches[index];
        let (preview, range) = &group.found[index];
        let text = StyledText::new(preview.clone()).with_highlights(range.clone().map(|range| {
            (
                range,
                HighlightStyle {
                    background_color: Some(theme.link.opacity(0.35)),
                    color: Some(theme.text),
                    ..Default::default()
                },
            )
        }));
        let hover = theme.fill_subtle;
        let label = format!("{}:{}:{}", group.relative, matched.line, matched.column);
        let id = format!("project-search-{group_index}-{index}");
        let focus = tab_stop(SharedString::from(id.clone()), window, cx);
        self.results
            .reveal_when_focused(row, focus.is_focused(window), cx.entity_id(), cx);
        let last = index + 1 == group.matches.len();
        div()
            .id(SharedString::from(id.clone()))
            .named(Role::Button, label.clone())
            .track_button(&focus)
            .flex()
            .items_start()
            .gap(px(8.))
            .px(px(8.))
            .py(px(4.))
            .hover(move |style| style.bg(hover))
            .when(last, |row| {
                row.border_b_1().border_color(theme.stroke_separator)
            })
            .children(locator(cx, Target::Press, Some(id.into()), label.into()))
            .on_click(cx.listener(move |search, event: &gpui::ClickEvent, _, cx| {
                search.pick(group_index, index, event.click_count() >= 2, cx);
            }))
            .child(
                div()
                    .w(px(28.))
                    .flex_none()
                    .text_right()
                    .font_family(mono_family(cx))
                    .text_step(PX_11)
                    .text_color(theme.text_faint)
                    .child(matched.line.to_string()),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_family(mono_family(cx))
                    .text_step(PX_11)
                    .line_height(px(20.))
                    .text_color(theme.text_secondary)
                    .child(text),
            )
            .into_any_element()
    }

    fn render_group(&self, group_index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme(cx);
        let group = &self.groups[group_index];
        let name = group.relative.rsplit('/').next().unwrap_or(&group.relative);
        div()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(6.))
                    .child(file_type_icon(name, px(16.)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_step(PX_12)
                            .text_color(theme.text)
                            .child(name.to_owned()),
                    )
                    .child(
                        div()
                            .rounded_full()
                            .bg(theme.link.opacity(0.2))
                            .px(px(6.))
                            .py(px(2.))
                            .text_step(PX_10)
                            .text_color(theme.link)
                            .child(group.matches.len().to_string()),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "project-search-relative-{group_index}"
                    )))
                    .truncate()
                    .px(px(8.))
                    .pb(px(4.))
                    .text_step(PX_10)
                    .text_color(theme.text_faint)
                    .tooltip(tooltip(group.relative.clone()))
                    .child(group.relative.clone()),
            )
            .into_any_element()
    }
}
