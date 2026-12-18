use std::time::Duration;

use gpui::{
    App, Bounds, ElementId, Hsla, IntoElement, Pixels, RenderOnce, Rgba, Window, canvas, div, fill,
    point, prelude::*, px,
};
use minicode_app_client::rules::appearance::{MASCOT_GRID, Mascot, Paint};
use minicode_theme::{PROJECT_COLORS, Rgb};

use crate::motion::{Pose, Rate, looping};

const FILLED: u8 = b'#';

pub fn paint_color(paint: &Paint) -> Hsla {
    match paint {
        Paint::Palette(index) => PROJECT_COLORS[*index],
        Paint::Custom(hex) => {
            let channels = Rgb::hex(hex.packed());
            Rgba {
                r: f32::from(channels.r) / 255.,
                g: f32::from(channels.g) / 255.,
                b: f32::from(channels.b) / 255.,
                a: 1.,
            }
            .into()
        }
    }
}

#[derive(IntoElement)]
pub struct MascotGlyph {
    mascot: &'static Mascot,
    size: Pixels,
    color: Hsla,
    active: Option<ElementId>,
}

impl MascotGlyph {
    pub fn new(mascot: &'static Mascot, size: Pixels, color: Hsla) -> Self {
        Self {
            mascot,
            size,
            color,
            active: None,
        }
    }

    pub fn active(mut self, id: impl Into<ElementId>) -> Self {
        self.active = Some(id.into());
        self
    }
}

pub const MASCOT_BEAT: Duration = Duration::from_millis(460);
const MASCOT_HOP: f32 = 1.;

pub fn mascot_beat(phase: f32) -> (bool, Pixels) {
    if phase < 0.5 {
        (false, px(0.))
    } else {
        (true, px(-MASCOT_HOP))
    }
}

impl RenderOnce for MascotGlyph {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let MascotGlyph {
            mascot,
            size: side,
            color,
            active,
        } = self;
        let Some(id) = active else {
            return frame(mascot.rest, side, color).into_any_element();
        };
        div()
            .size(side)
            .flex_none()
            .child(looping(id, MASCOT_BEAT, Rate::Low, move |pose| {
                let (talking, lift) = match pose {
                    Pose::Moving(phase) => mascot_beat(phase),
                    Pose::Still(_) => (false, px(0.)),
                };
                let rows = if talking { mascot.talk } else { mascot.rest };
                div().relative().top(lift).child(frame(rows, side, color))
            }))
            .into_any_element()
    }
}

fn frame(rows: [&'static str; MASCOT_GRID], side: Pixels, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let column =
                |index| crate::grid::line(bounds.left(), bounds.size.width, index, MASCOT_GRID);
            let line =
                |index| crate::grid::line(bounds.top(), bounds.size.height, index, MASCOT_GRID);
            for (y, row) in rows.iter().enumerate() {
                for (start, end) in filled_runs(row) {
                    window.paint_quad(fill(
                        Bounds::from_corners(
                            point(column(start), line(y)),
                            point(column(end), line(y + 1)),
                        ),
                        color,
                    ));
                }
            }
        },
    )
    .size(side)
    .flex_none()
}

fn filled_runs(row: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let cells = row.as_bytes();
    (0..cells.len())
        .filter(move |&x| cells[x] == FILLED && (x == 0 || cells[x - 1] != FILLED))
        .map(move |start| {
            let end = (start..cells.len())
                .find(|&x| cells[x] != FILLED)
                .unwrap_or(cells.len());
            (start, end)
        })
}

#[cfg(test)]
mod tests {
    use minicode_app_client::rules::appearance::PROJECT_COLOR_COUNT;

    use super::*;

    #[test]
    fn a_working_mascot_talks_and_hops_on_the_second_half_of_its_beat_like_reacts() {
        assert_eq!(mascot_beat(0.), (false, px(0.)));
        assert_eq!(mascot_beat(0.49), (false, px(0.)));
        assert_eq!(mascot_beat(0.5), (true, px(-1.)));
        assert_eq!(mascot_beat(0.99), (true, px(-1.)));
    }

    #[test]
    fn every_palette_index_the_rules_pick_has_a_theme_colour() {
        assert_eq!(PROJECT_COLORS.len(), PROJECT_COLOR_COUNT);
    }
}
