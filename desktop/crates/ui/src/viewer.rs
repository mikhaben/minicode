use crate::focus::TracksButton;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, BoxShadow, ContentMask, Div, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Pixels, Role, SharedString, Size, Stateful,
    StatefulInteractiveElement, Styled, Window, canvas, div, fill, point, prelude::*, px, size,
};

use crate::a11y::Named;
use crate::backdrop::{Backdrop, backdrop};
use crate::focus;
use crate::modal::{Modal, Motion, Phase, modal_with_keys};
use crate::photos::Decoded;
use crate::tooltip::tooltip;
use crate::{Icon, LucideIcon};

const CLOSE: &str = "viewer-close";
const PREVIOUS: &str = "viewer-previous";
const NEXT: &str = "viewer-next";
pub const PREVIOUS_LABEL: &str = "Previous";
pub const NEXT_LABEL: &str = "Next";
const PLAY: &str = "viewer-play";
const PLAY_PREFIX: &str = "Play ";
const CHECKER_SQUARE: f32 = 8.;
const VIDEO_TILE: (f32, f32) = (640., 360.);

#[derive(Clone, Debug, PartialEq)]
pub struct ViewerLook {
    pub canvas: Hsla,
    pub checker: [Hsla; 2],
    pub scrim: Hsla,
    pub ease: [f32; 4],
    pub motion: Motion,
    pub blur: Option<Backdrop>,
    pub label_prefix: SharedString,
    pub radius: Pixels,
    pub shadow: Vec<BoxShadow>,
    pub close_fill: Hsla,
    pub close_hover: Hsla,
    pub close_ink: Hsla,
    pub close_hover_ink: Hsla,
    pub close_border: Option<Hsla>,
    pub close_shadow: Vec<BoxShadow>,
    pub close_blur: Option<Backdrop>,
    pub close_ring: Option<Hsla>,
    pub close_label: SharedString,
    pub close_tooltip: Option<SharedString>,
    pub previous_tooltip: Option<SharedString>,
    pub next_tooltip: Option<SharedString>,
    pub padding: Pixels,
    pub close: Pixels,
    pub close_inset: Pixels,
    pub close_icon: Pixels,
    pub video_fill: Hsla,
}

#[derive(Clone)]
struct ButtonState {
    focus: focus::ButtonFocus,
    focused: Rc<Cell<bool>>,
    hovered: Rc<Cell<bool>>,
}

static OPENINGS: AtomicU64 = AtomicU64::new(0);

pub type PlayAction = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct Play(PlayAction);

impl Play {
    pub fn new(play: impl Fn(&mut Window, &mut App) + 'static) -> Play {
        Play(Rc::new(play))
    }
}

impl std::fmt::Debug for Play {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Play")
    }
}

#[derive(Clone, Debug)]
pub enum Media {
    Image(Decoded),
    Video(Play),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct ViewerItem {
    pub name: String,
    pub media: Media,
    pub attachment: Option<minicode_protocol::sessions::Attachment>,
}

impl ViewerItem {
    pub fn image(image: Decoded, name: String) -> ViewerItem {
        ViewerItem {
            name,
            media: Media::Image(image),
            attachment: None,
        }
    }

    pub fn with_attachment(
        mut self,
        attachment: Option<minicode_protocol::sessions::Attachment>,
    ) -> ViewerItem {
        self.attachment = attachment;
        self
    }

    pub fn video(play: Play, name: String) -> ViewerItem {
        ViewerItem {
            name,
            media: Media::Video(play),
            attachment: None,
        }
    }

