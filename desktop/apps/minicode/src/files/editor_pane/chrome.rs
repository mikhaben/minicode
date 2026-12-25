use std::path::Path;
use std::rc::Rc;

use gpui::{
    ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
    px,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::file_reveal::reveal_local_path;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::glass_pill::{glass_pill, glass_pill_button};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::menu::ActionMenu;
use minicode_ui::popover::{Anchor, Dismiss};
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TextStep, TypeScaled};

use super::{EditorPane, EditorPaneEvent, FailureKind};
use crate::files::document_preview::{PreviewKind, ViewMode, mode_label};
use crate::files::file_actions::{
    REVEAL_ICON, REVEAL_LABEL, dispatch_file_action, file_menu_entries_for,
};

const MODE_TEXT: TextStep = PX_11;

impl EditorPane {
    pub(super) fn render_preview_pill(
        &self,
        kind: PreviewKind,
        top: f32,
        right: f32,
        compact: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tab = |id: &'static str, label: &'static str, mode: ViewMode| {
            let selected = self.mode == mode;
            glass_pill_button(id, true, cx)
                .relative()
                .children(minicode_ui::locator::locator(
                    cx,
                    minicode_ui::locator::Target::Press,
                    Some(id.into()),
                    label.into(),
                ))
                .debug_selector(move || id.to_owned())
                .named(gpui::Role::Tab, label)
                .aria_selected(selected)
                .px(px(8.))
                .text_step(MODE_TEXT)
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .when(selected, |tab| {
                    tab.bg(theme.fill_selected).text_color(theme.text)
                })
                .when(!selected, |tab| tab.text_color(theme.text_tertiary))
                .on_click(cx.listener(move |pane, _, window, cx| {
                    pane.set_mode(mode, cx);
                    pane.focus_mode(window, cx);
                }))
                .child(label)
        };
        let kind_name = match kind {
            PreviewKind::Markdown => "Markdown",
            PreviewKind::Svg => "SVG",
        };
        let content = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(2.))
            .h_full()
            .when(!compact, |row| {
                row.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .pl(px(8.))
                        .pr(px(6.))
                        .text_step(MODE_TEXT)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_tertiary)
                        .whitespace_nowrap()
                        .child(kind_name),
                )
            })
            .child(
                div()
                    .id("markdown-mode")
                    .named(gpui::Role::TabList, mode_label(kind))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .h_full()
                    .child(tab("markdown-mode-preview", "Preview", ViewMode::Preview))
                    .child(tab("markdown-mode-source", "Source", ViewMode::Source)),
            );
        div()
            .absolute()
            .top(px(top))
            .left(px(8.))
            .right(px(right))
            .flex()
            .justify_end()
            .child(
                glass_pill("preview-mode-pill", false, content, cx)
                    .debug_selector(|| "preview-mode-pill".to_owned())
                    .max_w_full()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation()),
            )
    }

    pub(super) fn render_context_menu(
        &self,
        at: Point<Pixels>,
        focus: Option<gpui::FocusHandle>,
        cx: &mut Context<Self>,
    ) -> ActionMenu {
        let pane = cx.entity().downgrade();
        let close = pane.clone();
        let previous = focus.clone();
        let (path, cwd) = (self.path.clone(), self.cwd.clone());
        let entries = file_menu_entries_for(
            self.local,
            &self.path,
            Rc::new(move |action, window, cx| {
                if let Some(focus) = &previous {
                    window.focus(focus, cx);
                }
                let _ = pane.update(cx, |pane, cx| {
                    pane.menu = None;
                    cx.notify();
                });
                let fail_pane = pane.clone();
                dispatch_file_action(action, &path, Some(&cwd), cx, move |failure, cx| {
                    let _ = fail_pane.update(cx, |_, cx| {
                        cx.emit(EditorPaneEvent::FileActionFailed(failure));
                        cx.notify();
                    });
                });
            }),
        );
        ActionMenu::new(
            "editor-file-menu",
            Anchor::Point(at),
            "File actions",
            move |reason: Dismiss, window, cx| {
                if matches!(reason, Dismiss::Escape)
                    && let Some(focus) = &focus
                {
                    window.focus(focus, cx);
                }
                let _ = close.update(cx, |pane, cx| {
                    pane.menu = None;
                    cx.notify();
                });
            },
        )
        .entries(entries)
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
