use gpui::{
    AnyElement, AppContext, ClickEvent, Context, CursorStyle, DragMoveEvent, Empty, Entity,
    EventEmitter, Global, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseUpEvent, ParentElement, Pixels, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, canvas, div,
    prelude::FluentBuilder, px,
};
use minicode_connection::minicode_protocol::ForgeId;
use minicode_connection::minicode_protocol::inbox::{
    self, InboxItem, InboxItemGet, InboxItemParams, ItemRef,
};
use minicode_connection::minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::theme::theme;

use crate::inbox::detail::{DetailContext, DetailEvent, InboxDetail};
use crate::inbox::state::InboxState;
use minicode_source_control::changes::spinner;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_12, TypeScaled};

pub const MIN_WIDTH: f32 = 360.;
pub const DEFAULT_WIDTH: f32 = 520.;
const MAX_SHARE: f32 = 0.65;
const SASH: f32 = 8.;

#[derive(Clone, Copy)]
struct PanelWidth(f32);

impl Global for PanelWidth {}

#[derive(Clone, Copy)]
struct PanelSash;

impl Render for PanelSash {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub fn kind_word(kind: WorkItemKind) -> &'static str {
    if kind == WorkItemKind::Pr {
        "pull request"
    } else {
        "issue"
    }
}

