use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Bounds, Context, Hsla, IntoElement, Modifiers, ParentElement, Pixels, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, px,
};
use minicode_app_client::rules::blobs::Blob;
use minicode_theme::{MiniMode, minibot_tokens};
use minicode_ui::Backdrop;
use minicode_ui::modal::{Motion, transition};
use minicode_ui::photos::decoded_image;
use minicode_ui::viewer::{Gallery, Play, ViewerItem, ViewerLook, Viewing, viewer};

fn look(motion: Motion, close_border: Option<Hsla>) -> ViewerLook {
    let t = minibot_tokens(MiniMode::Night);
    ViewerLook {
        canvas: t.canvas,
        checker: [t.ink, t.canvas.opacity(0.14)],
        scrim: t.dialog_backdrop,
        ease: t.ease,
        motion,
        blur: None,
        label_prefix: "".into(),
        radius: px(0.),
        shadow: Vec::new(),
        close_fill: t.sunk,
        close_hover: t.sunk2,
        close_ink: t.ink2,
        close_hover_ink: t.ink,
        close_border,
        close_shadow: Vec::new(),
        close_blur: None,
        close_ring: None,
        close_label: "Close".into(),
        close_tooltip: None,
        previous_tooltip: None,
        next_tooltip: None,
        padding: px(24.),
        close: px(36.),
        close_inset: px(16.),
        close_icon: px(16.),
        video_fill: t.sunk,
    }
}

struct Host {
    look: ViewerLook,
    viewing: Viewing,
    focus: minicode_ui::modal::ModalFocus,
    closed: Rc<Cell<usize>>,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(viewer(
            &self.look,
            window,
            cx,
            &self.viewing,
            &self.focus,
            {
                let closed = self.closed.clone();
                move |_, _| closed.set(closed.get() + 1)
            },
        ))
    }
}

fn open(look: ViewerLook, cx: &mut TestAppContext) -> &mut VisualTestContext {
    open_counting(look, Rc::new(Cell::new(0)), cx)
}

fn open_counting(
    look: ViewerLook,
    closed: Rc<Cell<usize>>,
    cx: &mut TestAppContext,
) -> &mut VisualTestContext {
    let item = photo("wide.svg", 840, 300, cx);
    open_gallery(look, closed, vec![item], 0, cx)
}

fn photo(name: &str, width: u32, height: u32, cx: &mut TestAppContext) -> ViewerItem {
    assert!(
        width.max(height) >= 512,
        "decoding enlarges an SVG whose long edge is under 512"
    );
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}"><rect width="{width}" height="{height}" fill="red"/></svg>"#
    );
    let blob = Blob {
        name: name.into(),
        mime_type: "image/svg+xml".into(),
        size: svg.len() as u64,
        bytes: svg.into_bytes(),
    };
    let image = decoded_image(blob, cx.update(|cx| cx.svg_renderer())).expect("the svg decodes");
    ViewerItem::image(image, name.into())
}

fn open_gallery(
    look: ViewerLook,
    closed: Rc<Cell<usize>>,
    items: Vec<ViewerItem>,
    start: usize,
    cx: &mut TestAppContext,
) -> &mut VisualTestContext {
    let gallery = Gallery::new(items.into(), start).expect("the start is one of the items");
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let focus = minicode_ui::modal::ModalFocus::new(cx);
        focus.focus(window, cx);
        Host {
            look,
            viewing: Viewing::new(gallery, cx.background_executor().now()),
            focus,
            closed,
        }
    });
    cx.run_until_parked();
    cx
}

fn arrows(cx: &mut VisualTestContext) -> (bool, bool) {
    (
        cx.debug_bounds("viewer-previous").is_some(),
        cx.debug_bounds("viewer-next").is_some(),
    )
}

fn shown_size(cx: &mut VisualTestContext) -> (Pixels, Pixels) {
    let image = cx.debug_bounds("viewer-image").expect("the photo");
    (image.size.width, image.size.height)
}

fn press(key: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(key);
    cx.run_until_parked();
}