    fn size(&self) -> (f32, f32) {
        match &self.media {
            Media::Image(image) => (image.width, image.height),
            Media::Video(_) | Media::Failed(_) => VIDEO_TILE,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Gallery {
    items: Rc<[ViewerItem]>,
    start: usize,
}

impl Gallery {
    pub fn new(items: Rc<[ViewerItem]>, start: usize) -> Option<Gallery> {
        (start < items.len()).then_some(Gallery { items, start })
    }

    pub fn items(&self) -> &[ViewerItem] {
        &self.items
    }

    pub fn start(&self) -> usize {
        self.start
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Previous,
    Next,
}

pub fn neighbor(count: usize, index: usize, step: Step) -> Option<usize> {
    match step {
        Step::Previous => index.checked_sub(1),
        Step::Next => (index + 1 < count).then_some(index + 1),
    }
}

fn step_of(event: &KeyDownEvent) -> Option<Step> {
    if event.keystroke.modifiers.modified() {
        return None;
    }
    match event.keystroke.key.as_str() {
        "left" => Some(Step::Previous),
        "right" => Some(Step::Next),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct Viewing {
    gallery: Gallery,
    pub phase: Phase,
    pub since: Instant,
    opening: u64,
}

impl Viewing {
    pub fn new(gallery: Gallery, since: Instant) -> Viewing {
        Viewing {
            gallery,
            phase: Phase::Entering,
            since,
            opening: OPENINGS.fetch_add(1, Ordering::Relaxed),
        }
    }

    pub fn gallery(&self) -> &Gallery {
        &self.gallery
    }

    pub fn opening(&self) -> u64 {
        self.opening
    }

    pub fn replace_image(&mut self, index: usize, image: Decoded) -> Option<Decoded> {
        let mut items: Vec<ViewerItem> = self.gallery.items.to_vec();
        let item = items.get_mut(index)?;
        let previous = match std::mem::replace(&mut item.media, Media::Image(image)) {
            Media::Image(previous) => Some(previous),
            Media::Video(_) | Media::Failed(_) => None,
        };
        self.gallery.items = Rc::from(items);
        previous
    }

    pub fn fail_image(&mut self, index: usize, message: String) -> Option<Decoded> {
        let mut items: Vec<ViewerItem> = self.gallery.items.to_vec();
        let item = items.get_mut(index)?;
        let previous = match std::mem::replace(&mut item.media, Media::Failed(message)) {
            Media::Image(previous) => Some(previous),
            Media::Video(_) | Media::Failed(_) => None,
        };
        self.gallery.items = Rc::from(items);
        previous
    }

    pub fn release_from_atlas(self, cx: &mut App) {
        let images: Vec<Decoded> = self
            .gallery
            .items
            .iter()
            .filter_map(|item| match &item.media {
                Media::Image(image) => Some(image.clone()),
                Media::Video(_) | Media::Failed(_) => None,
            })
            .collect();
        drop(self);
        for image in images {
            image.release_from_atlas(cx);
        }
    }
}

struct Shown(usize);

pub fn fitted(
    width: f32,
    height: f32,
    viewport: Size<Pixels>,
    padding: Size<Pixels>,
) -> Size<Pixels> {
    let room_w = (viewport.width - padding.width * 2.).as_f32().max(0.);
    let room_h = (viewport.height - padding.height * 2.).as_f32().max(0.);
    let scale = (room_w / width.max(1.))
        .min(room_h / height.max(1.))
        .min(1.);
    size(px(width * scale), px(height * scale))
}

fn checkerboard(colors: [Hsla; 2], radius: Pixels) -> impl IntoElement {
    div()
        .debug_selector(|| "viewer-checkerboard".into())
        .absolute()
        .inset_0()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    window.paint_quad(fill(bounds, colors[0]).corner_radii(radius));
                    let columns = (bounds.size.width.as_f32() / CHECKER_SQUARE).ceil() as usize;
                    let rows = (bounds.size.height.as_f32() / CHECKER_SQUARE).ceil() as usize;
                    for row in 0..rows {
                        for column in 0..columns {
                            if (row + column) % 2 == 0 {
                                continue;
                            }
                            let origin = bounds.origin
                                + point(
                                    px(column as f32 * CHECKER_SQUARE),
                                    px(row as f32 * CHECKER_SQUARE),
                                );
                            let cell =
                                Bounds::new(origin, size(px(CHECKER_SQUARE), px(CHECKER_SQUARE)))
                                    .intersect(&bounds);
                            let corner = (cell.left() < bounds.left() + radius
                                || cell.right() > bounds.right() - radius)
                                && (cell.top() < bounds.top() + radius
                                    || cell.bottom() > bounds.bottom() - radius);
                            if corner {
                                window.with_content_mask(
                                    Some(ContentMask { bounds: cell }),
                                    |window| {
                                        window.paint_quad(
                                            fill(bounds, colors[1]).corner_radii(radius),
                                        );
                                    },
                                );
                            } else {
                                window.paint_quad(fill(cell, colors[1]));
                            }
                        }
                    }
                },
            )
            .size_full(),
        )
}

fn button_state(id: &'static str, window: &mut Window, cx: &mut App) -> ButtonState {
    window
        .use_keyed_state(SharedString::from(format!("{id}-state")), cx, |_, cx| {
            ButtonState {
                focus: focus::ButtonFocus::new(cx),
                focused: Rc::new(Cell::new(false)),
                hovered: Rc::new(Cell::new(false)),
            }
        })
        .read(cx)
        .clone()
}

fn line(look: &ViewerLook) -> Option<(Hsla, Pixels)> {
    look.close_border.map(|line| (line, px(1.)))
}

fn inner_radius(look: &ViewerLook) -> Pixels {
    look.close / 2. - line(look).map_or(px(0.), |(_, width)| width)
}

fn round_button(
    look: &ViewerLook,
    state: &ButtonState,
    id: &'static str,
    label: SharedString,
    icon: LucideIcon,
    tooltip_text: Option<SharedString>,
) -> Stateful<Div> {
    let fill = if state.hovered.get() {
        look.close_hover
    } else {
        look.close_fill
    };
    let line = line(look);
    let inner_radius = inner_radius(look);
    let hovered = state.hovered.clone();
    div()
        .id(id)
        .named(Role::Button, label)
        .debug_selector(move || id.into())
        .size(look.close)
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .when_some(line, |button, (line, width)| {
            button.border(width).border_color(line)
        })
        .shadow(look.close_shadow.clone())
        .map(|button| match look.close_blur {
            Some(blur) => button.child(backdrop(blur, fill, inner_radius)),
            None => button.bg(fill),
        })
        .group(id)
        .on_hover(move |over, window, _| {
            if hovered.replace(*over) != *over {
                window.refresh();
            }
        })
        .when_some(tooltip_text, |button, text| button.tooltip(tooltip(text)))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Icon::new(icon, look.close_icon, look.close_ink)
                .group_hover_color(id, look.close_hover_ink),
        )
}

fn media(item: &ViewerItem, look: &ViewerLook, window: &mut Window, cx: &mut App) -> AnyElement {
    match &item.media {
        Media::Image(image) => div()
            .size_full()
            .child(checkerboard(look.checker, look.radius))
            .child(
                crate::photos::decoded_img(image.image.clone())
                    .debug_selector(|| "viewer-image".into())
                    .size_full()
                    .rounded(look.radius),
            )
            .into_any_element(),
        Media::Video(play) => {
            let state = button_state(PLAY, window, cx);
            let (tile, button) = (play.0.clone(), play.0.clone());
            div()
                .id("viewer-video")
                .debug_selector(|| "viewer-video".into())
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(look.radius)
                .bg(look.video_fill)
                .cursor_pointer()
                .on_click(move |_, window, cx| tile(window, cx))
                .child(
                    round_button(
                        look,
                        &state,
                        PLAY,
                        SharedString::from(format!("{PLAY_PREFIX}{}", item.name)),
                        LucideIcon::Play,
                        None,
                    )
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        button(window, cx)
                    }),
                )
                .into_any_element()
        }
        Media::Failed(message) => div()
            .id("viewer-error")
            .debug_selector(|| "viewer-error".into())
            .named(Role::Alert, message.clone())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .px(px(24.))
            .rounded(look.radius)
            .bg(look.video_fill)
            .text_color(look.close_ink)
            .child(Icon::new(
                LucideIcon::FileImage,
                look.close_icon,
                look.close_ink,
            ))
            .child(div().text_center().child(message.clone()))
            .into_any_element(),
    }
}

pub fn viewer(
    look: &ViewerLook,
    window: &mut Window,
    cx: &mut App,
    viewing: &Viewing,
    focus: &crate::modal::ModalFocus,
    close: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let gallery = viewing.gallery.clone();
    let count = gallery.items.len();
    let shown = window.use_keyed_state(
        SharedString::from(format!("viewer-shown-{}", viewing.opening)),
        cx,
        |_, _| Shown(gallery.start),
    );
    let index = shown.read(cx).0;
    let item = &gallery.items[index];
    let navigates = count > 1;
    let padding = size(
        if navigates {
            look.padding.max(look.close_inset * 2. + look.close)
        } else {
            look.padding
        },
        look.padding,
    );
    let (width, height) = item.size();
    let fit = fitted(width, height, window.viewport_size(), padding);
    let go = move |step: Step, cx: &mut App| -> bool {
        let Some(next) = neighbor(count, shown.read(cx).0, step) else {
            return false;
        };
        shown.update(cx, |shown, cx| {
            shown.0 = next;
            cx.notify();
        });
        true
    };
    let state = button_state(CLOSE, window, cx);
    if look.close_ring.is_some() && !state.focused.replace(true) {
        state.focus.focus(window, cx);
    }
    let ring = look
        .close_ring
        .filter(|_| state.focus.is_focus_visible(window))
        .map(|color| {
            focus::ring(
                inner_radius(look),
                line(look).map_or(px(0.), |(_, width)| width),
                color,
            )
        });
    let button_close = close.clone();
    let close_button = round_button(
        look,
        &state,
        CLOSE,
        look.close_label.clone(),
        LucideIcon::X,
        look.close_tooltip.clone(),
    )
    .when(look.close_ring.is_some(), |button| {
        button.track_button(&state.focus)
    })
    .absolute()
    .top(look.close_inset)
    .right(look.close_inset)
    .on_click(move |_, window, cx| button_close(window, cx))
    .children(ring);
    let arrows = [
        (
            Step::Previous,
            PREVIOUS,
            PREVIOUS_LABEL,
            LucideIcon::ChevronLeft,
        ),
        (Step::Next, NEXT, NEXT_LABEL, LucideIcon::ChevronRight),
    ]
    .into_iter()
    .filter(|(step, ..)| neighbor(count, index, *step).is_some())
    .map(|(step, id, label, icon)| {
        let state = button_state(id, window, cx);
        let tooltip_text = match step {
            Step::Previous => look.previous_tooltip.clone(),
            Step::Next => look.next_tooltip.clone(),
        };
        let go = go.clone();
        let button = round_button(look, &state, id, label.into(), icon, tooltip_text).on_click(
            move |_, _, cx| {
                go(step, cx);
            },
        );
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .map(|side| match step {
                Step::Previous => side.left(look.close_inset),
                Step::Next => side.right(look.close_inset),
            })
            .flex()
            .items_center()
            .child(button)
    })
    .collect::<Vec<_>>();
    let content = div()
        .id("viewer")
        .named(
            Role::Dialog,
            SharedString::from(format!("{}{}", look.label_prefix, item.name)),
        )
        .size_full()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .px(padding.width)
        .py(padding.height)
        .bg(look.canvas)
        .child(
            div()
                .relative()
                .flex_none()
                .w(fit.width)
                .h(fit.height)
                .rounded(look.radius)
                .shadow(look.shadow.clone())
                .child(media(item, look, window, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
        )
        .children(arrows)
        .child(close_button);
    modal_with_keys(
        window,
        cx,
        Modal {
            id: "viewer".into(),
            scrim: look.scrim,
            ease: look.ease,
            motion: look.motion,
            blur: look.blur,
            phase: viewing.phase,
            opening: 0,
        },
        focus,
        content,
        close,
        move |event, _, cx| step_of(event).is_some_and(|step| go(step, cx)),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::{px, size};

    use super::{Step, fitted, neighbor};

    const PADDING: f32 = 48.;

    #[test]
    fn a_photo_fits_inside_48_points_of_padding_and_never_grows() {
        let window = size(px(1440.), px(900.));
        assert_eq!(
            fitted(840., 300., window, size(px(PADDING), px(PADDING))),
            size(px(840.), px(300.))
        );
        assert_eq!(
            fitted(2688., 1608., window, size(px(PADDING), px(PADDING))),
            size(px(1344.), px(804.))
        );
        assert_eq!(
            fitted(400., 4000., window, size(px(PADDING), px(PADDING))),
            size(px(80.4), px(804.))
        );
    }

    #[test]
    fn stepping_stops_at_either_end_without_wrapping() {
        assert_eq!(neighbor(3, 0, Step::Previous), None);
        assert_eq!(neighbor(3, 0, Step::Next), Some(1));
        assert_eq!(neighbor(3, 1, Step::Previous), Some(0));
        assert_eq!(neighbor(3, 1, Step::Next), Some(2));
        assert_eq!(neighbor(3, 2, Step::Previous), Some(1));
        assert_eq!(neighbor(3, 2, Step::Next), None);
        assert_eq!(neighbor(1, 0, Step::Previous), None);
        assert_eq!(neighbor(1, 0, Step::Next), None);
    }
}
