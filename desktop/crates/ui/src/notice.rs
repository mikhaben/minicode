use crate::focus::ButtonStop;
use crate::focus::{Reachable, minicode_outline};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, deferred, div, prelude::FluentBuilder, px,
};
use minicode_theme::{OPACITY, RADIUS_DESKTOP, SHADOW_PANEL};

use crate::a11y::Named;
use crate::icon::{Glyph, HugeIcon, Icon};
use crate::locator::{Target, locator};
use crate::motion::CubicBezier;
use crate::popover::{frost, frost_border};
use crate::redraw::redraw_next_frame;
use crate::screenshot;
use crate::theme::theme;
use crate::type_scale::{PX_11, PX_12, PX_13, TextStep, TypeScaled};

pub const NOTICE_TOP: Pixels = px(88.);
pub const STACK_WIDTH: Pixels = px(340.);
const STACK_EDGE: Pixels = px(12.);
const STACK_GAP: Pixels = px(8.);
const HEADER_MIN_HEIGHT: Pixels = px(40.);
const PADDING_X: Pixels = px(12.);
const TITLE_TEXT: TextStep = PX_12;
const NAME_TEXT: TextStep = PX_13;
const HINT_TEXT: TextStep = PX_11;
const MARK_SIZE: Pixels = px(14.);
const MARK_STROKE: f32 = 1.75;
const DISMISS_SIZE: Pixels = px(24.);
const DISMISS_ICON: Pixels = px(12.);
const DISMISS_STROKE: f32 = 2.;
pub const ENTRANCE: Duration = Duration::from_millis(180);
pub const ENTRANCE_EASE: CubicBezier = CubicBezier::new(0.22, 1., 0.36, 1.);
pub const ENTRANCE_TRAVEL: Pixels = px(8.);
pub(crate) const LAYER_PRIORITY: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeTone {
    Neutral,
    Warn,
    Error,
}

#[derive(IntoElement, Default)]
pub struct NoticeStack {
    children: Vec<AnyElement>,
    right_inset: Pixels,
}

impl NoticeStack {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn right_inset(mut self, inset: Pixels) -> Self {
        self.right_inset = inset;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }
}

impl ParentElement for NoticeStack {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for NoticeStack {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let viewport = window.viewport_size();
        let width = STACK_WIDTH.min(viewport.width - self.right_inset - STACK_EDGE * 2.);
        deferred(
            div()
                .id("notice-stack")
                .children(crate::locator::surface(cx, "notice-stack", "Notices"))
                .absolute()
                .top(NOTICE_TOP)
                .right(self.right_inset + STACK_EDGE)
                .w(width)
                .max_h(viewport.height - NOTICE_TOP - STACK_EDGE)
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(STACK_GAP)
                .children(self.children),
        )
        .with_priority(LAYER_PRIORITY)
    }
}

type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

struct Dismiss {
    label: SharedString,
    icon: HugeIcon,
    disabled: bool,
    handler: Handler,
}

#[derive(IntoElement)]
pub struct NoticeShell {
    id: ElementId,
    label: SharedString,
    title: SharedString,
    tone: NoticeTone,
    icon: Option<Glyph>,
    open_header: bool,
    header_actions: Vec<AnyElement>,
    dismiss: Option<Dismiss>,
    actions: Vec<AnyElement>,
    footer: Option<AnyElement>,
    children: Vec<AnyElement>,
}

impl NoticeShell {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            title: title.into(),
            tone: NoticeTone::Neutral,
            icon: None,
            open_header: false,
            header_actions: Vec::new(),
            dismiss: None,
            actions: Vec::new(),
            footer: None,
            children: Vec::new(),
        }
    }

    pub fn tone(mut self, tone: NoticeTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn icon(mut self, glyph: impl Into<Glyph>) -> Self {
        self.icon = Some(glyph.into());
        self
    }

    pub fn open_header(mut self) -> Self {
        self.open_header = true;
        self
    }

    pub fn header_action(mut self, element: impl IntoElement) -> Self {
        self.header_actions.push(element.into_any_element());
        self
    }

    pub fn on_dismiss(
        mut self,
        label: impl Into<SharedString>,
        disabled: bool,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.dismiss = Some(Dismiss {
            label: label.into(),
            icon: HugeIcon::X,
            disabled,
            handler: Rc::new(handler),
        });
        self
    }

    pub fn on_hide(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.dismiss = Some(Dismiss {
            label: "Hide".into(),
            icon: HugeIcon::Minus,
            disabled: false,
            handler: Rc::new(handler),
        });
        self
    }

    pub fn action(mut self, element: impl IntoElement) -> Self {
        self.actions.push(element.into_any_element());
        self
    }

    pub fn footer(mut self, element: impl IntoElement) -> Self {
        self.footer = Some(element.into_any_element());
        self
    }
}