fn filters(cx: &mut VisualTestContext) -> Vec<(gpui::Bounds<gpui::ScaledPixels>, f32, Hsla)> {
    cx.update(|window, _| {
        window
            .painted_quads()
            .iter()
            .filter_map(|quad| {
                let filter = gpui::backdrop_filter(quad)?;
                Some((quad.bounds, filter.sigma, quad.background.as_solid()?))
            })
            .collect()
    })
}

fn rings(color: Hsla, cx: &mut VisualTestContext) -> usize {
    cx.update(|window, _| {
        window
            .painted_quads()
            .iter()
            .filter(|quad| quad.border_color == color && quad.border_widths.top.0 > 1.)
            .count()
    })
}

fn resting_top(cx: &mut VisualTestContext) -> Pixels {
    let image = cx.debug_bounds("viewer-image").expect("the photo");
    let viewport = cx.update(|window, _| window.viewport_size());
    (viewport.height - image.size.height) / 2.
}

fn close_quads(cx: &mut VisualTestContext) -> (Bounds<Pixels>, Vec<gpui::Quad>) {
    let close = cx.debug_bounds("viewer-close").expect("the close button");
    let scale = cx.update(|window, _| window.scale_factor());
    let scaled = close.scale(scale);
    let quads = cx.update(|window, _| window.painted_quads());
    let on_close = quads
        .into_iter()
        .filter(|quad| quad.bounds == scaled)
        .collect();
    (close, on_close)
}

#[gpui::test]
fn the_viewer_puts_a_two_neutral_checkerboard_under_the_image_box(cx: &mut TestAppContext) {
    let look = look(Motion::None, None);
    let checker = look.checker;
    let cx = open(look, cx);
    let image = cx.debug_bounds("viewer-image").expect("the photo");
    let background = cx
        .debug_bounds("viewer-checkerboard")
        .expect("transparency background");
    assert_eq!(background, image);
    assert!(image.size.width > px(0.) && image.size.height > px(0.));
    let quads = cx.update(|window, _| window.painted_quads());
    for color in checker {
        assert!(
            quads
                .iter()
                .any(|quad| quad.background.as_solid() == Some(color)),
            "a checkerboard neutral was not painted"
        );
    }
    let scale = cx.update(|window, _| window.scale_factor());
    let cells: Vec<_> = quads
        .iter()
        .filter(|quad| quad.background.as_solid() == Some(checker[1]))
        .collect();
    assert!(cells.len() > 1, "a solid fill is not a checkerboard");
    for cell in cells {
        assert!(cell.bounds.size.width <= px(8.).scale(scale));
        assert!(cell.bounds.size.height <= px(8.).scale(scale));
    }
}

#[gpui::test]
fn an_instant_viewer_shows_its_photo_in_place_at_once_and_leaves_with_no_wait(
    cx: &mut TestAppContext,
) {
    let cx = open(look(Motion::None, None), cx);
    let image = cx.debug_bounds("viewer-image").expect("the photo");
    assert_eq!(image.origin.y, resting_top(cx));
    assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 0);
    assert_eq!(
        cx.update(|_, cx| transition(Motion::None, cx)),
        Duration::ZERO
    );
}

#[gpui::test]
fn a_close_line_paints_on_the_close_button_and_the_hover_fill_replaces_its_fill(
    cx: &mut TestAppContext,
) {
    let t = minibot_tokens(MiniMode::Night);
    let cx = open(look(Motion::None, Some(t.line2)), cx);
    let (close, quads) = close_quads(cx);
    assert!(
        quads
            .iter()
            .any(|quad| quad.border_color == t.line2 && quad.border_widths.top.0 > 0.),
        "no line around the close button: {quads:?}"
    );
    assert!(
        quads
            .iter()
            .any(|quad| quad.background.as_solid() == Some(t.sunk))
    );
    cx.simulate_mouse_move(close.center(), None, Modifiers::none());
    cx.run_until_parked();
    let (_, hovered) = close_quads(cx);
    assert!(
        hovered
            .iter()
            .any(|quad| quad.background.as_solid() == Some(t.sunk2)),
        "no hover fill under the pointer: {hovered:?}"
    );
}

