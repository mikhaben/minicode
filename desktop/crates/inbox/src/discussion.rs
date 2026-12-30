use gpui::{
    AnyView, AppContext, ClickEvent, Context, CursorStyle, DragMoveEvent, Empty, EventEmitter,
    FontWeight, Global, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseUpEvent,
    ParentElement, Pixels, Render, Role, SharedString, StatefulInteractiveElement, Styled, Window,
    canvas, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::inbox::item_ref;
use minicode_connection::minicode_protocol::inbox::InboxItem;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::theme::theme;
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};

pub const MIN_WIDTH: f32 = 360.;
pub const DEFAULT_WIDTH: f32 = 440.;
const BESIDE: f32 = 650.;
const SASH: f32 = 8.;
const HEADER: f32 = 44.;
pub const RESTART: &str = "Restart conversation";
pub const CLOSE: &str = "Close panel";

#[derive(Clone, Copy)]
struct DiscussionWidth(f32);

impl Global for DiscussionWidth {}

#[derive(Clone, Copy)]
struct DiscussionSash;

impl Render for DiscussionSash {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub fn discussion_width(width: f32, viewport: f32) -> f32 {
    let max = MIN_WIDTH.max(viewport - BESIDE);
    width.round().clamp(MIN_WIDTH, max)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscussionEvent {
    Close,
    Restart,
}

pub struct Discussion {
    label: String,
    body: Option<AnyView>,
    error: Option<String>,
    busy: bool,
    width: f32,
    resizing: Option<(Pixels, f32)>,
}

impl EventEmitter<DiscussionEvent> for Discussion {}

impl Discussion {
    pub fn new(item: &InboxItem, cx: &mut Context<Self>) -> Self {
        Self {
            label: item_ref(item),
            body: None,
            error: None,
            busy: true,
            width: cx
                .try_global::<DiscussionWidth>()
                .map_or(DEFAULT_WIDTH, |width| width.0),
            resizing: None,
        }
    }

    pub fn set_body(&mut self, body: AnyView, cx: &mut Context<Self>) {
        self.body = Some(body);
        self.error = None;
        self.busy = false;
        cx.notify();
    }

    pub fn set_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error);
        self.busy = false;
        cx.notify();
    }

