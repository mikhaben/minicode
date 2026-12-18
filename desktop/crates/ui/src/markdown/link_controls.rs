use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ClickEvent, Element, ElementId, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, MouseButton, Pixels, Role, SharedString, Styled,
    TextLayout, UnderlineStyle, Window, canvas, div, point, prelude::*, px, size,
};
use std::cell::RefCell;
use std::rc::Rc;

use super::link_status::{REFERENCE_ICON, reference_mark};
use super::{
    ChipRows, Font, GlyphMetrics, Handlers, InlineCodeHeight, InlineCodeLook, MarkdownLook,
};
use crate::{
    a11y::Named,
    code_block::CodePath,
    focus::{ButtonFocus, RING_WIDTH, TracksButton},
};

impl super::Markdown {
    pub fn web_context_menu(mut self) -> Self {
        self.handlers.web_context_menu = true;
        self
    }
}

#[derive(Clone)]
pub(super) enum Target {
    File(CodePath),
    Link(String),
}

impl Target {
    fn open(&self, handlers: &Handlers, window: &mut Window, cx: &mut App) {
        match self {
            Self::File(path) => {
                if let Some(open) = &handlers.inline_code_path {
                    open(path, window, cx);
                }
            }
            Self::Link(target) => {
                if let Some(open) = &handlers.link {
                    open(target, window, cx);
                }
            }
        }
    }

    fn menu(
        &self,
        handlers: &Handlers,
        at: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
        opened: &Rc<RefCell<Option<OpenLinkMenu>>>,
        owner: gpui::EntityId,
    ) -> bool {
        match self {
            Self::Link(target)
                if handlers.web_context_menu
                    && (target.starts_with("https://") || target.starts_with("http://")) =>
            {
                *opened.borrow_mut() = Some(OpenLinkMenu {
                    url: target.clone(),
                    at,
                    focus: window.focused(cx),
                    handlers: handlers.clone(),
                });
                cx.notify(owner);
                true
            }
            Self::File(path) => handlers
                .path_menu
                .as_ref()
                .map(|menu| menu(path, at, window, cx))
                .is_some(),
            Self::Link(target) => handlers
                .link_menu
                .as_ref()
                .map(|menu| menu(target, at, window, cx))
                .is_some(),
        }
    }
}

#[derive(Clone)]
pub(super) struct TextLink {
    pub range: std::ops::Range<usize>,
    pub label: String,
    pub target: Target,
    pub leading: Pixels,
    pub forge: Option<SharedString>,
}

pub struct TextLinkSpan {
    pub range: std::ops::Range<usize>,
    pub label: String,
    pub target: String,
    pub leading: Pixels,
}

#[expect(
    clippy::too_many_arguments,
    reason = "the caller owns layout, appearance and link actions"
)]
pub fn web_text_links(
    id: impl Into<ElementId>,
    child: AnyElement,
    layout: TextLayout,
    spans: Vec<TextLinkSpan>,
    look: &MarkdownLook,
    references: Option<Rc<dyn super::LinkReferences>>,
    window: &Window,
    open: impl Fn(&str, &mut Window, &mut App) + 'static,
) -> AnyElement {
    controls(
        id.into(),
        child,
        layout,
        spans,
        look,
        window,
        true,
        references,
        open,
    )
}

