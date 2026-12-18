use gpui::{AnyElement, Context, IntoElement, ParentElement, Role, Styled, div, prelude::*, px};
use minicode_app_client::rules::accounts::usage_tone;
use minicode_app_client::rules::app_commands::can_compact;
use minicode_app_client::rules::context_usage::{context_percent, context_ratio, context_tooltip};
use minicode_connection::minicode_protocol::sessions::{
    ContextUsage, SessionCompactParams, SessionsCompact,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::focus::{ButtonFocus, Reachable, TracksButton};
use minicode_ui::popover::{Align, Dismiss, Side};
use minicode_ui::tooltip::tooltip;
use minicode_ui::usage_meter::{MeterLook, MeterTone, UsageMeter};
use minicode_ui::{Anchor, AnchorSlot, PopoverOptions};

use super::Composer;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};

pub const CONTEXT_USAGE: &str = "Context usage";
pub const COMPACT_NOW: &str = "Compact now";
pub const COMPACT_HINT: &str = "Compact this conversation's context";
pub const COMPACT_WAIT: &str = "Wait for the current operation to finish";
const HEADLINE_TEXT: TextStep = PX_12;
const DETAIL_TEXT: TextStep = PX_11;
const LINE: f32 = 16.;
const BUTTON_TOP: f32 = 6.;
const BUTTON_PAD_X: f32 = 8.;
const BUTTON_PAD_Y: f32 = 4.;
const RING: f32 = 13.;
const OFF_OPACITY: f32 = 0.4;

pub(super) struct ContextState {
    pub(super) usage: Option<ContextUsage>,
    pub(super) worktree_removed: bool,
    hovered: bool,
    pub(super) open: bool,
    anchor: AnchorSlot,
    focus: ButtonFocus,
}

impl ContextState {
    pub(super) fn new(cx: &mut gpui::App) -> Self {
        Self {
            usage: None,
            worktree_removed: false,
            hovered: false,
            open: false,
            anchor: AnchorSlot::default(),
            focus: ButtonFocus::new(cx),
        }
    }
}

fn tone(ratio: f64) -> MeterTone {
    usage_tone(ratio * 100.).into()
}

impl Composer {
    pub(super) fn compact(&mut self, cx: &mut Context<Self>) {
        self.context.open = false;
        let Some(session_id) = self.send_state_session() else {
            return;
        };
        let request = self.machine.request::<SessionsCompact>(
            SessionCompactParams {
                session_id,
                app: None,
            },
            cx,
        );
        cx.spawn(async move |composer, cx| {
            if let Err(error) = request.await {
                let _ = composer.update(cx, |composer, cx| {
                    composer.file_notice = Some(format!("Compacting failed: {error}"));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_context(
        &self,
        compact: bool,
        theme: &Theme,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let usage = self.context.usage.as_ref()?;
        let ratio = context_ratio(Some(usage))?;
        let shown = context_tooltip(usage);
        let percent = context_percent(Some(usage)).map_or_else(String::new, |p| format!("{p}%"));
        let can_compact = !self.context.worktree_removed && can_compact(&self.send_state.harness);
        let open = self.context.open && can_compact;
        let look = MeterLook {
            ring_size: px(RING),
            ..MeterLook::minicode(theme)
        };
        let ring = UsageMeter::ring(ratio as f32, tone(ratio), look);
        let label = format!("{}, {}", shown.headline, shown.detail);
        let focus_ring = self
            .context
            .focus
            .is_focus_visible(window)
            .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent));
        let meter = super::footer::plain_button("composer-context", open, theme)
            .named(
                Role::Button,
                if can_compact {
                    format!("{label}. Open context actions")
                } else {
                    label
                },
            )
            .when(can_compact, |meter| {
                meter
                    .tooltip(tooltip(CONTEXT_USAGE))
                    .track_button(&self.context.focus)
                    .on_click(cx.listener(|composer, _, _, cx| {
                        composer.context.open = !composer.context.open;
                        cx.notify();
                    }))
            })
            .on_hover(cx.listener(|composer, hovered: &bool, _, cx| {
                composer.context.hovered = *hovered;
                cx.notify();
            }))
            .children(focus_ring)
            .child(ring)
            .when(!compact, |meter| meter.child(percent));
        let busy = self.busy;
        let popover = (self.context.hovered || open).then(|| {
            let dismiss = cx.entity().downgrade();
            let (fill, strong) = (theme.fill_control, theme.fill_strong);
            let popover = minicode_ui::menu::picker::picker_popover(
                "composer-context-popover",
                Anchor::Slot(self.context.anchor.clone()),
            )
            .options(PopoverOptions {
                side: Side::Top,
                align: Align::End,
                viewport_margin: px(0.),
                ..PopoverOptions::default()
            })
            .on_dismiss(move |reason, window, cx| {
                let _ = dismiss.update(cx, |composer, cx| {
                    composer.context.open = false;
                    if reason == Dismiss::Escape {
                        composer.context.focus.focus(window, cx);
                    }
                    cx.notify();
                });
            });
            let popover = if open { popover.autofocus() } else { popover };
            popover.child(
                minicode_ui::menu::picker::picker_card()
                    .debug_selector(|| "composer-context-popover".to_owned())
                    .whitespace_nowrap()
                    .child(
                        div()
                            .text_step(HEADLINE_TEXT)
                            .line_height(px(LINE))
                            .text_color(theme.text)
                            .child(shown.headline.clone()),
                    )
                    .child(
                        div()
                            .text_step(DETAIL_TEXT)
                            .line_height(px(LINE))
                            .text_color(theme.text_tertiary)
                            .child(shown.detail.clone()),
                    )
                    .when(open, |content| {
                        content.child(
                            div()
                                .id("composer-compact")
                                .debug_selector(|| "composer-compact".to_owned())
                                .mt(px(BUTTON_TOP))
                                .w_full()
                                .flex()
                                .justify_center()
                                .px(px(BUTTON_PAD_X))
                                .py(px(BUTTON_PAD_Y))
                                .rounded(RADIUS_DESKTOP.sm)
                                .bg(fill)
                                .text_step(DETAIL_TEXT)
                                .text_color(theme.text)
                                .named(Role::Button, COMPACT_NOW)
                                .tooltip(tooltip(if busy { COMPACT_WAIT } else { COMPACT_HINT }))
                                .when(busy, |button| button.opacity(OFF_OPACITY))
                                .when(!busy, |button| {
                                    button
                                        .hover(move |button| button.bg(strong))
                                        .cursor_pointer()
                                        .reachable(minicode_ui::focus::minicode_outline(theme))
                                        .on_click(
                                            cx.listener(|composer, _, _, cx| composer.compact(cx)),
                                        )
                                })
                                .child(COMPACT_NOW),
                        )
                    }),
            )
        });
        Some(
            div()
                .relative()
                .flex_none()
                .child(self.context.anchor.probe())
                .child(meter)
                .children(popover)
                .into_any_element(),
        )
    }
}
