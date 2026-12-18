use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::a11y::Named;
use crate::focus::ButtonStop;
use gpui::{
    AnyElement, App, Bounds, CursorStyle, DispatchPhase, ElementId, Hsla, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, RenderOnce, Role, SharedString, Styled, Window, canvas, div, px,
};
use minicode_theme::{MiniTokens, Theme};

pub type PaneId = u64;

pub const MIN_SIZE: f32 = 0.08;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDir {
    Right,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Before,
    After,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PaneTree {
    Leaf(PaneId),
    Split {
        dir: SplitDir,
        children: Vec<PaneTree>,
        sizes: Vec<f32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const FULL: Rect = Rect {
        x: 0.,
        y: 0.,
        w: 1.,
        h: 1.,
    };

    fn child(self, dir: SplitDir, offset: f32, size: f32) -> Rect {
        match dir {
            SplitDir::Right => Rect {
                x: self.x + offset * self.w,
                w: size * self.w,
                ..self
            },
            SplitDir::Down => Rect {
                y: self.y + offset * self.h,
                h: size * self.h,
                ..self
            },
        }
    }

    fn within(self, bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        Bounds::new(
            bounds.origin + gpui::point(bounds.size.width * self.x, bounds.size.height * self.y),
            gpui::size(bounds.size.width * self.w, bounds.size.height * self.h),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutLeaf {
    pub id: PaneId,
    pub rect: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayoutSash {
    pub path: Vec<usize>,
    pub index: usize,
    pub dir: SplitDir,
    pub group: Rect,
    pub boundary: f32,
}

fn equal_sizes(count: usize) -> Vec<f32> {
    vec![1. / count as f32; count]
}

fn normalize(sizes: &[f32]) -> Vec<f32> {
    let total: f32 = sizes.iter().sum();
    if total <= 0. {
        return equal_sizes(sizes.len());
    }
    sizes.iter().map(|size| size / total).collect()
}

fn grouped(dir: SplitDir, children: Vec<PaneTree>) -> PaneTree {
    let sizes = equal_sizes(children.len());
    PaneTree::Split {
        dir,
        children,
        sizes,
    }
}

fn edge_split(edge: Edge) -> (SplitDir, Place) {
    match edge {
        Edge::Left => (SplitDir::Right, Place::Before),
        Edge::Right => (SplitDir::Right, Place::After),
        Edge::Top => (SplitDir::Down, Place::Before),
        Edge::Bottom => (SplitDir::Down, Place::After),
    }
}

pub fn edge_from_point(bounds: Bounds<Pixels>, point: Point<Pixels>) -> Option<Edge> {
    if !bounds.contains(&point) || bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
        return None;
    }
    let x = (point.x - bounds.left()) / bounds.size.width - 0.5;
    let y = (point.y - bounds.top()) / bounds.size.height - 0.5;
    Some(if x.abs() > y.abs() {
        if x < 0. { Edge::Left } else { Edge::Right }
    } else if y < 0. {
        Edge::Top
    } else {
        Edge::Bottom
    })
}

pub fn sizes_at_boundary(current: &[f32], index: usize, boundary: f32, min_size: f32) -> Vec<f32> {
    if index + 1 >= current.len() {
        return current.to_vec();
    }
    let mut sizes = current.to_vec();
    let before: f32 = sizes[..index].iter().sum();
    let pair = sizes[index] + sizes[index + 1];
    let min = min_size.min(pair / 2.);
    let first = (boundary - before).max(min).min(pair - min);
    sizes[index] = first;
    sizes[index + 1] = pair - first;
    sizes
}

impl PaneTree {
    pub fn leaf_ids(&self) -> Vec<PaneId> {
        match self {
            PaneTree::Leaf(id) => vec![*id],
            PaneTree::Split { children, .. } => children.iter().flat_map(Self::leaf_ids).collect(),
        }
    }

    pub fn contains(&self, id: PaneId) -> bool {
        match self {
            PaneTree::Leaf(leaf) => *leaf == id,
            PaneTree::Split { children, .. } => children.iter().any(|child| child.contains(id)),
        }
    }

    pub fn split(&self, at: PaneId, edge: Edge, new: PaneId) -> PaneTree {
        let (dir, place) = edge_split(edge);
        let pair = |target: PaneTree| match place {
            Place::Before => vec![PaneTree::Leaf(new), target],
            Place::After => vec![target, PaneTree::Leaf(new)],
        };
        match self {
            PaneTree::Leaf(id) if *id == at => grouped(dir, pair(self.clone())),
            PaneTree::Leaf(_) => self.clone(),
            PaneTree::Split {
                dir: own,
                children,
                sizes,
            } => {
                if let Some(index) = children
                    .iter()
                    .position(|child| matches!(child, PaneTree::Leaf(id) if *id == at))
                {
                    let mut children = children.clone();
                    if *own == dir {
                        let slot = match place {
                            Place::Before => index,
                            Place::After => index + 1,
                        };
                        children.insert(slot, PaneTree::Leaf(new));
                        return grouped(dir, children);
                    }
                    children[index] = grouped(dir, pair(children[index].clone()));
                    return PaneTree::Split {
                        dir: *own,
                        children,
                        sizes: sizes.clone(),
                    };
                }
                PaneTree::Split {
                    dir: *own,
                    children: children
                        .iter()
                        .map(|child| child.split(at, edge, new))
                        .collect(),
                    sizes: sizes.clone(),
                }
            }
        }
    }

    pub fn remove(&self, target: PaneId) -> Option<PaneTree> {
        match self {
            PaneTree::Leaf(id) => (*id != target).then(|| self.clone()),
            PaneTree::Split {
                dir,
                children,
                sizes,
            } => {
                let kept: Vec<_> = children
                    .iter()
                    .zip(sizes)
                    .filter_map(|(child, size)| child.remove(target).map(|child| (child, *size)))
                    .collect();
                match kept.len() {
                    0 => None,
                    1 => kept.into_iter().next().map(|(child, _)| child),
                    _ => {
                        let sizes: Vec<_> = kept.iter().map(|(_, size)| *size).collect();
                        Some(PaneTree::Split {
                            dir: *dir,
                            children: kept.into_iter().map(|(child, _)| child).collect(),
                            sizes: normalize(&sizes),
                        })
                    }
                }
            }
        }
    }

    pub fn resize(&mut self, path: &[usize], index: usize, boundary: f32, min: f32) {
        if let Some(sizes) = self.sizes_mut(path) {
            *sizes = sizes_at_boundary(sizes, index, boundary, min);
        }
    }

    pub fn sash_range(&self, path: &[usize], index: usize) -> Option<(f32, f32, f32)> {
        let PaneTree::Split {
            children, sizes, ..
        } = self
        else {
            return None;
        };
        if let Some((first, rest)) = path.split_first() {
            return children.get(*first)?.sash_range(rest, index);
        }
        if index + 1 >= sizes.len() {
            return None;
        }
        let before: f32 = sizes[..index].iter().sum();
        let pair = sizes[index] + sizes[index + 1];
        let min = MIN_SIZE.min(pair / 2.);
        Some((before + sizes[index], before + min, before + pair - min))
    }

    fn sizes_mut(&mut self, path: &[usize]) -> Option<&mut Vec<f32>> {
        let PaneTree::Split {
            children, sizes, ..
        } = self
        else {
            return None;
        };
        match path.split_first() {
            Some((first, rest)) => children.get_mut(*first)?.sizes_mut(rest),
            None => Some(sizes),
        }
    }

    pub fn leaves(&self) -> Vec<LayoutLeaf> {
        let mut out = Vec::new();
        self.collect_leaves(Rect::FULL, &mut out);
        out
    }

    fn collect_leaves(&self, rect: Rect, out: &mut Vec<LayoutLeaf>) {
        match self {
            PaneTree::Leaf(id) => out.push(LayoutLeaf { id: *id, rect }),
            PaneTree::Split {
                dir,
                children,
                sizes,
            } => {
                let mut offset = 0.;
                for (child, size) in children.iter().zip(sizes) {
                    child.collect_leaves(rect.child(*dir, offset, *size), out);
                    offset += size;
                }
            }
        }
    }

    pub fn sashes(&self) -> Vec<LayoutSash> {
        let mut out = Vec::new();
        self.collect_sashes(Rect::FULL, &mut Vec::new(), &mut out);
        out
    }

    fn collect_sashes(&self, rect: Rect, path: &mut Vec<usize>, out: &mut Vec<LayoutSash>) {
        let PaneTree::Split {
            dir,
            children,
            sizes,
        } = self
        else {
            return;
        };
        let mut offset = 0.;
        for (index, (child, size)) in children.iter().zip(sizes).enumerate() {
            if index > 0 {
                out.push(LayoutSash {
                    path: path.clone(),
                    index: index - 1,
                    dir: *dir,
                    group: rect,
                    boundary: offset,
                });
            }
            path.push(index);
            child.collect_sashes(rect.child(*dir, offset, *size), path, out);
            path.pop();
            offset += size;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SashLook {
    pub hit: Pixels,
    pub line: Pixels,
    pub inset: Pixels,
    pub color: Hsla,
    pub always: bool,
}

impl SashLook {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            hit: px(8.),
            line: px(1.),
            inset: px(0.),
            color: theme.stroke_separator,
            always: true,
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            hit: px(8.),
            line: px(2.),
            inset: px(24.),
            color: tokens.ink3,
            always: false,
        }
    }
}

#[derive(Clone)]
struct SashDrag {
    sash: LayoutSash,
    range: (f32, f32),
}

#[derive(Clone, Default)]
struct ViewState {
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    drag: Rc<RefCell<Option<SashDrag>>>,
}

type ResizeHandler = Rc<dyn Fn(&[usize], usize, f32, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct SplitView {
    id: ElementId,
    tree: PaneTree,
    look: SashLook,
    leaves: Vec<(PaneId, AnyElement)>,
    on_resize: Option<ResizeHandler>,
}

pub fn split_view(
    id: impl Into<ElementId>,
    tree: &PaneTree,
    look: SashLook,
    mut render_leaf: impl FnMut(PaneId) -> AnyElement,
) -> SplitView {
    SplitView {
        id: id.into(),
        tree: tree.clone(),
        look,
        leaves: tree
            .leaf_ids()
            .into_iter()
            .map(|id| (id, render_leaf(id)))
            .collect(),
        on_resize: None,
    }
}

impl SplitView {
    pub fn on_resize(
        mut self,
        handler: impl Fn(&[usize], usize, f32, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_resize = Some(Rc::new(handler));
        self
    }
}

fn along(sash: &LayoutSash, bounds: Bounds<Pixels>, position: Point<Pixels>) -> f32 {
    let group = sash.group.within(bounds);
    match sash.dir {
        SplitDir::Right => (position.x - group.left()) / group.size.width.max(px(1.)),
        SplitDir::Down => (position.y - group.top()) / group.size.height.max(px(1.)),
    }
}

impl RenderOnce for SplitView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window
            .use_keyed_state(self.id.clone(), cx, |_, _| ViewState::default())
            .read(cx)
            .clone();
        let look = self.look;
        let id = self.id;
        let leaves = self.tree.leaves();
        let mut elements = self.leaves;
        let panes = leaves.into_iter().filter_map(|leaf| {
            let index = elements.iter().position(|(id, _)| *id == leaf.id)?;
            let (_, element) = elements.swap_remove(index);
            let rect = leaf.rect;
            Some(
                div()
                    .absolute()
                    .left(gpui::relative(rect.x))
                    .top(gpui::relative(rect.y))
                    .w(gpui::relative(rect.w))
                    .h(gpui::relative(rect.h))
                    .overflow_hidden()
                    .child(element),
            )
        });
        let dragging = state.drag.borrow().as_ref().map(|drag| drag.sash.clone());
        let sashes = self
            .tree
            .sashes()
            .into_iter()
            .enumerate()
            .map(|(index, sash)| {
                let active = dragging.as_ref() == Some(&sash);
                let group = sash.group;
                let half = look.hit / 2.;
                let range = self
                    .tree
                    .sash_range(&sash.path, sash.index)
                    .map_or((0., 1.), |(_, low, high)| (low, high));
                let line = div().absolute().bg(look.color).rounded_full();
                let line = match sash.dir {
                    SplitDir::Right => line
                        .top(look.inset)
                        .bottom(look.inset)
                        .left(half - look.line / 2.)
                        .w(look.line),
                    SplitDir::Down => line
                        .left(look.inset)
                        .right(look.inset)
                        .top(half - look.line / 2.)
                        .h(look.line),
                };
                let name = SharedString::from(format!("{id}-sash-{index}"));
                let line = if look.always || active {
                    line
                } else {
                    line.opacity(0.)
                        .group_hover(name.clone(), |style| style.opacity(1.))
                };
                let press = state.clone();
                let resize = self.on_resize.clone();
                let key_resize = resize.clone();
                let key_sash = sash.clone();
                let key_bounds = state.bounds.clone();
                let reset = self
                    .tree
                    .sash_range(&sash.path, sash.index)
                    .map_or(0.5, |(_, low, high)| (low + high) / 2.);
                let frame = div()
                    .id(ElementId::NamedInteger(name.clone(), 0))
                    .button_stop()
                    .debug_selector(|| name.to_string())
                    .group(name.clone())
                    .named(
                        Role::Splitter,
                        match sash.dir {
                            SplitDir::Right => "Resize panes horizontally",
                            SplitDir::Down => "Resize panes vertically",
                        },
                    )
                    .on_key_down(move |event, window, cx| {
                        let step = match (key_sash.dir, event.keystroke.key.as_str()) {
                            (SplitDir::Right, "right") | (SplitDir::Down, "down") => 40.,
                            (SplitDir::Right, "left") | (SplitDir::Down, "up") => -40.,
                            _ => return,
                        };
                        let Some(bounds) = key_bounds.get() else {
                            return;
                        };
                        let group = key_sash.group.within(bounds);
                        let extent = match key_sash.dir {
                            SplitDir::Right => group.size.width,
                            SplitDir::Down => group.size.height,
                        };
                        let boundary = (key_sash.boundary + px(step) / extent.max(px(1.)))
                            .clamp(range.0, range.1);
                        if let Some(resize) = &key_resize {
                            resize(&key_sash.path, key_sash.index, boundary, window, cx);
                        }
                        cx.stop_propagation();
                    })
                    .absolute()
                    .child(line);
                let frame = match sash.dir {
                    SplitDir::Right => frame
                        .left(gpui::relative(group.x + group.w * sash.boundary))
                        .ml(-half)
                        .top(gpui::relative(group.y))
                        .h(gpui::relative(group.h))
                        .w(look.hit)
                        .cursor(CursorStyle::ResizeLeftRight),
                    SplitDir::Down => frame
                        .top(gpui::relative(group.y + group.h * sash.boundary))
                        .mt(-half)
                        .left(gpui::relative(group.x))
                        .w(gpui::relative(group.w))
                        .h(look.hit)
                        .cursor(CursorStyle::ResizeUpDown),
                };
                frame.on_mouse_down(
                    MouseButton::Left,
                    move |event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        if event.click_count == 2 {
                            *press.drag.borrow_mut() = None;
                            if let Some(resize) = &resize {
                                resize(&sash.path, sash.index, reset, window, cx);
                            }
                            return;
                        }
                        *press.drag.borrow_mut() = Some(SashDrag {
                            sash: sash.clone(),
                            range,
                        });
                        window.refresh();
                    },
                )
            });
        let watcher = {
            let state = state.clone();
            let resize = self.on_resize.clone();
            canvas(
                {
                    let slot = state.bounds.clone();
                    move |bounds, _, _| slot.set(Some(bounds))
                },
                move |bounds, _, window, _| {
                    if state.drag.borrow().is_none() {
                        return;
                    }
                    let moving = state.clone();
                    let resize = resize.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let Some(drag) = moving.drag.borrow().clone() else {
                            return;
                        };
                        if event.pressed_button != Some(MouseButton::Left) {
                            *moving.drag.borrow_mut() = None;
                            window.refresh();
                            return;
                        }
                        let boundary = along(&drag.sash, bounds, event.position)
                            .clamp(drag.range.0, drag.range.1);
                        if let Some(resize) = resize.as_ref() {
                            resize(&drag.sash.path, drag.sash.index, boundary, window, cx);
                        }
                    });
                    let released = state.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, window, _| {
                        if phase == DispatchPhase::Capture
                            && released.drag.borrow_mut().take().is_some()
                        {
                            window.refresh();
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
        };
        div()
            .id(id.clone())
            .relative()
            .size_full()
            .child(watcher)
            .children(panes)
            .children(sashes)
    }
}