pub fn text_links(
    id: impl Into<ElementId>,
    child: AnyElement,
    layout: TextLayout,
    spans: Vec<TextLinkSpan>,
    look: &MarkdownLook,
    window: &Window,
    open: impl Fn(&str, &mut Window, &mut App) + 'static,
) -> AnyElement {
    controls(
        id.into(),
        child,
        layout,
        spans,
        look,
        window,
        false,
        None,
        open,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "link controls draw from the text layout, spans, look, menu choice, references and open handler"
)]
fn controls(
    id: ElementId,
    child: AnyElement,
    layout: TextLayout,
    spans: Vec<TextLinkSpan>,
    look: &MarkdownLook,
    window: &Window,
    web_context_menu: bool,
    references: Option<Rc<dyn super::LinkReferences>>,
    open: impl Fn(&str, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let font = window.text_style().font();
    let size = window.text_style().font_size.to_pixels(window.rem_size());
    Controls {
        id,
        child,
        layout,
        links: spans
            .into_iter()
            .map(|span| TextLink {
                range: span.range,
                label: span.label,
                forge: references
                    .as_ref()
                    .and_then(|references| references.forge(&span.target)),
                target: Target::Link(span.target),
                leading: span.leading,
            })
            .collect(),
        chip: look.inline_code,
        font: Font {
            family: look.mono_family.clone(),
            ..font.clone()
        },
        size: size * look.inline_code.em,
        text_font: font,
        text_size: size,
        mark: look.ink,
        ring: look.link,
        always_underlined: look.link_underline,
        paint_web_marks: false,
        handlers: Handlers {
            link: Some(std::rc::Rc::new(open)),
            web_context_menu,
            references,
            ..Default::default()
        },
    }
    .into_any_element()
}

pub(super) struct Controls {
    pub id: ElementId,
    pub child: AnyElement,
    pub layout: TextLayout,
    pub links: Vec<TextLink>,
    pub chip: InlineCodeLook,
    pub font: Font,
    pub size: Pixels,
    pub text_font: Font,
    pub text_size: Pixels,
    pub mark: Hsla,
    pub ring: Hsla,
    pub always_underlined: bool,
    pub paint_web_marks: bool,
    pub handlers: Handlers,
}

#[derive(Default)]
struct State(
    Vec<(String, ButtonFocus)>,
    Rc<RefCell<Option<OpenLinkMenu>>>,
);

#[derive(Clone)]
struct OpenLinkMenu {
    url: String,
    at: gpui::Point<Pixels>,
    focus: Option<gpui::FocusHandle>,
    handlers: Handlers,
}

fn link_menu(
    opened: &Rc<RefCell<Option<OpenLinkMenu>>>,
    owner: gpui::EntityId,
) -> Option<AnyElement> {
    use crate::menu::{ActionMenu, MenuItem};
    let shown = opened.borrow().clone()?;
    let close = {
        let opened = opened.clone();
        let focus = shown.focus.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| {
            *opened.borrow_mut() = None;
            if let Some(focus) = &focus {
                window.focus(focus, cx);
            }
            cx.notify(owner);
        })
    };
    let (url, handler, done) = (
        shown.url.clone(),
        shown.handlers.link.clone(),
        close.clone(),
    );
    let open = MenuItem::new("Open link", move |window, cx| {
        done(window, cx);
        if let Some(open) = &handler {
            open(&url, window, cx);
        }
    })
    .icon(crate::HugeIcon::ExternalLink);
    let (url, handler, done) = (shown.url, shown.handlers.copy, close.clone());
    let copy = MenuItem::new("Copy link", move |window, cx| {
        done(window, cx);
        if let Some(copy) = &handler {
            copy(&url, window, cx);
        } else {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
        }
    })
    .icon(crate::HugeIcon::Copy);
    Some(
        ActionMenu::new(
            "markdown-link-menu",
            crate::popover::Anchor::Point(shown.at),
            "Link actions",
            move |_, window, cx| close(window, cx),
        )
        .entries([open.into(), copy.into()])
        .into_any_element(),
    )
}

