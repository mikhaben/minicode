use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, Div, Element, ElementId, Entity,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, ParentElement, Pixels, Stateful,
    Style, Styled, Window, div, prelude::*, px, size,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::type_scale::{PX_12, TypeScaled};

use super::Composer;
use crate::usage_footer::UsageFooter;

pub const COMPOSER_FOOTER: &str = "composer-footer";
pub const FOOTER_DIVIDER: &str = "composer-footer-divider";
pub const NARROWEST_CONVERSATION: f32 = 392.;
const FOOTER_HEIGHT: f32 = 24.;
pub(crate) const FOOTER_GAP: f32 = 4.;
pub(crate) const FOOTER_PAD_X: f32 = 2.;
const FOOTER_TOP: f32 = 6.;
pub(crate) const PLAIN_HEIGHT: f32 = 24.;
pub(crate) const PLAIN_PAD_X: f32 = 6.;
pub(crate) const PLAIN_GAP: f32 = 6.;
pub(crate) const SHRINKS_FIRST: f32 = 1000.;
const SEPARATOR_HEIGHT: f32 = 12.;
const SEPARATOR_MARGIN: f32 = 4.;

pub(crate) fn footer_row(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .flex()
        .flex_none()
        .min_w_0()
        .items_center()
        .gap(px(FOOTER_GAP))
        .h(px(FOOTER_HEIGHT))
        .mt(px(FOOTER_TOP))
        .px(px(FOOTER_PAD_X))
}

pub(crate) fn plain_ink(theme: &Theme) -> gpui::Hsla {
    theme.text_tertiary
}

pub(crate) fn plain_button(
    id: impl Into<gpui::SharedString>,
    on: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let id: gpui::SharedString = id.into();
    let (hover_fill, hover_ink) = (theme.fill_hover, theme.text_secondary);
    let selector = id.to_string();
    div()
        .id(id.clone())
        .debug_selector(move || selector.clone())
        .group(id)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(PLAIN_GAP))
        .h(px(PLAIN_HEIGHT))
        .px(px(PLAIN_PAD_X))
        .rounded(RADIUS_DESKTOP.sm)
        .whitespace_nowrap()
        .text_step(PX_12)
        .text_color(if on { theme.text } else { plain_ink(theme) })
        .when(on, |button| button.bg(hover_fill))
        .cursor_pointer()
        .hover(move |button| button.bg(hover_fill).text_color(hover_ink))
}

fn separator(theme: &Theme) -> AnyElement {
    div()
        .debug_selector(|| FOOTER_DIVIDER.to_owned())
        .flex_none()
        .w(px(1.))
        .h(px(SEPARATOR_HEIGHT))
        .mx(px(SEPARATOR_MARGIN))
        .bg(theme.text_faint)
        .into_any_element()
}

impl Composer {
    pub fn layout_bounds(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.layout_frame.bounds()
    }

    pub fn show_status(&mut self, status: Entity<UsageFooter>, cx: &mut Context<Self>) {
        if self
            .status
            .as_ref()
            .is_some_and(|(shown, _)| shown == &status)
        {
            return;
        }
        let observed = cx.observe(&status, |_, _, cx| cx.notify());
        self.status = Some((status, observed));
        cx.notify();
    }

    pub(super) fn render_footer(
        &mut self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        FooterLayout {
            composer: cx.entity(),
            theme: *theme,
            child: None,
        }
        .into_any_element()
    }

    fn render_footer_row(
        &mut self,
        compact: bool,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let status = self.status.as_ref().map(|(status, _)| status.clone());
        let usage = status.as_ref().and_then(|status| {
            status.update(cx, |status, cx| status.usage_entry(compact, window, cx))
        });
        let terminal = status.as_ref().map(|status| {
            status.update(cx, |status, cx| {
                status.footer_terminal_entry(compact, window, cx)
            })
        });
        let model: Vec<AnyElement> = self.render_model_controls(compact, theme, window, cx);
        let lead = usage.is_some() && !model.is_empty();
        footer_row(COMPOSER_FOOTER)
            .mt_0()
            .w_full()
            .children(usage)
            .children(lead.then(|| separator(theme)))
            .children(model)
            .child(div().flex_1())
            .children(terminal)
            .children(self.render_jobs_entry(compact, theme, window, cx))
            .children(self.render_context(compact, theme, window, cx))
            .into_any_element()
    }
}

struct FooterLayout {
    composer: Entity<Composer>,
    theme: Theme,
    child: Option<AnyElement>,
}

impl IntoElement for FooterLayout {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for FooterLayout {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            flex_shrink: 0.,
            ..Style::default()
        };
        style.size.height = px(FOOTER_HEIGHT).into();
        style.min_size.width = px(0.).into();
        style.margin.top = px(FOOTER_TOP).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut child = self.composer.update(cx, |composer, cx| {
            composer.render_footer_row(false, &self.theme, window, cx)
        });
        let labelled = child.layout_as_root(
            size(AvailableSpace::MaxContent, AvailableSpace::MinContent),
            window,
            cx,
        );
        if labelled.width > bounds.size.width {
            child = self.composer.update(cx, |composer, cx| {
                composer.render_footer_row(true, &self.theme, window, cx)
            });
        }
        child.layout_as_root(
            size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::Definite(bounds.size.height),
            ),
            window,
            cx,
        );
        child.prepaint_at(bounds.origin, window, cx);
        self.child = Some(child);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = &mut self.child {
            child.paint(window, cx);
        }
    }
}