pub fn panel_width(width: f32, viewport: f32) -> f32 {
    let max = MIN_WIDTH.max((viewport * MAX_SHARE).round());
    width.round().clamp(MIN_WIDTH, max)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkedPanelEvent {
    Close,
    OpenSession(String),
}

pub struct LinkedPanel {
    target: LinkedWorkItem,
    cwd: String,
    state: Entity<InboxState>,
    item: Option<InboxItem>,
    error: Option<String>,
    detail: Option<Entity<InboxDetail>>,
    visible: bool,
    window_active: bool,
    width: f32,
    resizing: Option<(Pixels, f32)>,
    _read: Option<Task<()>>,
    _detail: Option<Subscription>,
    _window: [Subscription; 2],
}

impl EventEmitter<LinkedPanelEvent> for LinkedPanel {}

impl LinkedPanel {
    pub fn new(
        target: LinkedWorkItem,
        cwd: String,
        state: Entity<InboxState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let width = cx
            .try_global::<PanelWidth>()
            .map_or(DEFAULT_WIDTH, |width| width.0);
        let activation = cx.observe_window_activation(window, |panel, window, cx| {
            panel.window_active = window.is_window_active() && window.is_visible();
            panel.sync_polling(cx);
        });
        let visibility = cx.observe_window_visibility(window, |panel, _, window, cx| {
            panel.window_active = window.is_window_active() && window.is_visible();
            panel.sync_polling(cx);
        });
        let mut panel = Self {
            target,
            cwd,
            state,
            item: None,
            error: None,
            detail: None,
            visible: true,
            window_active: window.is_window_active() && window.is_visible(),
            width,
            resizing: None,
            _read: None,
            _detail: None,
            _window: [activation, visibility],
        };
        panel.read(window, cx);
        panel
    }

    pub fn target(&self) -> &LinkedWorkItem {
        &self.target
    }

    pub fn detail(&self) -> Option<&Entity<InboxDetail>> {
        self.detail.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible != visible {
            self.visible = visible;
            self.sync_polling(cx);
        }
    }

    fn sync_polling(&mut self, cx: &mut Context<Self>) {
        let checks = self
            .detail
            .as_ref()
            .and_then(|detail| detail.read(cx).pr()?.checks.clone());
        if let Some(checks) = checks {
            let polling = self.visible && self.window_active;
            checks.update(cx, |checks, cx| checks.set_polling(polling, cx));
        }
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = self.state.read(cx).machine().request::<InboxItemGet>(
            InboxItemParams {
                provider: ForgeId::new("github"),
                item: ItemRef {
                    cwd: Some(self.cwd.clone()),
                    repo: Some(self.target.repo.clone()),
                    kind: Some(match self.target.kind {
                        WorkItemKind::Pr => inbox::WorkItemKind::Pr,
                        _ => inbox::WorkItemKind::Issue,
                    }),
                    number: Some(self.target.number),
                },
                force: None,
            },
            cx,
        );
        self._read = Some(cx.spawn_in(window, async move |panel, cx| {
            let answer = request.await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                match answer {
                    Ok(item) => {
                        let item = InboxItem {
                            project_path: panel.cwd.clone(),
                            provider: ForgeId::new("github"),
                            ..item
                        };
                        panel.show(item, window, cx);
                    }
                    Err(error) => panel.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn show(&mut self, item: InboxItem, window: &mut Window, cx: &mut Context<Self>) {
        self.item = Some(item.clone());
        let state = self.state.clone();
        let context = DetailContext {
            panel: true,
            cwd: self.cwd.clone(),
            ..DetailContext::default()
        };
        let detail = cx.new(|cx| InboxDetail::new(item, state, context, window, cx));
        self._detail = Some(cx.subscribe(&detail, |panel, _, event, cx| match event {
            DetailEvent::ItemChanged(next) => panel.item = Some((**next).clone()),
            DetailEvent::OpenSession(id) => cx.emit(LinkedPanelEvent::OpenSession(id.clone())),
            _ => {}
        }));
        self.detail = Some(detail);
        self.sync_polling(cx);
    }

    fn resize(&mut self, width: f32, window: &Window, cx: &mut Context<Self>) {
        self.width = panel_width(width, f32::from(window.viewport_size().width));
        cx.notify();
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme(cx);
        if let Some(detail) = &self.detail {
            return detail
                .clone()
                .cached(gpui::StyleRefinement::default().size_full())
                .into_any_element();
        }
        if let Some(error) = &self.error {
            let url = self.target.url.clone();
            let hover = theme.fill_subtle;
            return div()
                .flex()
                .size_full()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .px(px(32.))
                .child(Icon::new(HugeIcon::CircleX, px(20.), theme.failed))
                .child(
                    div()
                        .id("linked-panel-error")
                        .role(Role::Alert)
                        .max_w(px(384.))
                        .text_center()
                        .text_step(PX_12)
                        .text_color(theme.text_tertiary)
                        .child(error.clone()),
                )
                .child(
                    div()
                        .id("linked-panel-open-github")
                        .named(Role::Button, "Open on GitHub")
                        .flex()
                        .h(px(28.))
                        .items_center()
                        .gap(px(6.))
                        .rounded(RADIUS_DESKTOP.sm)
                        .border_1()
                        .border_color(theme.stroke_strong)
                        .px(px(12.))
                        .text_step(PX_12)
                        .text_color(theme.text_secondary)
                        .cursor_pointer()
                        .reachable(minicode_outline(&theme))
                        .hover(move |button| button.bg(hover))
                        .on_click(move |_, _, cx| cx.open_url(&url))
                        .child(Icon::new(
                            HugeIcon::ExternalLink,
                            px(14.),
                            theme.text_secondary,
                        ))
                        .child("Open on GitHub"),
                )
                .into_any_element();
        }
        div()
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .child(spinner("linked-panel-loading", 16., theme.text_faint))
            .into_any_element()
    }
}

impl Render for LinkedPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let kind = kind_word(self.target.kind);
        let number = self.target.number;
        let resizing = self.resizing.is_some();
        let sash_hover = theme.fill_control;
        let close_hover = theme.fill_control;
        let body = self.render_body(cx);
        div()
            .id("linked-work-item-panel")
            .named(
                Role::Region,
                SharedString::from(format!("Linked {kind} #{number}")),
            )
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .min_h_0()
            .w(px(self.width))
            .max_w_full()
            .when(window.viewport_size().width <= px(950.), |panel| {
                panel
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .bg(theme.bg)
                    .occlude()
            })
            .text_color(theme.text)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(LinkedPanelEvent::Close);
                }
            }))
            .on_drag_move::<PanelSash>(cx.listener(
                |panel, event: &DragMoveEvent<PanelSash>, window, cx| {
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
                                        cx.set_global(PanelWidth(panel.width));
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
            .child(
                div()
                    .id("linked-panel-sash")
                    .named(
                        Role::Splitter,
                        SharedString::from(format!("Resize linked {kind} panel")),
                    )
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
                    .on_drag(PanelSash, |sash, _, _, cx| {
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
                            cx.set_global(PanelWidth(DEFAULT_WIDTH));
                            cx.notify();
                        }
                    })),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .flex_col()
                    .border_l_1()
                    .border_color(theme.stroke_separator)
                    .child(
                        div().absolute().top(px(5.)).right(px(8.)).child(
                            div()
                                .id("linked-panel-close")
                                .named(
                                    Role::Button,
                                    SharedString::from(format!("Close {kind} panel")),
                                )
                                .tooltip(minicode_ui::tooltip::tooltip(format!(
                                    "Close {kind} panel"
                                )))
                                .flex()
                                .size(px(26.))
                                .items_center()
                                .justify_center()
                                .rounded(RADIUS_DESKTOP.sm)
                                .cursor_pointer()
                                .reachable(minicode_outline(&theme))
                                .hover(move |button| button.bg(close_hover))
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(LinkedPanelEvent::Close)),
                                )
                                .child(Icon::new(
                                    HugeIcon::PanelLeft,
                                    px(14.),
                                    theme.text_tertiary,
                                )),
                        ),
                    )
                    .child(div().flex_1().min_h_0().min_w_0().child(body)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_keeps_between_360_and_65_percent_of_the_window() {
        assert_eq!(panel_width(200., 1600.), 360.);
        assert_eq!(panel_width(1500., 1600.), 1040.);
        assert_eq!(panel_width(700., 400.), 360.);
        assert_eq!(panel_width(600.4, 1600.), 600.);
    }
}
