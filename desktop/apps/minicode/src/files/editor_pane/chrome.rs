use std::path::Path;

use gpui::{
    ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::file_reveal::reveal_local_path;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TextStep, TypeScaled};

use super::{EditorPane, FailureKind};
use crate::files::document_preview::{PreviewKind, ViewMode, mode_label};
use crate::files::file_actions::{REVEAL_ICON, REVEAL_LABEL};

const HEADER_HEIGHT: f32 = 32.;
const MODE_TEXT: TextStep = PX_11;

impl EditorPane {
    pub(super) fn render_preview_header(
        &self,
        kind: PreviewKind,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tab = |id: &'static str, label: &'static str, mode: ViewMode| {
            let selected = self.mode == mode;
            div()
                .id(id)
                .relative()
                .children(minicode_ui::locator::locator(
                    cx,
                    minicode_ui::locator::Target::Press,
                    Some(id.into()),
                    label.into(),
                ))
                .named(gpui::Role::Tab, label)
                .aria_selected(selected)
                .reachable(minicode_outline(theme))
                .rounded(RADIUS_DESKTOP.xs)
                .px(px(8.))
                .py(px(2.))
                .text_step(MODE_TEXT)
                .when(selected, |tab| {
                    tab.bg(theme.fill_selected).text_color(theme.text)
                })
                .when(!selected, |tab| {
                    tab.text_color(theme.text_tertiary)
                        .hover(|tab| tab.text_color(theme.text_secondary))
                })
                .on_click(cx.listener(move |pane, _, window, cx| {
                    pane.set_mode(mode, cx);
                    pane.focus_mode(window, cx);
                }))
                .child(label)
        };
        let kind_name = match kind {
            PreviewKind::Markdown => "Markdown",
            PreviewKind::Svg => "SVG",
            PreviewKind::Html => "HTML",
        };
        div()
            .id("preview-header")
            .debug_selector(|| "preview-header".to_owned())
            .flex()
            .flex_shrink_0()
            .h(px(HEADER_HEIGHT))
            .items_center()
            .justify_between()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .px(px(10.))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .text_step(PX_11)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_secondary)
                            .child(self.name()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.text_faint)
                            .child(kind_name),
                    ),
            )
            .child(
                div()
                    .id("markdown-mode")
                    .named(gpui::Role::TabList, mode_label(kind))
                    .flex()
                    .flex_shrink_0()
                    .rounded(RADIUS_DESKTOP.sm)
                    .border_1()
                    .border_color(theme.stroke_control)
                    .bg(theme.fill_control)
                    .p(px(2.))
                    .child(tab("markdown-mode-preview", "Preview", ViewMode::Preview))
                    .child(tab("markdown-mode-source", "Source", ViewMode::Source)),
            )
    }

    pub(super) fn render_failed(
        &self,
        message: &str,
        kind: FailureKind,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let unsupported_binary = kind == FailureKind::UnsupportedBinary;
        let path = self.path.clone();
        let reveal_path = self.path.clone();
        let action_button = |id: &'static str, glyph: Option<HugeIcon>, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .named(gpui::Role::Button, label)
                .reachable(minicode_outline(theme))
                .flex()
                .h(px(28.))
                .items_center()
                .gap(px(6.))
                .rounded(RADIUS_DESKTOP.sm)
                .bg(theme.fill_control)
                .px(px(10.))
                .text_step(PX_12)
                .font_weight(FontWeight::NORMAL)
                .text_color(theme.text)
                .hover(|button| button.bg(theme.fill_strong))
                .children(glyph.map(|glyph| Icon::new(glyph, px(12.), theme.text)))
                .child(label)
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(
                div()
                    .children(minicode_ui::locator::surface(
                        cx,
                        "file-unreadable",
                        message,
                    ))
                    .flex()
                    .flex_col()
                    .items_center()
                    .max_w(px(448.))
                    .child(div().mb(px(12.)).child(Icon::new(
                        HugeIcon::AlertCircle,
                        px(20.),
                        theme.failed,
                    )))
                    .child(
                        div()
                            .text_step(PX_13)
                            .text_color(theme.text)
                            .child(format!("Couldn’t open {}", self.name())),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .text_step(PX_12)
                            .line_height(px(20.))
                            .text_color(theme.text_tertiary)
                            .child(message.to_owned()),
                    )
                    .children(self.reveal_error.clone().map(|error| {
                        div()
                            .mt(px(4.))
                            .text_step(PX_11)
                            .text_color(theme.failed)
                            .child(error)
                    }))
                    .child(
                        div()
                            .mt(px(16.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when(self.local && unsupported_binary, |row| {
                                row.child(
                                    action_button("editor-reveal", Some(REVEAL_ICON), REVEAL_LABEL)
                                        .on_click(cx.listener(move |pane, _, _, cx| {
                                            pane.reveal_error =
                                                reveal_local_path(Path::new(&reveal_path), cx)
                                                    .err();
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                action_button("editor-retry", Some(HugeIcon::RotateCcw), "Retry")
                                    .on_click(
                                        cx.listener(|pane, _, window, cx| pane.open(window, cx)),
                                    ),
                            )
                            .child(
                                action_button("editor-copy-path", None, "Copy path").on_click(
                                    move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            path.clone(),
                                        ))
                                    },
                                ),
                            ),
                    ),
            )
    }
}
