use std::f32::consts::{PI, TAU};
use std::time::Duration;

use gpui::{
    App, Bounds, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, PathBuilder,
    Pixels, Point, Stateful, Styled, Window, canvas, div, point, prelude::*, px,
};
use minicode_theme::{RADIUS_DESKTOP, SHADOW_PANEL};

use crate::backdrop::{Backdrop, backdrop};
use crate::focus::{Reachable, minicode_outline};
use crate::motion::{Pose, Rate, looping};
use crate::popover::frost_border;
use crate::theme::theme;
use crate::type_scale::{PX_12_5, TextStep, TypeScaled};

pub const GLASS_PILL_HEIGHT: Pixels = px(26.);
pub const GLASS_PILL_TEXT: TextStep = PX_12_5;
pub const FLOATING_TINT: f32 = 0.6;
pub const FLOATING_BLUR: Pixels = px(8.);
const FLOATING_GLASS: Backdrop = Backdrop {
    blur: FLOATING_BLUR,
    saturation: 1.6,
};
const PAD: Pixels = px(2.);
const BORDER: Pixels = px(1.);
const BUTTON_GAP: Pixels = px(6.);
const BUTTON_PAD: Pixels = px(6.);
const ORBIT: Duration = Duration::from_millis(2400);
const ORBIT_DARK_UNTIL: f32 = 0.55;
const ORBIT_PEAK: f32 = 0.75;
const ORBIT_DARK_FROM: f32 = 0.9;
const ORBIT_SAMPLES: usize = 160;
const STILL_ROTATION: f32 = 0.5;

pub fn orbit_light(turn: f32) -> f32 {
    let turn = turn.rem_euclid(1.);
    if turn <= ORBIT_DARK_UNTIL || turn >= ORBIT_DARK_FROM {
        0.
    } else if turn <= ORBIT_PEAK {
        (turn - ORBIT_DARK_UNTIL) / (ORBIT_PEAK - ORBIT_DARK_UNTIL)
    } else {
        (ORBIT_DARK_FROM - turn) / (ORBIT_DARK_FROM - ORBIT_PEAK)
    }
}

fn stadium_point(bounds: Bounds<Pixels>, inset: Pixels, at: f32) -> Point<Pixels> {
    let width = f32::from(bounds.size.width) - f32::from(inset) * 2.;
    let height = f32::from(bounds.size.height) - f32::from(inset) * 2.;
    let radius = (height / 2.).min(width / 2.);
    let straight = (width - radius * 2.).max(0.);
    let perimeter = straight * 2. + TAU * radius;
    let along = at.rem_euclid(1.) * perimeter;
    let left = f32::from(bounds.origin.x) + f32::from(inset);
    let top = f32::from(bounds.origin.y) + f32::from(inset);
    let arc = PI * radius;
    let (x, y) = if along < straight {
        (left + radius + along, top)
    } else if along < straight + arc {
        let angle = -PI / 2. + (along - straight) / radius;
        (
            left + radius + straight + radius * angle.cos(),
            top + radius + radius * angle.sin(),
        )
    } else if along < straight * 2. + arc {
        (
            left + radius + straight - (along - straight - arc),
            top + radius * 2.,
        )
    } else {
        let angle = PI / 2. + (along - straight * 2. - arc) / radius;
        (
            left + radius + radius * angle.cos(),
            top + radius + radius * angle.sin(),
        )
    };
    point(px(x), px(y))
}

fn clockwise_turn_from_top(center: Point<Pixels>, at: Point<Pixels>) -> f32 {
    let dx = f32::from(at.x - center.x);
    let dy = f32::from(at.y - center.y);
    dx.atan2(-dy).rem_euclid(TAU) / TAU
}

fn paint_orbit(bounds: Bounds<Pixels>, rotation: f32, window: &mut Window, cx: &App) {
    let working = theme(cx).working;
    let center = bounds.center();
    let inset = BORDER / 2.;
    for sample in 0..ORBIT_SAMPLES {
        let from = stadium_point(bounds, inset, sample as f32 / ORBIT_SAMPLES as f32);
        let to = stadium_point(bounds, inset, (sample + 1) as f32 / ORBIT_SAMPLES as f32);
        let middle = point((from.x + to.x) / 2., (from.y + to.y) / 2.);
        let light = orbit_light(clockwise_turn_from_top(center, middle) - rotation);
        if light <= 0. {
            continue;
        }
        let mut path = PathBuilder::stroke(BORDER);
        path.move_to(from);
        path.line_to(to);
        if let Ok(path) = path.build() {
            window.paint_path(path, working.opacity(working.a * light));
        }
    }
}