impl ParentElement for NoticeShell {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

pub fn entrance(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> f32 {
    let opened = *window
        .use_keyed_state(id.into(), cx, |_, cx| cx.background_executor().now())
        .read(cx);
    if cx.reduce_motion() || screenshot::capturing(cx) {
        return 1.;
    }
    let elapsed = cx
        .background_executor()
        .now()
        .saturating_duration_since(opened);
    let progress = ENTRANCE_EASE.at(elapsed.as_secs_f32() / ENTRANCE.as_secs_f32());
    if progress < 1. {
        redraw_next_frame(window);
    }
    progress
}

impl RenderOnce for NoticeShell {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let progress = entrance(self.id.clone(), window, cx);
        let theme = theme(cx);
        let radius = RADIUS_DESKTOP.lg;
        let header_ink: Hsla = match self.tone {
            NoticeTone::Neutral => theme.text,
            NoticeTone::Warn => theme.needs,
            NoticeTone::Error => theme.failed,
        };
        let mark = self.icon.or(match self.tone {
            NoticeTone::Neutral => None,
            NoticeTone::Warn => Some(HugeIcon::TriangleAlert.into()),
            NoticeTone::Error => Some(HugeIcon::CircleAlert.into()),
        });
        let open_header = self.open_header;
        let mark = mark.filter(|_| !open_header);
        let rule = theme.stroke_separator;
        let dismiss = self.dismiss.map(|dismiss| {
            let faint = theme.text_faint;
            let hover_ink = theme.text;
            let hover_fill = theme.fill_control;
            let dismiss_id = SharedString::from(format!("{}-dismiss", self.id));
            let selector = dismiss_id.clone();
            let locator = locator(
                cx,
                Target::Press,
                Some(dismiss_id.clone()),
                dismiss.label.clone(),
            );
            let button = div()
                .id(dismiss_id)
                .debug_selector(move || selector.to_string())
                .named(Role::Button, dismiss.label)
                .children(locator)
                .group("notice-dismiss")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(DISMISS_SIZE)
                .rounded(RADIUS_DESKTOP.sm);
            let icon = Icon::new(dismiss.icon, DISMISS_ICON, faint).stroke(DISMISS_STROKE);
            if dismiss.disabled {
                button.opacity(OPACITY.disabled).child(icon)
            } else {
                let handler = dismiss.handler;
                button
                    .cursor_pointer()
                    .button_stop()
                    .hover(move |style| style.bg(hover_fill))
                    .child(icon.group_hover_color("notice-dismiss", hover_ink))
                    .on_click(move |event, window, cx| handler(event, window, cx))
            }
        });
        let role = if self.tone == NoticeTone::Error {
            Role::Alert
        } else {
            Role::Status
        };
        let mut rows = div().flex().flex_col();
        for (index, child) in self.children.into_iter().enumerate() {
            rows = rows.child(
                div()
                    .when(index > 0, |row| row.border_t_1().border_color(rule))
                    .child(child),
            );
        }
        div()
            .id(self.id.clone())
            .named(role, self.label.clone())
            .relative()
            .children(crate::locator::surface(cx, self.id.to_string(), self.label))
            .flex_none()
            .overflow_hidden()
            .rounded(radius)
            .shadow(vec![SHADOW_PANEL])
            .opacity(progress)
            .top(-ENTRANCE_TRAVEL * (1. - progress))
            .text_color(theme.text)
            .child(frost(radius, cx))
            .child(
                div()
                    .relative()
                    .m(px(1.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .map(|header| match open_header {
                                true => header.pl(PADDING_X).pr(px(8.)).pt(px(8.)),
                                false => header
                                    .min_h(HEADER_MIN_HEIGHT)
                                    .border_b_1()
                                    .border_color(rule)
                                    .px(PADDING_X)
                                    .py(px(8.)),
                            })
                            .text_color(header_ink)
                            .when_some(mark, |header, glyph| {
                                header.child(
                                    Icon::new(glyph, MARK_SIZE, header_ink).stroke(MARK_STROKE),
                                )
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_step(TITLE_TEXT)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.title),
                            )
                            .child(
                                div()
                                    .ml_auto()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(px(8.))
                                    .text_color(theme.text)
                                    .children(self.header_actions)
                                    .children(dismiss),
                            ),
                    )
                    .child(rows)
                    .when(!self.actions.is_empty(), |shell| {
                        shell.child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .border_t_1()
                                .border_color(rule)
                                .px(PADDING_X)
                                .py(px(10.))
                                .children(self.actions.into_iter().map(|action| {
                                    div().flex_1().flex().flex_col().text_center().child(action)
                                })),
                        )
                    })
                    .when_some(self.footer, |shell, footer| {
                        shell.child(
                            div()
                                .border_t_1()
                                .border_color(rule)
                                .px(PADDING_X)
                                .py(px(8.))
                                .text_step(HINT_TEXT)
                                .text_color(theme.text_secondary)
                                .child(footer),
                        )
                    }),
            )
            .child(frost_border(radius, cx))
    }
}

#[derive(IntoElement)]
pub struct NoticeRow {
    id: ElementId,
    icon: AnyElement,
    name: SharedString,
    on_open: Option<Handler>,
    end: Vec<AnyElement>,
    below: Option<AnyElement>,
}

impl NoticeRow {
    pub fn new(
        id: impl Into<ElementId>,
        icon: impl IntoElement,
        name: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon: icon.into_any_element(),
            name: name.into(),
            on_open: None,
            end: Vec::new(),
            below: None,
        }
    }