    pub fn set_busy(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        cx.notify();
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn resize(&mut self, width: f32, window: &Window, cx: &mut Context<Self>) {
        self.width = discussion_width(width, f32::from(window.viewport_size().width));
        cx.notify();
    }
}

impl Render for Discussion {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let overlay = f32::from(window.viewport_size().width) < 1100.;
        let resizing = self.resizing.is_some();
        let busy = self.busy;
        let sash_hover = theme.fill_control;
        let button_hover = theme.fill_control;
        let icon_button = |id: &'static str, label: &'static str, icon: HugeIcon| {
            div()
                .id(id)
                .named(Role::Button, label)
                .tooltip(minicode_ui::tooltip::tooltip(label))
                .flex()
                .flex_none()
                .size(px(26.))
                .items_center()
                .justify_center()
                .rounded(RADIUS_DESKTOP.sm)
                .cursor_pointer()
                .reachable(minicode_outline(&theme))
                .hover(move |button| button.bg(button_hover))
                .child(Icon::new(icon, px(14.), theme.text_tertiary))
        };
        div()
            .id("inbox-discussion")
            .debug_selector(|| "inbox-discussion".into())
            .named(
                Role::Region,
                SharedString::from(format!("Ask about {}", self.label)),
            )
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .min_h_0()
            .w(px(self.width))
            .when(overlay, |panel| {
                panel.absolute().inset_0().w_auto().bg(theme.bg)
            })
            .border_l_1()
            .border_color(theme.stroke_separator)
            .on_drag_move::<DiscussionSash>(cx.listener(
                |panel, event: &DragMoveEvent<DiscussionSash>, window, cx| {
                    if let Some((start, width)) = panel.resizing {
                        let next = width - f32::from(event.event.position.x - start);
                        panel.resize(next, window, cx);
                    }
                },
            ))
            .when(resizing, |root| {
                root.child(
                    canvas(|_, _, _| {}, {
                        let entity = cx.entity().downgrade();
                        move |_, _, window, _| {
                            window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                                let _ = entity.update(cx, |panel, cx| {
                                    if panel.resizing.take().is_some() {
                                        cx.set_global(DiscussionWidth(panel.width));
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    })
                    .absolute()
                    .size_0(),
                )
            })
            .when(!overlay, |panel| {
                panel.child(
                    div()
                        .id("inbox-discussion-sash")
                        .debug_selector(|| "inbox-discussion-sash".into())
                        .named(Role::Splitter, "Resize discussion")
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(-4.))
                        .w(px(SASH))
                        .cursor(CursorStyle::ResizeLeftRight)
                        .map(|sash| {
                            if resizing {
                                sash.bg(theme.fill_strong)
                            } else {
                                sash.hover(move |sash| sash.bg(sash_hover))
                            }
                        })
                        .on_drag(DiscussionSash, |sash, _, _, cx| {
                            cx.stop_propagation();
                            cx.new(|_| *sash)
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|panel, event: &MouseDownEvent, _, cx| {
                                panel.resizing = Some((event.position.x, panel.width));
                                cx.notify();
                            }),
                        )
                        .on_click(cx.listener(|panel, event: &ClickEvent, _, cx| {
                            if event.click_count() == 2 {
                                panel.width = DEFAULT_WIDTH;
                                cx.set_global(DiscussionWidth(DEFAULT_WIDTH));
                                cx.notify();
                            }
                        })),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .h(px(HEADER))
                    .items_center()
                    .border_b_1()
                    .border_color(theme.stroke_separator)
                    .px(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_step(PX_13)
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("Ask · {}", self.label)),
                    )
                    .child(
                        icon_button("inbox-discussion-restart", RESTART, HugeIcon::RotateCcw)
                            .when(busy, |button| button.opacity(0.5).cursor_default())
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                if !busy {
                                    panel.set_busy(cx);
                                    cx.emit(DiscussionEvent::Restart);
                                }
                            })),
                    )
                    .child(
                        icon_button("inbox-discussion-close", CLOSE, HugeIcon::PanelLeft)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DiscussionEvent::Close))),
                    ),
            )
            .children(self.error.clone().map(|error| {
                div()
                    .id("inbox-discussion-error")
                    .role(Role::Alert)
                    .p(px(12.))
                    .text_step(PX_12)
                    .text_color(theme.failed)
                    .child(error)
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .children(self.body.clone().map(|body| {
                        body.cached(
                            gpui::StyleRefinement::default()
                                .flex_1()
                                .size_full()
                                .min_h_0()
                                .min_w_0(),
                        )
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Host(gpui::Entity<Discussion>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .relative()
                .flex()
                .child(div().w(px(280.)).h_full().flex_none())
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_1()
                        .h_full()
                        .child(div().flex_1())
                        .child(self.0.clone()),
                )
        }
    }

    #[gpui::test]
    fn a_narrow_discussion_overlays_its_parent_and_hides_the_resize_handle(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_, cx) = cx.add_window_view(|_, cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ));
            Host(cx.new(|_| Discussion {
                label: "#43".into(),
                body: None,
                error: None,
                busy: false,
                width: DEFAULT_WIDTH,
                resizing: None,
            }))
        });
        for (width, expected, resize) in [
            (1099., 819., false),
            (1100., DEFAULT_WIDTH, true),
            (900., 620., false),
        ] {
            cx.simulate_resize(gpui::size(px(width), px(700.)));
            cx.run_until_parked();
            minicode_launch::testing::render_frame(cx);
            let bounds = cx
                .debug_bounds("inbox-discussion")
                .expect("discussion draws");
            assert_eq!(bounds.size.width, px(expected), "window width {width}");
            assert_eq!(
                cx.debug_bounds("inbox-discussion-sash").is_some(),
                resize,
                "window width {width}"
            );
        }
    }

    #[test]
    fn the_discussion_keeps_360_and_leaves_650_beside_it() {
        assert_eq!(discussion_width(200., 1600.), 360.);
        assert_eq!(discussion_width(1200., 1600.), 950.);
        assert_eq!(discussion_width(700., 800.), 360.);
        assert_eq!(discussion_width(500.4, 1600.), 500.);
    }
}
