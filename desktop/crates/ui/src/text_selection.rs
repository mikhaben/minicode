use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, Div, Element, ElementId,
    EntityId, FocusHandle, GlobalElementId, InspectorElementId, InteractiveElement, IntoElement,
    KeyBinding, KeyDownEvent, LayoutId, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, Point, SharedString, Stateful, Styled, StyledText, TextLayout, Window, actions, canvas,
    div, fill, point, px, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::field::FieldColors;

actions!(text_selection, [CopySelection]);

pub const KEY_CONTEXT: &str = "TextSelection";
const DRAG_SLOP: Pixels = px(3.);
pub const AUTOSCROLL_TICK: std::time::Duration = std::time::Duration::from_millis(50);

pub fn autoscroll_by(viewport: Bounds<Pixels>, pointer: Point<Pixels>) -> Option<Pixels> {
    if pointer.y < viewport.top() {
        Some(pointer.y - viewport.top())
    } else if pointer.y > viewport.bottom() {
        Some(pointer.y - viewport.bottom())
    } else {
        None
    }
}

pub fn bind_keys(cx: &mut App) {
    let primary = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    cx.bind_keys([KeyBinding::new(
        &format!("{primary}-c"),
        CopySelection,
        Some(KEY_CONTEXT),
    )]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Position {
    scope: usize,
    fragment: usize,
    byte: usize,
}

impl Position {
    fn block(self) -> Self {
        Self { byte: 0, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Granularity {
    Character,
    Word,
    Paragraph,
}

impl Granularity {
    fn of_clicks(count: usize) -> Self {
        match count {
            0 | 1 => Granularity::Character,
            2 => Granularity::Word,
            _ => Granularity::Paragraph,
        }
    }
}

struct Drag {
    origin: Point<Pixels>,
    pointer: Point<Pixels>,
    anchor: Range<Position>,
    granularity: Granularity,
    moved: bool,
}

struct Fragment {
    text: SharedString,
    layout: TextLayout,
    frame: u64,
}

#[derive(Default)]
struct State {
    scope: Option<SharedString>,
    scopes: Option<Rc<[SharedString]>>,
    frame: u64,
    anchor: Option<Position>,
    head: Option<Position>,
    drag: Option<Drag>,
    fragments: BTreeMap<Position, Fragment>,
}

impl State {
    fn scope_index(&self, scope: &str) -> Option<usize> {
        match &self.scopes {
            Some(scopes) => scopes.iter().position(|id| id == scope),
            None => (self.scope.as_deref() == Some(scope)).then_some(0),
        }
    }

    fn reset(&mut self) {
        *self = Self {
            scopes: self.scopes.take(),
            frame: self.frame,
            ..Default::default()
        };
    }

    fn reorder(&mut self, scopes: Rc<[SharedString]>) {
        if self
            .scopes
            .as_ref()
            .is_some_and(|old| Rc::ptr_eq(old, &scopes) || old == &scopes)
        {
            return;
        }
        let old = self.scopes.take().unwrap_or_default();
        let order: Vec<_> = old
            .iter()
            .map(|scope| scopes.iter().position(|id| id == scope))
            .collect();
        let remap = |position: Position| {
            order
                .get(position.scope)
                .copied()
                .flatten()
                .map(|scope| Position { scope, ..position })
        };
        self.anchor = self.anchor.and_then(remap);
        self.head = self.head.and_then(remap);
        self.drag = self.drag.take().and_then(|mut drag| {
            drag.anchor = remap(drag.anchor.start)?..remap(drag.anchor.end)?;
            Some(drag)
        });
        self.fragments = std::mem::take(&mut self.fragments)
            .into_iter()
            .filter_map(|(position, fragment)| remap(position).map(|position| (position, fragment)))
            .collect();
        self.scope = self.scope.take().filter(|scope| scopes.contains(scope));
        self.scopes = Some(scopes);
    }

    fn ordered(&self) -> Option<(Position, Position)> {
        let (anchor, head) = (self.anchor?, self.head?);
        (anchor != head).then(|| {
            if anchor < head {
                (anchor, head)
            } else {
                (head, anchor)
            }
        })
    }

    fn range_in(&self, scope: &str, fragment: usize, len: usize) -> Range<usize> {
        let Some((start, end)) = self.ordered() else {
            return 0..0;
        };
        let Some(scope) = self.scope_index(scope) else {
            return 0..0;
        };
        let block = Position {
            scope,
            fragment,
            byte: 0,
        };
        if block < start.block() || block > end.block() {
            return 0..0;
        }
        let from = if block == start.block() {
            start.byte.min(len)
        } else {
            0
        };
        let to = if block == end.block() {
            end.byte.min(len)
        } else {
            len
        };
        from.min(to)..to
    }

    fn text(&self) -> Option<String> {
        let (start, end) = self.ordered()?;
        let parts: Vec<&str> = self
            .fragments
            .range(start.block()..=end.block())
            .map(|(index, fragment)| {
                let len = fragment.text.len();
                let from = if *index == start.block() {
                    snap(&fragment.text, start.byte.min(len))
                } else {
                    0
                };
                let to = if *index == end.block() {
                    snap(&fragment.text, end.byte.min(len))
                } else {
                    len
                };
                &fragment.text[from.min(to)..to]
            })
            .collect();
        let text = parts.join("\n").trim().to_owned();
        (!text.is_empty()).then_some(text)
    }
}

fn snap(text: &str, byte: usize) -> usize {
    if byte >= text.len() {
        return text.len();
    }
    text.grapheme_indices(true)
        .map(|(index, _)| index)
        .take_while(|index| *index <= byte)
        .last()
        .unwrap_or(0)
}

fn unit(text: &str, byte: usize, granularity: Granularity) -> Range<usize> {
    let byte = snap(text, byte);
    match granularity {
        Granularity::Character => byte..byte,
        Granularity::Word => {
            let at = if byte >= text.len() {
                text.grapheme_indices(true)
                    .next_back()
                    .map_or(0, |(index, _)| index)
            } else {
                byte
            };
            text.split_word_bound_indices()
                .find(|(index, word)| *index <= at && at < index + word.len())
                .map_or(at..at, |(index, word)| index..index + word.len())
        }
        Granularity::Paragraph => {
            let start = text[..byte].rfind('\n').map_or(0, |index| index + 1);
            let end = text[byte..]
                .find('\n')
                .map_or(text.len(), |index| byte + index);
            start..end
        }
    }
}

fn line_rects(layout: &TextLayout, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
    let (Some(start), Some(end)) = (
        layout.position_for_index(range.start),
        layout.position_for_index(range.end),
    ) else {
        return Vec::new();
    };
    let bounds = layout.bounds();
    let height = layout.line_height();
    let mut rects = Vec::new();
    let mut y = start.y;
    while y <= end.y {
        let left = if y == start.y { start.x } else { bounds.left() };
        let right = if y == end.y { end.x } else { bounds.right() };
        if right > left {
            rects.push(Bounds::new(point(left, y), size(right - left, height)));
        }
        y += height;
    }
    rects
}

#[derive(Clone)]
pub struct Selection {
    state: Rc<RefCell<State>>,
    generation: Rc<Cell<u64>>,
    focus: FocusHandle,
    host: EntityId,
}

impl Selection {
    pub fn new<V: 'static>(cx: &mut Context<V>) -> Self {
        Self {
            state: Rc::default(),
            generation: Rc::default(),
            focus: cx.focus_handle(),
            host: cx.entity_id(),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.get()
    }

    fn renew(&self) {
        self.generation.set(self.generation.get() + 1);
    }

    fn dragging(&self) -> bool {
        self.state.borrow().drag.is_some()
    }

    pub fn drag_pointer(&self) -> Option<Point<Pixels>> {
        let state = self.state.borrow();
        state
            .drag
            .as_ref()
            .filter(|drag| drag.moved)
            .map(|drag| drag.pointer)
    }

    pub fn drag_again(&self) -> bool {
        self.drag_pointer()
            .is_some_and(|pointer| self.drag_to(pointer))
    }

    pub fn text(&self) -> Option<String> {
        self.state.borrow().text()
    }

    fn range_in(&self, scope: &str, fragment: usize, len: usize) -> Range<usize> {
        self.state.borrow().range_in(scope, fragment, len)
    }

    pub fn menu_anchor(&self) -> Option<Point<Pixels>> {
        let state = self.state.borrow();
        if state.drag.is_some() {
            return None;
        }
        state.text()?;
        let (start, end) = state.ordered()?;
        let first = state.fragments.get(&start.block())?;
        let top = first.layout.position_for_index(start.byte)?;
        let right = (end.block() == start.block())
            .then(|| first.layout.position_for_index(end.byte))
            .flatten()
            .filter(|at| at.y == top.y)
            .map_or(first.layout.bounds().right(), |at| at.x);
        Some(point((top.x + right) / 2., top.y))
    }

    pub fn clear(&self, cx: &mut App) {
        self.state.borrow_mut().reset();
        self.renew();
        cx.notify(self.host);
    }

    pub fn copy(&self, cx: &mut App) -> bool {
        let Some(text) = self.text() else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }

    fn start(&self, scope: &str, fragment: usize, text: &str, byte: usize, event: Press) {
        self.renew();
        let range = unit(text, byte, event.granularity);
        let mut state = self.state.borrow_mut();
        let scope_index = match &state.scopes {
            Some(scopes) => match scopes.iter().position(|id| id == scope) {
                Some(index) => index,
                None => return,
            },
            None => 0,
        };
        let start = Position {
            scope: scope_index,
            fragment,
            byte: range.start,
        };
        let end = Position {
            scope: scope_index,
            fragment,
            byte: range.end,
        };
        let extend = event.shift
            && (state.scopes.is_some() || state.scope.as_deref() == Some(scope))
            && state.anchor.is_some();
        if state.scopes.is_none() && state.scope.as_deref() != Some(scope) {
            state.reset();
        }
        state.scope = Some(scope.to_owned().into());
        let anchor = match state.anchor.filter(|_| extend) {
            Some(anchor) => anchor..anchor,
            None => start..end,
        };
        state.anchor = Some(anchor.start);
        state.head = Some(if start < anchor.start { start } else { end });
        state.drag = Some(Drag {
            origin: event.position,
            pointer: event.position,
            anchor,
            granularity: event.granularity,
            moved: false,
        });
    }

    fn drag_to(&self, position: Point<Pixels>) -> bool {
        let mut state = self.state.borrow_mut();
        let Some(drag) = state.drag.as_mut() else {
            return false;
        };
        drag.pointer = position;
        if !drag.moved {
            let delta = position - drag.origin;
            if delta.x.abs().max(delta.y.abs()) < DRAG_SLOP {
                return false;
            }
            drag.moved = true;
        }
        let (anchor, granularity) = (drag.anchor.clone(), drag.granularity);
        let nearest = state
            .fragments
            .iter()
            .filter(|(_, fragment)| fragment.frame == state.frame)
            .min_by(|(_, a), (_, b)| {
                distance(a.layout.bounds(), position)
                    .total_cmp(&distance(b.layout.bounds(), position))
            });
        let Some((index, fragment)) = nearest else {
            return false;
        };
        let byte = fragment
            .layout
            .index_for_position(position)
            .unwrap_or_else(|index| index);
        let range = unit(&fragment.text, byte, granularity);
        let start = Position {
            scope: index.scope,
            fragment: index.fragment,
            byte: range.start,
        };
        let end = Position {
            scope: index.scope,
            fragment: index.fragment,
            byte: range.end,
        };
        let (from, to) = if start < anchor.start {
            (anchor.end, start)
        } else {
            (anchor.start, end)
        };
        let changed = state.anchor != Some(from) || state.head != Some(to);
        state.anchor = Some(from);
        state.head = Some(to);
        changed
    }

    fn finish(&self) -> bool {
        let mut state = self.state.borrow_mut();
        if state.drag.take().is_none() {
            return false;
        }
        if state.text().is_none() {
            state.head = state.anchor;
        }
        true
    }

    fn register(&self, scope: &str, index: usize, text: SharedString, layout: TextLayout) {
        let mut state = self.state.borrow_mut();
        if let Some(scope) = state.scope_index(scope) {
            let frame = state.frame;
            state.fragments.insert(
                Position {
                    scope,
                    fragment: index,
                    byte: 0,
                },
                Fragment {
                    text,
                    layout,
                    frame,
                },
            );
        }
    }

    pub fn fragment(
        &self,
        scope: SharedString,
        index: usize,
        text: SharedString,
        layout: TextLayout,
        child: AnyElement,
    ) -> AnyElement {
        let selection = self.clone();
        let (press_scope, press_text, press_layout) = (scope.clone(), text.clone(), layout.clone());
        div()
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let byte = press_layout
                    .index_for_position(event.position)
                    .unwrap_or_else(|index| index);
                selection.start(
                    &press_scope,
                    index,
                    &press_text,
                    byte,
                    Press {
                        position: event.position,
                        granularity: Granularity::of_clicks(event.click_count),
                        shift: event.modifiers.shift,
                    },
                );
                window.focus(&selection.focus, cx);
                cx.notify(selection.host);
            })
            .child(Highlighted {
                selection: self.clone(),
                scope,
                index,
                text,
                layout,
                child,
            })
            .into_any_element()
    }

    pub fn across_scopes(
        &self,
        root: Stateful<Div>,
        scopes: impl Into<Rc<[SharedString]>>,
    ) -> Stateful<Div> {
        let mut state = self.state.borrow_mut();
        state.reorder(scopes.into());
        state.frame += 1;
        let active = state.scope.is_some();
        drop(state);
        self.root_events(root, active)
    }

    pub fn root(&self, root: Stateful<Div>, scope: SharedString) -> Stateful<Div> {
        let state = self.state.borrow();
        let active = state.scopes.is_none() && state.scope.as_ref() == Some(&scope);
        drop(state);
        self.root_events(root, active)
    }

    fn root_events(&self, root: Stateful<Div>, active: bool) -> Stateful<Div> {
        if !active {
            return root;
        }
        let copy = self.clone();
        let escape = self.clone();
        let tracking = self.clone();
        root.relative()
            .track_focus(&self.focus)
            .key_context(KEY_CONTEXT)
            .on_action(move |_: &CopySelection, _, cx| {
                if !copy.copy(cx) {
                    cx.propagate();
                }
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && escape.text().is_some() {
                    cx.stop_propagation();
                    escape.clear(cx);
                }
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        if !tracking.dragging() {
                            return;
                        }
                        let moving = tracking.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, _, _, cx| {
                            if event.pressed_button != Some(MouseButton::Left) {
                                if moving.finish() {
                                    cx.notify(moving.host);
                                }
                            } else if moving.drag_to(event.position) {
                                cx.notify(moving.host);
                            }
                        });
                        let releasing = tracking.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                            if releasing.finish() {
                                cx.notify(releasing.host);
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}

pub struct Fragments {
    selection: Selection,
    scope: SharedString,
    next: Cell<usize>,
}

impl Fragments {
    pub fn new(selection: &Selection, scope: SharedString) -> Self {
        Self {
            selection: selection.clone(),
            scope,
            next: Cell::new(0),
        }
    }
}

pub fn wrap(
    fragments: Option<&Fragments>,
    text: SharedString,
    layout: TextLayout,
    child: AnyElement,
) -> AnyElement {
    let Some(fragments) = fragments else {
        return child;
    };
    let index = fragments.next.get();
    fragments.next.set(index + 1);
    fragments
        .selection
        .fragment(fragments.scope.clone(), index, text, layout, child)
}

pub fn selectable_text(
    selection: Option<&Selection>,
    scope: SharedString,
    text: SharedString,
    styled: StyledText,
) -> AnyElement {
    let Some(selection) = selection else {
        return styled.into_any_element();
    };
    let layout = styled.layout().clone();
    let fragments = Fragments::new(selection, scope.clone());
    let child = wrap(Some(&fragments), text, layout, styled.into_any_element());
    let selector = scope.to_string();
    selection
        .root(
            div()
                .id(scope.clone())
                .debug_selector(move || selector.clone()),
            scope,
        )
        .child(child)
        .into_any_element()
}

fn distance(bounds: Bounds<Pixels>, position: Point<Pixels>) -> f32 {
    let dx = (bounds.left() - position.x)
        .max(px(0.))
        .max(position.x - bounds.right());
    let dy = (bounds.top() - position.y)
        .max(px(0.))
        .max(position.y - bounds.bottom());
    f32::from(dy) * 10_000. + f32::from(dx)
}

struct Press {
    position: Point<Pixels>,
    granularity: Granularity,
    shift: bool,
}

struct Highlighted {
    selection: Selection,
    scope: SharedString,
    index: usize,
    text: SharedString,
    layout: TextLayout,
    child: AnyElement,
}

impl IntoElement for Highlighted {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Highlighted {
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
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
        self.selection.register(
            &self.scope,
            self.index,
            self.text.clone(),
            self.layout.clone(),
        );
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
        let selected = self
            .selection
            .range_in(&self.scope, self.index, self.text.len());
        if !selected.is_empty() {
            let color = cx.global::<FieldColors>().selection;
            for rect in line_rects(&self.layout, &selected) {
                window.paint_quad(fill(rect, color));
            }
        }
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_double_click_takes_the_word_and_a_triple_click_the_line() {
        assert_eq!(unit("hello café world", 8, Granularity::Word), 6..11);
        assert_eq!(
            unit("one\ntwo three\nfour", 6, Granularity::Paragraph),
            4..13
        );
        assert_eq!(unit("one", 3, Granularity::Word), 0..3);
    }

    #[test]
    fn the_painted_range_ignores_drag_direction_and_other_replies() {
        let at = |fragment, byte| {
            Some(Position {
                scope: 0,
                fragment,
                byte,
            })
        };
        let state = State {
            scope: Some("reply-1".into()),
            anchor: at(2, 4),
            head: at(0, 3),
            ..State::default()
        };
        assert_eq!(state.range_in("reply-1", 0, 10), 3..10);
        assert_eq!(state.range_in("reply-1", 1, 20), 0..20);
        assert_eq!(state.range_in("reply-1", 2, 20), 0..4);
        assert_eq!(state.range_in("reply-1", 3, 20), 0..0);
        assert_eq!(state.range_in("reply-2", 1, 20), 0..0);
    }

    #[test]
    fn an_anchor_never_splits_a_composed_character() {
        assert_eq!(snap("e\u{301}🙂", 2), 0);
        assert_eq!(snap("e\u{301}🙂", 4), 3);
    }
}