    pub fn on_open(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open = Some(Rc::new(handler));
        self
    }

    pub fn below(mut self, element: impl IntoElement) -> Self {
        self.below = Some(element.into_any_element());
        self
    }
}

impl ParentElement for NoticeRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.end.extend(elements);
    }
}

impl RenderOnce for NoticeRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let name = div()
            .id(self.id)
            .min_w_0()
            .flex_1()
            .truncate()
            .text_step(NAME_TEXT)
            .font_weight(FontWeight::MEDIUM)
            .child(self.name.clone());
        let name = match self.on_open {
            Some(handler) => name
                .named(Role::Link, self.name)
                .cursor_pointer()
                .reachable(minicode_outline(theme))
                .hover(|style| style.underline())
                .on_click(move |event, window, cx| handler(event, window, cx)),
            None => name,
        };
        div()
            .px(PADDING_X)
            .py(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.icon)
                    .child(name)
                    .children(self.end),
            )
            .when_some(self.below, |row, below| {
                row.child(
                    div()
                        .mt(px(6.))
                        .text_step(HINT_TEXT)
                        .line_height(gpui::relative(1.625))
                        .text_color(theme.text_secondary)
                        .child(below),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, FocusHandle, Render, TestAppContext};
    use std::cell::Cell;

    struct Titles {
        focus: FocusHandle,
        opened: Rc<Cell<usize>>,
    }

    impl Render for Titles {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let opened = self.opened.clone();
            div()
                .track_focus(&self.focus)
                .on_key_down(crate::focus::traverse)
                .child(
                    NoticeRow::new("approval-title", div(), "Approval conversation")
                        .on_open(move |_, _, _| opened.set(opened.get() + 1)),
                )
                .child(NoticeRow::new("plain-title", div(), "Status only"))
        }
    }

    #[gpui::test]
    fn tab_reaches_an_actionable_notice_title_and_enter_and_space_open_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ))
        });
        let opened = Rc::new(Cell::new(0));
        let (view, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            Titles {
                focus: cx.focus_handle(),
                opened: opened.clone(),
            }
        });
        cx.simulate_a11y_activation();
        cx.update(|window, cx| window.focus(&view.read(cx).focus.clone(), cx));
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        assert_eq!(
            cx.update(|window, _| crate::a11y::Tree::read(window).expect("tree").focused())
                .map(|control| control.name),
            Some("Approval conversation".into())
        );
        for (key, expected) in [("enter", 1), ("space", 2)] {
            cx.simulate_keystrokes(key);
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(key).expect("key"),
            });
            assert_eq!(opened.get(), expected);
        }
    }
}
