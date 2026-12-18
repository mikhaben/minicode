use std::cell::RefCell;
use std::collections::HashMap;

use gpui::Rgba;

use super::pen::{Ink, Pen, Prims};
use super::{OrbFamily, OrbState, SETTLED_AGE, nib, shape};

const RUNS: usize = 20;
const FIRST_T: f64 = 0.4;
const T_STEP: f64 = 0.53;
const NARROWEST_EXTENT: f64 = 0.2;
const EDGE_ROOM: f64 = 0.25;
const REACH_ROOM: f64 = 0.5;
const LEAST_REACH: f64 = 0.86;
const LIFT_STEPS: usize = 4;
const INVISIBLE: f64 = 1. / 255.;
const STROKE_LEVELS: f64 = 32.;

type FitKey = (OrbFamily, OrbState, u64, bool);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lift {
    pub scale: f64,
    pub shift: [f64; 2],
}

#[derive(Clone, Copy)]
struct Fit {
    radius: f64,
    lift: Lift,
}

thread_local! {
    static FITS: RefCell<HashMap<FitKey, Fit>> = RefCell::new(HashMap::new());
}

fn fitted(family: OrbFamily, state: OrbState, size: f64, row: bool) -> Fit {
    let key = (family, state, size.to_bits(), row);
    if let Some(fit) = FITS.with_borrow(|fits| fits.get(&key).copied()) {
        return fit;
    }
    let fit = fit(family, state, size, row);
    FITS.with_borrow_mut(|fits| fits.insert(key, fit));
    fit
}

pub fn fitted_radius(family: OrbFamily, state: OrbState, size: f64, row: bool) -> f64 {
    fitted(family, state, size, row).radius
}

pub fn fill_lift(family: OrbFamily, state: OrbState, size: f64, row: bool) -> Lift {
    fitted(family, state, size, row).lift
}

type Edges = [f64; 4];

fn take_edges(drawn: &Prims, edges: &mut Edges) {
    let mut take = |x: f64, y: f64, half: f64| {
        edges[0] = edges[0].min(x - half);
        edges[1] = edges[1].min(y - half);
        edges[2] = edges[2].max(x + half);
        edges[3] = edges[3].max(y + half);
    };
    for dot in drawn.dots.iter().filter(|dot| dot.a >= INVISIBLE) {
        take(dot.x, dot.y, dot.r);
    }
    for stroke in &drawn.strokes {
        if (stroke.a * STROKE_LEVELS).round() > 0. {
            take(stroke.x1, stroke.y1, stroke.w / 2.);
            take(stroke.x2, stroke.y2, stroke.w / 2.);
        }
    }
    for tri in &drawn.tris {
        if (tri.a * STROKE_LEVELS).round() > 0. {
            for pt in tri.p {
                take(pt[0], pt[1], 0.);
            }
        }
    }
}

fn fit(family: OrbFamily, state: OrbState, size: f64, row: bool) -> Fit {
    let Some(draw) = shape(family, state) else {
        return Fit {
            radius: size / 2.,
            lift: Lift {
                scale: 1.,
                shift: [0., 0.],
            },
        };
    };
    let nib = nib(family, state);
    let mut pen = Pen::new(nib, size);
    let run = |pen: &mut Pen, i: usize| {
        pen.reset(nib, size, row);
        draw(pen, FIRST_T + i as f64 * T_STEP, SETTLED_AGE);
    };
    let mut extent = NARROWEST_EXTENT;
    for i in 0..RUNS {
        run(&mut pen, i);
        extent = extent.max(pen.extent());
    }
    let c = size / 2.;
    let first = (c - REACH_ROOM) / extent;
    let edge = c - EDGE_ROOM;
    let full = Ink {
        ink: Rgba {
            r: 1.,
            g: 1.,
            b: 1.,
            a: 1.,
        },
        ground: Rgba::default(),
    };
    let mut out = Prims::default();
    let mut over = 0_f64;
    for i in 0..RUNS {
        run(&mut pen, i);
        pen.resolve_into(family, full, first, &mut out);
        for dot in &out.dots {
            over = over.max((dot.x - c).hypot(dot.y - c) + dot.r - edge);
        }
        for stroke in &out.strokes {
            let half = stroke.w / 2.;
            over = over
                .max((stroke.x1 - c).hypot(stroke.y1 - c) + half - edge)
                .max((stroke.x2 - c).hypot(stroke.y2 - c) + half - edge);
        }
    }
    let radial = first * (1. - over / c);
    let mut radius = radial;
    let mut edges_at = |pen: &mut Pen, radius: f64| {
        let mut edges = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for i in 0..RUNS {
            run(pen, i);
            pen.resolve_into(family, full, radius, &mut out);
            take_edges(&out, &mut edges);
        }
        edges
    };
    let span_of = |edges: &Edges| (edges[2] - edges[0]).max(edges[3] - edges[1]);
    for _ in 0..LIFT_STEPS {
        let span = span_of(&edges_at(&mut pen, radius));
        if span <= 0. || span >= LEAST_REACH * size {
            break;
        }
        let grow = (LEAST_REACH * size / span).min(2. * edge / span);
        if grow <= 1. {
            break;
        }
        radius *= grow;
    }
    let shift = if radius > radial {
        let edges = edges_at(&mut pen, radius);
        [
            c - (edges[0] + edges[2]) / 2.,
            c - (edges[1] + edges[3]) / 2.,
        ]
    } else {
        [0., 0.]
    };
    Fit {
        radius,
        lift: Lift {
            scale: radius / radial,
            shift,
        },
    }
}