fn orbit(id: ElementId) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .child(looping(id, ORBIT, Rate::Smooth, |pose| {
            let rotation = match pose {
                Pose::Moving(phase) => phase,
                Pose::Still(_) => 0.,
            };
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| paint_orbit(bounds, rotation, window, cx),
            )
            .size_full()
        }))
}

pub fn still_edge() -> impl IntoElement {
    div()
        .debug_selector(|| "glass-still-edge".to_owned())
        .absolute()
        .inset_0()
        .child(
            canvas(
                |_, _, _| {},
                |bounds, _, window, cx| paint_orbit(bounds, STILL_ROTATION, window, cx),
            )
            .size_full(),
        )
}

pub fn floating_tint(surface: Hsla) -> Hsla {
    surface.opacity(FLOATING_TINT)
}

pub fn floating_glass(surface: Hsla, radius: Pixels) -> impl IntoElement {
    backdrop(FLOATING_GLASS, floating_tint(surface), radius)
}

pub fn glass_pill(
    id: impl Into<ElementId>,
    busy: bool,
    content: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    let id = id.into();
    let radius = RADIUS_DESKTOP.pill;
    div()
        .id(id.clone())
        .relative()
        .flex()
        .items_center()
        .h(GLASS_PILL_HEIGHT + (PAD + BORDER) * 2.)
        .p(PAD + BORDER)
        .rounded(radius)
        .shadow(vec![SHADOW_PANEL])
        .text_step(GLASS_PILL_TEXT)
        .text_color(theme(cx).text_secondary)
        .child(floating_glass(theme(cx).bg, radius))
        .child(frost_border(radius, cx))
        .when(busy, |pill| {
            pill.child(orbit(ElementId::Name(format!("{id}-orbit").into())))
        })
        .child(
            div()
                .relative()
                .h_full()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .rounded(radius)
                .child(div().flex().h_full().items_center().child(content)),
        )
}

pub fn glass_pill_button(id: impl Into<ElementId>, enabled: bool, cx: &App) -> Stateful<Div> {
    let theme = theme(cx);
    let hover = theme.fill_control;
    let text = theme.text;
    let ring = minicode_outline(theme);
    div()
        .id(id)
        .role(gpui::Role::Button)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(BUTTON_GAP)
        .h(GLASS_PILL_HEIGHT)
        .min_w(GLASS_PILL_HEIGHT)
        .px(BUTTON_PAD)
        .rounded(RADIUS_DESKTOP.pill)
        .when(enabled, |button| {
            button
                .reachable(ring)
                .cursor_pointer()
                .hover(move |button| button.bg(hover).text_color(text))
        })
}

#[cfg(test)]
mod tests {
    use gpui::size;

    use super::*;

    #[test]
    fn the_orbit_lights_only_reacts_conic_window_peaking_three_quarters_round() {
        assert_eq!(orbit_light(0.), 0.);
        assert_eq!(orbit_light(0.55), 0.);
        assert!((orbit_light(0.65) - 0.5).abs() < 1e-5);
        assert!((orbit_light(0.75) - 1.).abs() < 1e-5);
        assert!((orbit_light(0.825) - 0.5).abs() < 1e-5);
        assert_eq!(orbit_light(0.9), 0.);
        assert_eq!(orbit_light(0.95), 0.);
        assert!(
            (orbit_light(-0.25) - 1.).abs() < 1e-5,
            "a rotation past the start wraps"
        );
    }

    #[test]
    fn the_orbit_runs_clockwise_from_the_top_edge_around_the_whole_stadium() {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(30.)));
        let start = stadium_point(bounds, px(0.), 0.);
        assert_eq!(start, point(px(15.), px(0.)));
        let perimeter = 70. * 2. + TAU * 15.;
        let right = stadium_point(bounds, px(0.), (70. + PI * 15. / 2.) / perimeter);
        assert!(
            (f32::from(right.x) - 100.).abs() < 1e-3 && (f32::from(right.y) - 15.).abs() < 1e-3,
            "past the top edge and a quarter turn of the cap is the right end: {right:?}"
        );
        let bottom = stadium_point(bounds, px(0.), 0.5);
        assert!(
            (f32::from(bottom.y) - 30.).abs() < 1e-3,
            "half round is the bottom: {bottom:?}"
        );
        let center = bounds.center();
        assert!((clockwise_turn_from_top(center, point(px(50.), px(0.))) - 0.).abs() < 1e-5);
        assert!((clockwise_turn_from_top(center, point(px(100.), px(15.))) - 0.25).abs() < 1e-5);
    }
}
