use gpui::{
    AnyElement, Context, FocusHandle, IntoElement, ParentElement, ScrollHandle, Window, div,
    prelude::*, px,
};
use minicode_connection::minicode_protocol::plugins::PluginInfo;
use minicode_ui::Button;
use minicode_ui::modal::{Modal, Motion, Phase};
use minicode_ui::scrollbar::{ScrollbarColors, ScrollbarState, scroll_handle_bar};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::type_scale::{LEADING_RELAXED, PX_13, TypeScaled};

use super::{Plugins, name};

pub const REVIEW: &str = "plugin-review";
pub const ENABLE: &str = "plugin-review-enable";
pub const CANCEL: &str = "plugin-review-cancel";
const WIDTH: gpui::Pixels = px(520.);
const TITLE_AND_BUTTONS: gpui::Pixels = px(176.);
const SMALLEST_BODY: gpui::Pixels = px(120.);

pub(super) struct Review {
    plugin: PluginInfo,
    scroll: ScrollHandle,
    scrollbar: ScrollbarState,
    return_focus: Option<FocusHandle>,
}

impl Plugins {
    #[cfg(test)]
    pub(in crate::settings) fn reviewed(&self) -> Option<&PluginInfo> {
        self.review.as_ref().map(|review| &review.plugin)
    }

    pub(super) fn start_review(
        &mut self,
        plugin: PluginInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.review = Some(Review {
            plugin,
            scroll: ScrollHandle::new(),
            scrollbar: ScrollbarState::default(),
            return_focus: window.focused(cx),
        });
        self.review_focus.enter_after_frame(window, cx);
        cx.notify();
    }

    fn end_review(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<PluginInfo> {
        let review = self.review.take()?;
        if let Some(focus) = review.return_focus {
            window.focus(&focus, cx);
        }
        cx.notify();
        Some(review.plugin)
    }

    pub(super) fn render_review(
        &self,
        writable: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let review = self.review.as_ref()?;
        let theme = minicode_ui::theme(cx);
        let plugin = &review.plugin;
        let closing = cx.weak_entity();
        let body = div()
            .id("plugin-review-content")
            .debug_selector(|| "plugin-review-content".into())
            .flex()
            .flex_col()
            .gap_4()
            .max_h((window.viewport_size().height - TITLE_AND_BUTTONS).max(SMALLEST_BODY))
            .overflow_y_scroll()
            .track_scroll(&review.scroll)
            .children(plugin.description.clone().map(|description| {
                div()
                    .text_step(PX_13.with_leading(LEADING_RELAXED))
                    .text_color(theme.text_secondary)
                    .child(description)
            }))
            .child(self.facts(plugin, cx))
            .children(self.abilities(plugin, REVIEW, cx));
        Some(
            StepDialog::new(
                REVIEW,
                format!("Enable {}?", name(plugin)),
                Vec::new(),
                0,
                DialogLook {
                    width: WIDTH,
                    ..DialogLook::minicode(theme, 1.)
                },
                Modal {
                    id: REVIEW.into(),
                    scrim: theme.scrim,
                    ease: minicode_theme::MOTION.ease,
                    motion: Motion::Lift,
                    blur: None,
                    phase: Phase::Entering,
                    opening: 0,
                },
                &self.review_focus,
                move |window, cx| {
                    let _ = closing.update(cx, |page, cx| page.end_review(window, cx));
                },
            )
            .child(div().relative().child(body).child(scroll_handle_bar(
                &review.scroll,
                &review.scrollbar,
                ScrollbarColors::minicode(theme),
            )))
            .back(
                Button::ghost(CANCEL, "Cancel").on_click(cx.listener(|page, _, window, cx| {
                    page.end_review(window, cx);
                })),
            )
            .next(
                Button::primary(ENABLE, "Enable")
                    .disabled(!writable)
                    .on_click(cx.listener(|page, _, window, cx| {
                        if let Some(plugin) = page.end_review(window, cx) {
                            page.flip(plugin, true, cx);
                        }
                    })),
            )
            .into_any_element(),
        )
    }
}