#[gpui::test]
fn a_ringed_look_takes_focus_to_the_close_button_which_rings_after_a_key_and_closes_on_enter(
    cx: &mut TestAppContext,
) {
    let t = minibot_tokens(MiniMode::Night);
    let ringed = ViewerLook {
        close_ring: Some(t.accent),
        ..look(Motion::None, Some(t.line2))
    };
    let closed = Rc::new(Cell::new(0));
    let cx = open_counting(ringed, closed.clone(), cx);
    assert_eq!(rings(t.accent, cx), 0, "a pointer open shows no ring");
    cx.simulate_keystrokes("shift");
    cx.run_until_parked();
    assert_eq!(
        rings(t.accent, cx),
        1,
        "the focused close button has no ring"
    );
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("enter parses"),
    });
    cx.run_until_parked();
    assert_eq!(
        closed.get(),
        1,
        "Enter on the focused close button did not close"
    );
}

#[gpui::test]
fn the_look_blurs_behind_the_scrim_and_behind_the_close_button_whose_frost_takes_the_hover_fill(
    cx: &mut TestAppContext,
) {
    let t = minibot_tokens(MiniMode::Night);
    let frosted = ViewerLook {
        blur: Some(Backdrop {
            blur: px(4.),
            saturation: 1.,
        }),
        close_blur: Some(Backdrop {
            blur: px(12.),
            saturation: 1.,
        }),
        ..look(Motion::None, Some(t.line2))
    };
    let cx = open(frosted, cx);
    let scale = cx.update(|window, _| window.scale_factor());
    let viewport = cx.update(|window, _| window.viewport_size());
    let close = cx.debug_bounds("viewer-close").expect("the close button");
    let inside = gpui::Bounds::new(
        close.origin + gpui::point(px(1.), px(1.)),
        close.size - gpui::size(px(2.), px(2.)),
    )
    .scale(scale);
    let whole = gpui::Bounds::new(gpui::point(px(0.), px(0.)), viewport).scale(scale);
    let painted = filters(cx);
    assert!(
        painted
            .iter()
            .any(|(bounds, sigma, _)| *bounds == whole && (sigma - 4. * scale).abs() < 0.01),
        "no 4 px blur over the window: {painted:?}"
    );
    assert!(
        painted.iter().any(|(bounds, sigma, fill)| *bounds == inside
            && (sigma - 12. * scale).abs() < 0.01
            && *fill == t.sunk),
        "no 12 px frost inside the close button's line: {painted:?}"
    );
    cx.simulate_mouse_move(close.center(), None, Modifiers::none());
    cx.run_until_parked();
    let hovered = filters(cx);
    assert!(
        hovered
            .iter()
            .any(|(bounds, _, fill)| *bounds == inside && *fill == t.sunk2),
        "the frost kept its rest fill under the pointer: {hovered:?}"
    );
}

