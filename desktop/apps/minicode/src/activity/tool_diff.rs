use super::*;
use gpui::{Context, FocusHandle, RenderOnce};
use minicode_connection::minicode_protocol::sessions::ToolPreview;
use minicode_ui::focus::{ButtonFocus, TracksButton};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, PopoverOptions, Side};

struct State {
    hovered: bool,
    popup_hovered: bool,
    handoff: bool,
    close: Option<gpui::Task<()>>,
    dismissed: bool,
    anchor: AnchorSlot,
    trigger: ButtonFocus,
    surface: FocusHandle,
    scroll: ScrollHandle,
    drag: minicode_ui::scrollbar::ScrollbarState,
}

const HOVER_HANDOFF: Duration = Duration::from_millis(180);

fn hover(state: &gpui::Entity<State>, popup: bool, over: bool, cx: &mut App) {
    state.update(cx, |state, cx| {
        if popup {
            state.popup_hovered = over;
        } else {
            state.hovered = over;
        }
        state.close = None;
        if over {
            state.dismissed = false;
        }
        state.handoff = !state.hovered && !state.popup_hovered && !state.dismissed;
        if state.handoff {
            state.close = Some(cx.spawn(async move |state, cx| {
                cx.background_executor().timer(HOVER_HANDOFF).await;
                let _ = state.update(cx, |state, cx| {
                    state.handoff = false;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    });
}

#[derive(IntoElement)]
pub(super) struct ToolDiff {
    pub id: String,
    pub tool_id: String,
    pub label: String,
    pub path: CodePath,
    pub preview: Option<ToolPreview>,
    pub cwd: String,
    pub theme: Theme,
    pub mono: SharedString,
    pub open: crate::transcript::OpenPathAction,
    pub child: AnyElement,
}

fn dismiss(state: &gpui::Entity<State>, restore: bool, window: &mut Window, cx: &mut App) {
    state.update(cx, |state, cx| {
        state.dismissed = true;
        state.hovered = false;
        state.popup_hovered = false;
        state.handoff = false;
        state.close = None;
        if restore {
            state.trigger.focus(window, cx);
        }
        cx.notify();
    });
}

impl RenderOnce for ToolDiff {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(
            SharedString::from(format!("{}-state", self.id)),
            cx,
            |_, cx: &mut Context<State>| State {
                hovered: false,
                popup_hovered: false,
                handoff: false,
                close: None,
                dismissed: false,
                anchor: AnchorSlot::default(),
                trigger: ButtonFocus::new(cx),
                surface: cx.focus_handle(),
                scroll: ScrollHandle::new(),
                drag: Default::default(),
            },
        );
        let (anchor, trigger, surface, scroll, drag, shown) = state.update(cx, |state, cx| {
            let active = state.hovered
                || state.popup_hovered
                || state.handoff
                || state.trigger.is_focused(window)
                || state.surface.contains_focused(window, cx);
            if !active {
                state.dismissed = false;
            }
            (
                state.anchor.clone(),
                state.trigger.clone(),
                state.surface.clone(),
                state.scroll.clone(),
                state.drag.clone(),
                self.preview.is_some() && active && !state.dismissed,
            )
        });
        let (hovered, clicked, closed, escaped) =
            (state.clone(), state.clone(), state.clone(), state.clone());
        let trigger_escape = state.clone();
        let popup_hovered = state.clone();
        let enter = surface.clone();
        let id = self.id.clone();
        let selector = format!("tool-diff-{}", self.tool_id);
        let close_selector = format!("{selector}-close");
        let ring = minicode_outline(&self.theme);
        let preview = self.preview.as_ref().filter(|_| shown).map(|preview| {
            minicode_ui::menu::picker::picker_popover(
                SharedString::from(selector.clone()),
                Anchor::Slot(anchor.clone()),
            )
            .options(PopoverOptions {
                width: Some(px(460.)),
                max_height: Some(px(280.)),
                side: Side::Bottom,
                align: Align::Start,
                ..Default::default()
            })
            .on_dismiss(move |reason, window, cx| {
                dismiss(
                    &escaped,
                    reason == minicode_ui::popover::Dismiss::Escape,
                    window,
                    cx,
                )
            })
            .child(
                minicode_ui::menu::picker::picker_card()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .named(
                        gpui::Role::Dialog,
                        format!("Change preview: {}", self.label),
                    )
                    .track_focus(&surface)
                    .on_hover(move |over, _, cx| hover(&popup_hovered, true, *over, cx))
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .pb(px(6.))
                            .child(div().flex_1().child("Change preview"))
                            .child(
                                div()
                                    .id(SharedString::from(close_selector.clone()))
                                    .debug_selector(move || close_selector.clone())
                                    .named(gpui::Role::Button, "Close preview")
                                    .reachable(ring)
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        dismiss(&closed, true, window, cx)
                                    })
                                    .child(Icon::new(
                                        HugeIcon::X,
                                        px(14.),
                                        self.theme.text_tertiary,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .min_h_0()
                            .child(
                                div()
                                    .id(SharedString::from(format!("{}-lines", self.id)))
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&scroll)
                                    .child(crate::transcript::write_preview(
                                        &self.tool_id,
                                        preview,
                                        &self.cwd,
                                        &self.theme,
                                        &self.mono,
                                        usize::MAX,
                                    )),
                            )
                            .child(minicode_ui::scrollbar::scroll_handle_bar(
                                &scroll,
                                &drag,
                                minicode_ui::scrollbar::ScrollbarColors::minicode(&self.theme),
                            )),
                    ),
            )
        });
        div()
            .id(SharedString::from(self.id))
            .debug_selector(move || id.clone())
            .track_button(&trigger)
            .named(gpui::Role::Button, format!("Open {}", self.label))
            .focus_visible(move |style| style.outline(ring.width, ring.offset, ring.color))
            .cursor_pointer()
            .min_w_0()
            .on_hover(move |over, _, cx| hover(&hovered, false, *over, cx))
            .on_key_down(move |event, window, cx| {
                if event.keystroke.key == "escape" && shown {
                    dismiss(&trigger_escape, true, window, cx);
                    cx.stop_propagation();
                }
                if event.keystroke.key == "down" && shown {
                    window.focus(&enter, cx);
                    cx.stop_propagation();
                }
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                dismiss(&clicked, false, window, cx);
                (self.open)(&self.path, window, cx);
            })
            .child(anchor.probe())
            .child(self.child)
            .children(preview)
    }
}
