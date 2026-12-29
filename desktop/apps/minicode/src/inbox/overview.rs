use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::inbox_overview::{
    GLANCE_FILES, churn_bar, description_excerpt, split_path,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};

use crate::inbox::detail::{InboxDetail, NO_DESCRIPTION};
use crate::inbox::pr::{NO_FILE_CHANGES, PrTab};
use minicode_source_control::changes::spinner;
use minicode_ui::a11y::Named;
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};

pub const MEDIA_ONLY: &str = "Description is media only";

fn count(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

impl InboxDetail {
    pub(super) fn description_summary(
        &self,
        body: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if body.trim().is_empty() {
            return div()
                .text_step(PX_13)
                .text_color(theme.text_tertiary)
                .child(NO_DESCRIPTION)
                .into_any_element();
        }
        let excerpt = description_excerpt(body);
        if !excerpt.truncated {
            return self.body("inbox-description", &self.description, theme, cx);
        }
        let open = self.description_open;
        let ink = theme.text;
        let shown = if open {
            self.body("inbox-description", &self.description, theme, cx)
        } else if excerpt.text.is_empty() {
            div()
                .text_step(PX_13)
                .text_color(theme.text_tertiary)
                .child(MEDIA_ONLY)
                .into_any_element()
        } else {
            div()
                .line_clamp(4)
                .text_step(PX_13)
                .line_height(px(21.))
                .text_color(theme.text_secondary)
                .child(excerpt.text.clone())
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .rounded(RADIUS_DESKTOP.md)
            .border_1()
            .border_color(theme.stroke_separator)
            .bg(theme.fill_subtle)
            .px(px(14.))
            .py(px(12.))
            .child(shown)
            .child(
                div()
                    .id("inbox-description-toggle")
                    .named(
                        Role::Button,
                        if open {
                            "Show less"
                        } else {
                            "Show full description"
                        },
                    )
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_step(PX_12)
                    .text_color(theme.text_tertiary)
                    .cursor_pointer()
                    .hover(move |button| button.text_color(ink))
                    .reachable(minicode_outline(theme))
                    .on_click(cx.listener(|detail, _, _, cx| {
                        detail.description_open = !detail.description_open;
                        cx.notify();
                    }))
                    .child(Icon::new(
                        if open {
                            HugeIcon::ChevronUp
                        } else {
                            HugeIcon::ChevronDown
                        },
                        px(14.),
                        theme.text_tertiary,
                    ))
                    .child(if open {
                        "Show less"
                    } else {
                        "Show full description"
                    })
                    .when(!open && excerpt.images > 0, |button| {
                        button.child(div().text_color(theme.text_faint).child(format!(
                            "· {} {}",
                            excerpt.images,
                            if excerpt.images == 1 {
                                "image"
                            } else {
                                "images"
                            }
                        )))
                    }),
            )
            .into_any_element()
    }

    fn open_diff_file(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        self.select_tab(PrTab::Code, cx);
        if let Some(pr) = &self.pr {
            pr.view.update(cx, |view, cx| {
                if let Some(path) = &path
                    && !view.is_open(path)
                {
                    view.toggle(path, cx);
                }
                view.set_focus(path, cx);
            });
        }
    }

    pub(super) fn changes_glance(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(pr) = &self.pr else {
            return div().into_any_element();
        };
        let diff = pr.diff.data.as_ref();
        let files = diff.map_or(&[][..], |diff| diff.files.as_slice());
        let max_churn = files
            .iter()
            .map(|file| (file.additions + file.deletions).max(0) as u64)
            .max()
            .unwrap_or(1)
            .max(1);
        let shown = &files[..files.len().min(GLANCE_FILES)];
        let ink = theme.text;
        let mut head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_step(PX_12)
            .text_color(theme.text_tertiary)
            .child(
                div()
                    .text_color(theme.text_secondary)
                    .child("Changed files"),
            );
        if let Some(diff) = diff {
            head = head
                .child(
                    div()
                        .font_features(minicode_ui::text::tabular_nums())
                        .child(format!(
                            "{} {}",
                            files.len(),
                            if files.len() == 1 { "file" } else { "files" }
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_step(PX_11)
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_features(minicode_ui::text::tabular_nums())
                        .child(
                            div()
                                .text_color(theme.done)
                                .child(format!("+{}", count(diff.additions))),
                        )
                        .child(
                            div()
                                .text_color(theme.failed)
                                .child(format!("-{}", count(diff.deletions))),
                        ),
                );
        }
        if pr.diff.loading {
            head = head.child(spinner("inbox-glance-loading", 12., theme.text_faint));
        }
        if !files.is_empty() {
            let label = if files.len() > shown.len() {
                format!("View all {}", files.len())
            } else {
                "View diff".to_owned()
            };
            head = head.child(
                div()
                    .id("inbox-glance-all")
                    .named(Role::Button, SharedString::from(label.clone()))
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .cursor_pointer()
                    .hover(move |button| button.text_color(ink))
                    .reachable(minicode_outline(theme))
                    .on_click(cx.listener(|detail, _, _, cx| detail.open_diff_file(None, cx)))
                    .child(label)
                    .child(Icon::new(
                        HugeIcon::ChevronRight,
                        px(14.),
                        theme.text_tertiary,
                    )),
            );
        }
        let body = match (diff, &pr.diff.error) {
            (None, Some(error)) => Some(
                div()
                    .text_step(PX_12)
                    .text_color(theme.text_tertiary)
                    .child(error.clone())
                    .into_any_element(),
            ),
            (Some(_), _) if files.is_empty() => Some(
                div()
                    .text_step(PX_12)
                    .text_color(theme.text_tertiary)
                    .child(NO_FILE_CHANGES)
                    .into_any_element(),
            ),
            _ if !shown.is_empty() => {
                let hover = theme.fill_hover;
                let last = shown.len() - 1;
                let rows = shown
                    .iter()
                    .enumerate()
                    .map(|(index, file)| {
                        let (dir, name) = split_path(&file.path);
                        let additions = file.additions.max(0) as u64;
                        let deletions = file.deletions.max(0) as u64;
                        let (width, added) = churn_bar(additions, deletions, max_churn);
                        let path = file.path.clone();
                        div()
                            .id(SharedString::from(format!("inbox-glance-{}", file.path)))
                            .named(Role::Button, SharedString::from(file.path.clone()))
                            .tooltip(minicode_ui::tooltip::tooltip(file.path.clone()))
                            .flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.))
                            .bg(theme.fill_subtle)
                            .px(px(12.))
                            .py(px(6.))
                            .when(index != last, |row| {
                                row.border_b_1().border_color(theme.stroke_separator)
                            })
                            .cursor_pointer()
                            .hover(move |row| row.bg(hover))
                            .reachable(minicode_outline(theme))
                            .on_click(cx.listener(move |detail, _, _, cx| {
                                detail.open_diff_file(Some(path.clone()), cx)
                            }))
                            .child(minicode_ui::file_icon::file_type_icon(name, px(16.)))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(mono_family(cx))
                                    .text_step(PX_12)
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(theme.text_faint)
                                            .child(dir.to_owned()),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(theme.text_secondary)
                                            .child(name.to_owned()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .h(px(6.))
                                    .w(px(width))
                                    .overflow_hidden()
                                    .rounded_full()
                                    .child(
                                        div().flex_none().w(px(added)).bg(theme.done.opacity(0.8)),
                                    )
                                    .child(div().flex_1().bg(theme.failed.opacity(0.8))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .w(px(80.))
                                    .items_center()
                                    .justify_end()
                                    .gap(px(6.))
                                    .text_step(PX_11)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .font_features(minicode_ui::text::tabular_nums())
                                    .when(file.additions > 0, |cell| {
                                        cell.child(
                                            div()
                                                .text_color(theme.done)
                                                .child(format!("+{}", count(file.additions))),
                                        )
                                    })
                                    .when(file.deletions > 0, |cell| {
                                        cell.child(
                                            div()
                                                .text_color(theme.failed)
                                                .child(format!("-{}", count(file.deletions))),
                                        )
                                    }),
                            )
                    })
                    .collect::<Vec<_>>();
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .rounded(RADIUS_DESKTOP.md)
                        .border_1()
                        .border_color(theme.stroke_separator)
                        .children(rows)
                        .into_any_element(),
                )
            }
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(head)
            .children(body)
            .into_any_element()
    }
}