impl IntoElement for Controls {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Controls {
    type RequestLayoutState = ();
    type PrepaintState = Vec<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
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
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        self.child.prepaint(window, cx);
        window.with_element_state::<State, _>(
            id.expect("link controls have an id"),
            |previous, window| {
                let mut state = previous.unwrap_or_default();
                let owner = window.current_view();
                if state.1.borrow().as_ref().is_some_and(|menu| {
                    !self
                        .links
                        .iter()
                        .any(|link| matches!(&link.target, Target::Link(url) if *url == menu.url))
                }) {
                    *state.1.borrow_mut() = None;
                }
                for (index, link) in self.links.iter().enumerate() {
                    if state
                        .0
                        .get(index)
                        .is_none_or(|(label, _)| label != &link.label)
                    {
                        let slot = (link.label.clone(), ButtonFocus::new(cx));
                        if let Some(existing) = state.0.get_mut(index) {
                            *existing = slot;
                        } else {
                            state.0.push(slot);
                        }
                    }
                }
                state.0.truncate(self.links.len());
                let shown = window.content_mask().bounds;
                let bounds = self.layout.bounds();
                let menu_open = state.1.borrow().is_some();
                let layout_visible = bounds.intersects(&shown);
                let any_focused = state.0.iter().any(|(_, focus)| focus.is_focused(window));
                if !layout_visible && !any_focused && !menu_open {
                    return (Vec::new(), state);
                }
                let mut overlays = Vec::new();
                if layout_visible || any_focused {
                    let glyphs = GlyphMetrics::of(&self.font, self.size, window);
                    let text_glyphs = GlyphMetrics::of(&self.text_font, self.text_size, window);
                    let line_height = self.layout.line_height();
                    let text_box = InlineCodeLook {
                        pad_x: px(0.),
                        height: InlineCodeHeight::Box(line_height),
                        ..self.chip
                    };
                    let mut order: Vec<usize> = (0..self.links.len()).collect();
                    order.sort_by_key(|&index| self.links[index].range.start);
                    let mut rects_by_link: Vec<Vec<Bounds<Pixels>>> =
                        vec![Vec::new(); self.links.len()];
                    let (mut line_start, mut line_top) = (0, bounds.top());
                    let mut link_cursor = 0usize;
                    for line in self.layout.line_layouts() {
                        let line_end = line_start + line.len();
                        let line_bottom = line_top + line_height * (line.wrap_boundaries.len() + 1);
                        while link_cursor < order.len()
                            && self.links[order[link_cursor]].range.end <= line_start
                        {
                            link_cursor += 1;
                        }
                        let line_visible =
                            line_bottom >= shown.top() && line_top <= shown.bottom();
                        if (line_visible || any_focused)
                            && link_cursor < order.len()
                            && self.links[order[link_cursor]].range.start < line_end
                        {
                            let unwrapped = &line.unwrapped_layout;
                            let mut glyph_iter = unwrapped
                                .runs
                                .iter()
                                .flat_map(|run| &run.glyphs)
                                .filter(|glyph| glyph.id != gpui::SPACER_GLYPH)
                                .peekable();
                            let mut last_query = 0usize;
                            let mut file_rows: Option<ChipRows> = None;
                            let mut text_rows: Option<ChipRows> = None;
                            for &index in &order[link_cursor..] {
                                let link = &self.links[index];
                                if link.range.start >= line_end {
                                    break;
                                }
                                let from = link.range.start.max(line_start);
                                let to = link.range.end.min(line_end);
                                if to <= from {
                                    continue;
                                }
                                let local_from = from - line_start;
                                let local_to = to - line_start;
                                let start_x = if local_from >= last_query {
                                    while glyph_iter
                                        .peek()
                                        .is_some_and(|glyph| glyph.index < local_from)
                                    {
                                        glyph_iter.next();
                                    }
                                    last_query = local_from;
                                    glyph_iter
                                        .peek()
                                        .map_or(unwrapped.width, |glyph| glyph.position.x)
                                } else {
                                    unwrapped.x_for_index(local_from)
                                };
                                let end_x = if local_to >= last_query {
                                    while glyph_iter
                                        .peek()
                                        .is_some_and(|glyph| glyph.index < local_to)
                                    {
                                        glyph_iter.next();
                                    }
                                    last_query = local_to;
                                    glyph_iter
                                        .peek()
                                        .map_or(unwrapped.width, |glyph| glyph.position.x)
                                } else {
                                    unwrapped.x_for_index(local_to)
                                };
                                let (rows, pad_x) = match &link.target {
                                    Target::File(_) => (
                                        file_rows.get_or_insert_with(|| {
                                            ChipRows::new(&line, line_height, &self.chip, glyphs)
                                        }),
                                        self.chip.pad_x,
                                    ),
                                    Target::Link(_) => (
                                        text_rows.get_or_insert_with(|| {
                                            ChipRows::new(&line, line_height, &text_box, text_glyphs)
                                        }),
                                        link.leading,
                                    ),
                                };
                                rects_by_link[index].extend(rows.rects(
                                    start_x - pad_x..end_x,
                                    bounds.left(),
                                    line_top,
                                ));
                            }
                        }
                        line_top = line_bottom;
                        line_start = line_end + 1;
                    }
                    for (index, link) in self.links.iter().enumerate() {
                        let focused = state.0[index].1.is_focused(window);
                        let rectangles = std::mem::take(&mut rects_by_link[index]);
                        let intersects = rectangles.iter().any(|rect| rect.intersects(&shown));
                        if !intersects && !focused {
                            continue;
                        }
                        let (shape, glyphs) = match &link.target {
                            Target::File(_) => (self.chip, glyphs),
                            Target::Link(_) => (
                                InlineCodeLook {
                                    pad_x: link.leading,
                                    ..text_box
                                },
                                text_glyphs,
                            ),
                        };
                        if let (Target::Link(target), Some(references), Some(first)) =
                            (&link.target, &self.handlers.references, rectangles.first())
                            && link.leading > px(0.)
                            && (self.paint_web_marks || link.forge.is_some())
                        {
                            if link.forge.is_some() && intersects {
                                references.seen(target, window, cx);
                            }
                            let status = link
                                .forge
                                .as_ref()
                                .and_then(|_| references.status(target, cx));
                            let icon = px(REFERENCE_ICON);
                            let origin = point(
                                first.left(),
                                first.top() + (first.size.height - icon) / 2.,
                            );
                            let mut mark = reference_mark(
                                link.forge.as_deref(),
                                crate::website_icons::for_url(target),
                                minicode_app_client::rules::file_names::resolve_workspace_file_reference(
                                    target,
                                    self.handlers.file_root.cwd.as_deref(),
                                    self.handlers.file_root.home.as_deref(),
                                ).is_some(),
                                self.mark,
                                self.ring,
                                status,
                                cx,
                            );
                            mark.prepaint_as_root(
                                origin,
                                size(icon, icon).map(AvailableSpace::Definite),
                                window,
                                cx,
                            );
                            overlays.push(mark);
                        }
                        for (part, rect) in rectangles.into_iter().enumerate() {
                            let (target, handlers) = (link.target.clone(), self.handlers.clone());
                            let (menu_target, menu_handlers) = (target.clone(), handlers.clone());
                            let ring = self.ring;
                            let menu = state.1.clone();
                            let control = div()
                                .id(format!("markdown-link-{index}-{part}"))
                                .relative()
                                .w(rect.size.width)
                                .h(rect.size.height)
                                .cursor_pointer()
                                .when(!self.always_underlined, |control| {
                                    let padding = if part == 0 { shape.pad_x } else { px(0.) };
                                    control.hover(|style| style.underline()).child(
                                        canvas(
                                            |_, _, _| (),
                                            move |bounds, _, window, _| {
                                                if window.text_style().underline.is_some() {
                                                    let baseline = bounds.top()
                                                        + (bounds.size.height
                                                            - glyphs.ascent
                                                            - glyphs.descent)
                                                            / 2.
                                                        + glyphs.ascent;
                                                    window.paint_underline(
                                                        point(
                                                            bounds.left() + padding,
                                                            baseline + glyphs.descent / 2.,
                                                        ),
                                                        bounds.size.width - padding,
                                                        &UnderlineStyle {
                                                            thickness: px(1.),
                                                            color: Some(ring),
                                                            wavy: false,
                                                        },
                                                    );
                                                }
                                            },
                                        )
                                        .absolute()
                                        .inset_0(),
                                    )
                                })
                                .when(part == 0, |control| {
                                    control
                                        .named(Role::Link, link.label.clone())
                                        .track_div_stop(&state.0[index].1)
                                })
                                .focus_visible(move |style| style.outline(RING_WIDTH, px(0.), ring))
                                .on_click(move |event, window, cx| {
                                    if activates(event) {
                                        target.open(&handlers, window, cx);
                                    }
                                })
                                .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                                    if menu_target.menu(
                                        &menu_handlers,
                                        event.position,
                                        window,
                                        cx,
                                        &menu,
                                        owner,
                                    ) {
                                        cx.stop_propagation();
                                    }
                                })
                                .on_key_down({
                                    let target = link.target.clone();
                                    let handlers = self.handlers.clone();
                                    let menu = state.1.clone();
                                    move |event, window, cx| {
                                        if event.keystroke.key == "f10"
                                            && event.keystroke.modifiers.shift
                                            && target.menu(
                                                &handlers,
                                                rect.bottom_left(),
                                                window,
                                                cx,
                                                &menu,
                                                owner,
                                            )
                                        {
                                            cx.stop_propagation();
                                        } else {
                                            crate::focus::traverse(event, window, cx);
                                        }
                                    }
                                });
                            let mut control = control.into_any_element();
                            control.prepaint_as_root(
                                rect.origin,
                                rect.size.map(AvailableSpace::Definite),
                                window,
                                cx,
                            );
                            overlays.push(control);
                        }
                    }
                }
                if let Some(mut menu) = link_menu(&state.1, owner) {
                    menu.prepaint_as_root(
                        gpui::Point::default(),
                        window.viewport_size().map(AvailableSpace::Definite),
                        window,
                        cx,
                    );
                    overlays.push(menu);
                }
                #[cfg(any(test, feature = "testing"))]
                gpui::frame_stats::add("markdown link overlays built", overlays.len() as u32);
                (overlays, state)
            },
        )
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        overlays: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
        for overlay in overlays {
            overlay.paint(window, cx);
        }
    }
}

fn activates(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(event) => {
            event.down.button == MouseButton::Left
                && event.down.click_count == 1
                && (event.up.position - event.down.position).magnitude() <= 4.
        }
        ClickEvent::Keyboard(_) | ClickEvent::Touch(_) => true,
    }
}
