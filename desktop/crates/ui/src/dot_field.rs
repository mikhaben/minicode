use std::f32::consts::PI;
use std::time::Duration;

use gpui::{
    App, Bounds, ElementId, Hsla, IntoElement, Pixels, RenderOnce, Styled, Window, canvas, fill,
    point, px, size,
};
use minicode_theme::Theme;

use crate::motion::{self, Pose, Rate, looping};
use crate::theme::theme;

const ROWS: usize = 3;
const COLUMNS: usize = 58;
const HEIGHT: f32 = 16.;
const DOT: f32 = 0.34;
const DIM: f32 = 0.16;
const LIT: f32 = 0.92;
const SPENT: f32 = 0.42;
const SWEPT: Duration = Duration::from_millis(910);
pub const BLOCKS_MAX: usize = COLUMNS.div_ceil(2);

#[derive(Clone, Debug, PartialEq)]
pub enum Fill {
    Blocks {
        done: usize,
        total: usize,
        refused: Vec<usize>,
        stepped: bool,
    },
    Tide(f32),
    Wave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Running,
    Done,
    Partial,
    Failed,
}

#[derive(IntoElement)]
pub struct DotField {
    id: ElementId,
    fill: Fill,
    outcome: Outcome,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Dot {
    ink: Ink,
    alpha: f32,
    grow: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ink {
    Text,
    Done,
    Needs,
    Failed,
}

impl Dot {
    fn text(alpha: f32) -> Self {
        Self {
            ink: Ink::Text,
            alpha,
            grow: 1.,
        }
    }

    fn solid(ink: Ink) -> Self {
        Self {
            ink,
            alpha: 1.,
            grow: 1.,
        }
    }
}

fn scatter(column: usize, row: usize) -> f32 {
    let x = ((column * 31 + row * 7) as f32 * 127.1 + 311.7).sin() * 43_758.547;
    x - x.floor()
}

fn period(fill: &Fill) -> Duration {
    Duration::from_millis(match fill {
        Fill::Blocks { stepped: false, .. } => 1_820,
        Fill::Blocks { stepped: true, .. } => 980,
        Fill::Tide(_) => 1_500,
        Fill::Wave => 2_360,
    })
}

fn block_width(total: usize) -> usize {
    ((COLUMNS + 1).saturating_sub(total) / total.max(1)).max(1)
}

impl Fill {
    fn columns(&self) -> usize {
        match self {
            Fill::Blocks { total, .. } => total * block_width(*total) + total.saturating_sub(1),
            Fill::Tide(_) | Fill::Wave => COLUMNS,
        }
    }

    fn dot(&self, outcome: Outcome, pose: Pose, column: usize, row: usize) -> Option<Dot> {
        let spread = scatter(column, row);
        let running = outcome == Outcome::Running;
        let moving = match pose {
            Pose::Moving(phase) => Some(phase),
            Pose::Still(_) => None,
        };
        let dot = match self {
            Fill::Blocks {
                done,
                total,
                refused,
                stepped,
            } => {
                let width = block_width(*total);
                let (block, inside) = (column / (width + 1), column % (width + 1));
                if inside == width {
                    return None;
                }
                if refused.contains(&block) {
                    return Some(Dot::solid(Ink::Needs));
                }
                match block.cmp(done) {
                    std::cmp::Ordering::Less => lit(outcome),
                    std::cmp::Ordering::Equal if outcome == Outcome::Failed => {
                        Dot::solid(Ink::Failed)
                    }
                    std::cmp::Ordering::Equal if running && *stepped => {
                        Dot::text(moving.map_or(0.45, |phase| {
                            let swell = (phase * PI - inside as f32 * 0.5 + spread * 1.4).sin();
                            DIM + 0.7 * swell * swell
                        }))
                    }
                    std::cmp::Ordering::Equal if running => {
                        let filled = moving.unwrap_or(0.5);
                        let landing = moving.is_some() && (spread - filled).abs() < 0.12;
                        Dot {
                            grow: if landing { 1.25 } else { 1. },
                            ..Dot::text(if landing || spread < filled { LIT } else { DIM })
                        }
                    }
                    _ => Dot::text(DIM),
                }
            }
            Fill::Tide(share) => {
                let edge = share.clamp(0., 1.) * COLUMNS as f32;
                let ahead = column as f32 - edge;
                if outcome == Outcome::Failed && ahead.abs() < 1.2 {
                    Dot::solid(Ink::Failed)
                } else if ahead <= -1. || (ahead < 0. && spread < edge.fract()) {
                    lit(outcome)
                } else {
                    let falling = moving
                        .filter(|_| running && ahead < 7.)
                        .is_some_and(|phase| {
                            let speed = if spread < 0.5 { 1. } else { 2. };
                            (phase * speed + spread * 9.).fract() < 0.17 * (1. - ahead / 7.)
                        });
                    Dot::text(if falling { 0.75 } else { DIM })
                }
            }
            Fill::Wave => match outcome {
                Outcome::Running => Dot::text(moving.map_or(0.4, |phase| {
                    let head = phase * 1.43 * COLUMNS as f32 - 8.;
                    let away = (column as f32 + (spread - 0.5) * 5. - head) / 5.;
                    DIM + 0.78 * (-away * away).exp()
                })),
                Outcome::Failed => Dot {
                    alpha: 0.6,
                    ..Dot::solid(Ink::Failed)
                },
                Outcome::Done | Outcome::Partial => lit(outcome),
            },
        };
        Some(dot)
    }
}

fn lit(outcome: Outcome) -> Dot {
    match outcome {
        Outcome::Done => Dot::solid(Ink::Done),
        Outcome::Failed => Dot::text(SPENT),
        Outcome::Running | Outcome::Partial => Dot::text(LIT),
    }
}

impl DotField {
    pub fn new(id: impl Into<ElementId>, fill: Fill, outcome: Outcome) -> Self {
        Self {
            id: id.into(),
            fill,
            outcome,
        }
    }
}

fn swept(dot: Dot, age: f32, across: f32, spread: f32) -> Dot {
    let reached = (age * 2.2 - across * 0.8 - spread * 0.2).clamp(0., 1.);
    if dot.ink != Ink::Done || reached == 1. {
        dot
    } else if reached == 0. {
        Dot::text(LIT)
    } else {
        Dot {
            grow: 1. + 0.3 * (reached * PI).sin(),
            ..dot
        }
    }
}

fn paint(
    field: &Fill,
    outcome: Outcome,
    pose: Pose,
    age: f32,
    look: &Theme,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let columns = field.columns().max(1);
    let across = f32::from(bounds.size.width) / columns as f32;
    let down = f32::from(bounds.size.height) / ROWS as f32;
    for column in 0..columns {
        for row in 0..ROWS {
            let Some(dot) = field.dot(outcome, pose, column, row) else {
                continue;
            };
            let dot = swept(
                dot,
                age,
                column as f32 / columns as f32,
                scatter(column, row),
            );
            let color: Hsla = match dot.ink {
                Ink::Text => look.text,
                Ink::Done => look.done,
                Ink::Needs => look.needs,
                Ink::Failed => look.failed,
            };
            let radius = across.min(down) * DOT * dot.grow;
            let center = bounds.origin
                + point(
                    px(across * (column as f32 + 0.5)),
                    px(down * (row as f32 + 0.5)),
                );
            window.paint_quad(
                fill(
                    Bounds::centered_at(center, size(px(radius * 2.), px(radius * 2.))),
                    color.opacity(dot.alpha),
                )
                .corner_radii(px(radius)),
            );
        }
    }
}

impl RenderOnce for DotField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = *theme(cx);
        let (field, outcome) = (self.fill, self.outcome);
        let period = period(&field);
        let now = cx.background_executor().now();
        let ended = window.use_keyed_state((self.id.clone(), "ended"), cx, |_, _| None);
        let sweeping = outcome == Outcome::Done && motion::still(cx).is_none();
        if sweeping && ended.read(cx).is_none() {
            ended.update(cx, |ended, _| *ended = Some(now));
        }
        let ended = ended.read(cx).filter(|_| sweeping);
        let draw = move |pose: Pose| {
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let age = ended.map_or(SWEPT, |ended| {
                        cx.background_executor()
                            .now()
                            .saturating_duration_since(ended)
                    });
                    paint(
                        &field,
                        outcome,
                        pose,
                        age.as_secs_f32(),
                        &look,
                        bounds,
                        window,
                    );
                },
            )
            .w_full()
            .h(px(HEIGHT))
        };
        let moving = outcome == Outcome::Running
            || ended.is_some_and(|ended| now.saturating_duration_since(ended) < SWEPT);
        match moving {
            true => looping(self.id, period, Rate::Smooth, draw).into_any_element(),
            false => draw(Pose::Moving(0.)).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::Still;

    const STILL: Pose = Pose::Still(Still::Reduced);

    fn blocks(done: usize, total: usize, refused: Vec<usize>) -> Fill {
        Fill::Blocks {
            done,
            total,
            refused,
            stepped: false,
        }
    }

    #[test]
    fn every_block_of_a_count_has_its_own_dots_up_to_the_most_that_fit() {
        for total in 1..=BLOCKS_MAX {
            let field = blocks(0, total, vec![total - 1]);
            assert!(field.columns() <= COLUMNS, "{total} blocks overflow");
            let marked = (0..field.columns())
                .filter_map(|column| field.dot(Outcome::Partial, STILL, column, 0))
                .filter(|dot| dot.ink == Ink::Needs)
                .count();
            assert_eq!(marked, block_width(total), "the last of {total} blocks");
        }
    }

    #[test]
    fn the_field_tells_done_refused_and_failed_apart() {
        let width = block_width(4) + 1;
        let field = blocks(2, 4, vec![1]);
        let ink = |outcome, block: usize| {
            let dot = field.dot(outcome, STILL, block * width, 0).expect("a dot");
            (dot.ink, dot.alpha)
        };
        assert_eq!(ink(Outcome::Running, 0), (Ink::Text, LIT));
        assert_eq!(ink(Outcome::Running, 1), (Ink::Needs, 1.));
        assert_eq!(ink(Outcome::Running, 3), (Ink::Text, DIM));
        assert_eq!(ink(Outcome::Failed, 0), (Ink::Text, SPENT));
        assert_eq!(ink(Outcome::Failed, 2), (Ink::Failed, 1.));
        assert_eq!(ink(Outcome::Done, 0), (Ink::Done, 1.));
    }
}