#[gpui::test]
fn three_photos_step_by_arrow_buttons_and_keys_and_stop_at_either_end(cx: &mut TestAppContext) {
    let items = vec![
        photo("first.svg", 600, 200, cx),
        photo("second.svg", 520, 520, cx),
        photo("third.svg", 200, 600, cx),
    ];
    let closed = Rc::new(Cell::new(0));
    let cx = open_gallery(look(Motion::None, None), closed.clone(), items, 0, cx);
    assert_eq!(arrows(cx), (false, true), "the first photo only goes on");
    assert_eq!(shown_size(cx), (px(600.), px(200.)));
    press("right", cx);
    assert_eq!(arrows(cx), (true, true), "the middle photo goes both ways");
    assert_eq!(shown_size(cx), (px(520.), px(520.)));
    let next = cx.debug_bounds("viewer-next").expect("the next arrow");
    cx.simulate_click(next.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(arrows(cx), (true, false), "the last photo only goes back");
    assert_eq!(shown_size(cx), (px(200.), px(600.)));
    press("right", cx);
    assert_eq!(shown_size(cx), (px(200.), px(600.)), "Right wrapped around");
    press("shift-left", cx);
    assert_eq!(
        shown_size(cx),
        (px(200.), px(600.)),
        "a modified arrow stepped"
    );
    press("left", cx);
    assert_eq!(shown_size(cx), (px(520.), px(520.)));
    let previous = cx.debug_bounds("viewer-previous").expect("the back arrow");
    cx.simulate_click(previous.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(shown_size(cx), (px(600.), px(200.)));
    press("left", cx);
    assert_eq!(shown_size(cx), (px(600.), px(200.)), "Left wrapped around");
    assert_eq!(closed.get(), 0, "stepping closed the viewer");
}

#[gpui::test]
fn a_viewer_opened_on_a_later_photo_starts_there(cx: &mut TestAppContext) {
    let items = vec![
        photo("first.svg", 600, 200, cx),
        photo("second.svg", 520, 520, cx),
    ];
    let cx = open_gallery(
        look(Motion::None, None),
        Rc::new(Cell::new(0)),
        items,
        1,
        cx,
    );
    assert_eq!(arrows(cx), (true, false));
    assert_eq!(shown_size(cx), (px(520.), px(520.)));
}

#[gpui::test]
fn a_lone_photo_has_no_arrows_and_ignores_arrow_keys(cx: &mut TestAppContext) {
    let closed = Rc::new(Cell::new(0));
    let cx = open_counting(look(Motion::None, None), closed.clone(), cx);
    assert_eq!(arrows(cx), (false, false));
    let before = shown_size(cx);
    press("right", cx);
    press("left", cx);
    assert_eq!(arrows(cx), (false, false));
    assert_eq!(shown_size(cx), before);
    assert_eq!(closed.get(), 0);
}

#[gpui::test]
fn the_arrows_sit_beside_a_photo_that_fills_the_width_not_over_it(cx: &mut TestAppContext) {
    let items = vec![
        photo("small.svg", 520, 520, cx),
        photo("panorama.svg", 8000, 300, cx),
        photo("other.svg", 520, 520, cx),
    ];
    let cx = open_gallery(
        look(Motion::None, None),
        Rc::new(Cell::new(0)),
        items,
        1,
        cx,
    );
    let image = cx.debug_bounds("viewer-image").expect("the photo");
    for arrow in ["viewer-previous", "viewer-next"] {
        let arrow = cx.debug_bounds(arrow).expect("an arrow");
        assert!(
            !image.intersects(&arrow),
            "an arrow {arrow:?} covers the photo {image:?}"
        );
    }
}

#[gpui::test]
fn a_video_between_photos_is_a_stop_whose_play_control_plays_it_and_keeps_the_viewer(
    cx: &mut TestAppContext,
) {
    let played = Rc::new(Cell::new(0));
    let play = {
        let played = played.clone();
        Play::new(move |_, _| played.set(played.get() + 1))
    };
    let items = vec![
        photo("first.svg", 600, 200, cx),
        ViewerItem::video(play, "clip.mp4".into()),
        photo("last.svg", 520, 520, cx),
    ];
    let closed = Rc::new(Cell::new(0));
    let cx = open_gallery(look(Motion::None, None), closed.clone(), items, 0, cx);
    assert!(cx.debug_bounds("viewer-video").is_none());
    press("right", cx);
    assert!(
        cx.debug_bounds("viewer-image").is_none(),
        "the video shows no photo"
    );
    assert!(
        cx.debug_bounds("viewer-video").is_some(),
        "the video has a tile"
    );
    assert_eq!(arrows(cx), (true, true));
    let play = cx.debug_bounds("viewer-play").expect("the play control");
    cx.simulate_click(play.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(played.get(), 1, "the play control did not play");
    assert_eq!(closed.get(), 0, "playing closed the viewer");
    press("right", cx);
    assert_eq!(
        shown_size(cx),
        (px(520.), px(520.)),
        "Right skipped past the video"
    );
    press("left", cx);
    press("left", cx);
    assert_eq!(shown_size(cx), (px(600.), px(200.)));
    assert_eq!(played.get(), 1, "stepping past a video played it");
}
