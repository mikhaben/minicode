mod dots;
mod lattice;
mod rings;

use std::f64::consts::{PI, TAU};
use std::sync::LazyLock;

use gpui::Rgba;

use super::palette::{Inks, StatePalette};
use super::pen::{Dot, Prims, Stroke, clamp01, frac};
use super::{OrbFamily, OrbMotion};

pub(super) const CHECK_RING: [[f64; 2]; 3] = [[-0.58, 0.02], [-0.17, -0.40], [0.62, 0.44]];
pub(super) const CHECK_DOTS_A: [f64; 2] = [-0.84, -0.04];
pub(super) const CHECK_DOTS_B: [f64; 2] = [-0.24, -0.64];
pub(super) const CHECK_DOTS_C: [f64; 2] = [0.88, 0.58];
pub(super) const CHECK_LAT: [[f64; 2]; 3] = [[-0.80, -0.04], [-0.22, -0.62], [0.84, 0.56]];

pub(super) const CROSS_RING_A: [[f64; 2]; 2] = [[-0.50, -0.50], [0.50, 0.50]];
pub(super) const CROSS_RING_B: [[f64; 2]; 2] = [[-0.50, 0.50], [0.50, -0.50]];
pub(super) const CROSS_DOTS_A: [[f64; 2]; 2] = [[-0.78, -0.78], [0.78, 0.78]];
pub(super) const CROSS_DOTS_B: [[f64; 2]; 2] = [[-0.78, 0.78], [0.78, -0.78]];
pub(super) const CROSS_LAT_A: [[f64; 2]; 2] = [[-0.73, -0.73], [0.73, 0.73]];
pub(super) const CROSS_LAT_B: [[f64; 2]; 2] = [[-0.73, 0.73], [0.73, -0.73]];

pub(super) const Q_DOTS: [[f64; 2]; 7] = [
    [-0.52, 0.44],
    [-0.28, 0.80],
    [0.14, 0.86],
    [0.50, 0.60],
    [0.50, 0.20],
    [0.20, -0.06],
    [0.0, -0.34],
];
pub(super) const Q_DOTS_PT: [f64; 2] = [0.0, -0.80];

pub(super) const Q_RINGS_PT: [f64; 2] = [0.0, -0.76];
pub(super) const Q_LAT: [[f64; 2]; 6] = [
    [-0.62, 0.38],
    [-0.30, 0.80],
    [0.32, 0.80],
    [0.65, 0.40],
    [0.0, -0.08],
    [0.0, -0.34],
];
pub(super) const Q_LAT_JOINTS: [usize; 5] = [0, 1, 2, 3, 5];
pub(super) const Q_LAT_PT: [f64; 2] = [0.0, -0.78];

pub(super) const DIA: [[f64; 2]; 4] = [[0., 0.84], [0.84, 0.], [0., -0.84], [-0.84, 0.]];

pub(super) static Q_RINGS: LazyLock<[[f64; 2]; 25]> = LazyLock::new(|| {
    let mut pts = [[0.; 2]; 25];
    let (cx, cy, rb) = (0.0_f64, 0.33_f64, 0.46_f64);
    let a_start = 175. * PI / 180.;
    let a_end = -25. * PI / 180.;
    for (i, slot) in pts.iter_mut().take(17).enumerate() {
        let a = a_start + (a_end - a_start) * (i as f64 / 16.);
        *slot = [cx + a.cos() * rb, cy + a.sin() * rb];
    }
    let p0 = pts[16];
    let p1 = [0.29, -0.10];
    let p2 = [0.0, -0.12];
    let p3 = [0.0, -0.34];
    for i in 1..=8 {
        let s = i as f64 / 8.;
        let m = 1. - s;
        pts[16 + i] = [
            m * m * m * p0[0] + 3. * m * m * s * p1[0] + 3. * m * s * s * p2[0] + s * s * s * p3[0],
            m * m * m * p0[1] + 3. * m * m * s * p1[1] + 3. * m * s * s * p2[1] + s * s * s * p3[1],
        ];
    }
    pts
});

pub(super) fn ease_cubic(x: f64) -> f64 {
    1. - (1. - clamp01(x)).powi(3)
}

pub(super) fn smooth(x: f64) -> f64 {
    let c = clamp01(x);
    c * c * (3. - 2. * c)
}

pub(super) fn fill_phase(cycles: f64) -> f64 {
    let f = frac(cycles);
    if f < 0.75 {
        smooth(f / 0.75)
    } else {
        smooth((1. - f) / 0.25)
    }
}

pub(super) fn seg_len(a: [f64; 2], b: [f64; 2]) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

pub(super) fn path_len(path: &[[f64; 2]]) -> f64 {
    path.windows(2).map(|w| seg_len(w[0], w[1])).sum()
}

pub(super) fn along(path: &[[f64; 2]], s: f64) -> [f64; 2] {
    let mut left = clamp01(s) * path_len(path);
    for w in path.windows(2) {
        let st = seg_len(w[0], w[1]);
        if left <= st {
            let k = if st > 0. { left / st } else { 0. };
            return [
                w[0][0] + (w[1][0] - w[0][0]) * k,
                w[0][1] + (w[1][1] - w[0][1]) * k,
            ];
        }
        left -= st;
    }
    path[path.len() - 1]
}

pub(super) fn shake(age: f64) -> f64 {
    0.07 * (age * 38.).sin() * (-age * 5.).exp()
}

pub(super) fn step_turn(t: f64, period: f64) -> f64 {
    t / period - 0.65 * (TAU * t / period).sin() / TAU
}

pub(super) fn chase_weight(d: f64, span: f64) -> f64 {
    (1. - smooth(d / span)).max(smooth((d - 0.9) * 10.))
}

pub(super) fn beacon(phase: f64, i: usize) -> f64 {
    (0.5 + 0.5 * ((phase - i as f64) * TAU / 6.).cos()).powi(9)
}

pub(super) fn gap_wave(t: f64) -> f64 {
    0.08 + 0.24 * (0.5 - 0.5 * (t * 2.3).cos())
}

#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub(super) r: f64,
    pub(super) c: f64,
    pub(super) u: f64,
}

impl Frame {
    pub(super) fn new(slot: f64, family: OrbFamily) -> Self {
        let reach = match family {
            OrbFamily::Rings => 1.14,
            OrbFamily::Lattice => 1.06,
            OrbFamily::Dots | OrbFamily::Matrix => 1.,
        };
        Self {
            r: (slot / 2.) * 0.82 * reach,
            c: slot / 2.,
            u: 0.92 * (slot / 20.).powf(0.58),
        }
    }

    pub(super) fn at(&self, p: [f64; 2]) -> [f64; 2] {
        [self.c + p[0] * self.r, self.c - p[1] * self.r]
    }

    pub(super) fn at_scaled(&self, p: [f64; 2], sc: f64, dx: f64) -> [f64; 2] {
        [
            self.c + (p[0] * sc + dx) * self.r,
            self.c - p[1] * sc * self.r,
        ]
    }
}

pub(super) fn dot(out: &mut Prims, p: [f64; 2], r: f64, ink: Rgba, a: f64) {
    let a = clamp01(a);
    if a <= 0. {
        return;
    }
    out.dots.push(Dot {
        x: p[0],
        y: p[1],
        z: 0.,
        r: r.max(0.45),
        a,
        ink,
    });
}

pub(super) fn stroke_seg(
    out: &mut Prims,
    a_pt: [f64; 2],
    b_pt: [f64; 2],
    ink: Rgba,
    a: f64,
    w: f64,
) {
    let a = clamp01(a);
    if a <= 0. {
        return;
    }
    out.strokes.push(Stroke {
        x1: a_pt[0],
        y1: a_pt[1],
        x2: b_pt[0],
        y2: b_pt[1],
        z: 0.,
        w,
        a,
        ink,
    });
}

pub(super) fn stroke_poly(out: &mut Prims, pts: &[[f64; 2]], ink: Rgba, a: f64, w: f64) {
    for pair in pts.windows(2) {
        stroke_seg(out, pair[0], pair[1], ink, a, w);
    }
}

pub(super) fn stroke_closed(out: &mut Prims, pts: &[[f64; 2]], ink: Rgba, a: f64, w: f64) {
    if pts.len() < 2 {
        return;
    }
    stroke_poly(out, pts, ink, a, w);
    stroke_seg(out, pts[pts.len() - 1], pts[0], ink, a, w);
}

pub(super) fn stroke_partial(
    out: &mut Prims,
    path: &[[f64; 2]],
    s: f64,
    transform: impl Fn([f64; 2]) -> [f64; 2],
    ink: Rgba,
    a: f64,
    w: f64,
) {
    let total = path_len(path) * clamp01(s);
    if total <= 0. || path.len() < 2 {
        return;
    }
    let mut gone = 0.;
    let mut prev = transform(path[0]);
    for pair in path.windows(2) {
        let st = seg_len(pair[0], pair[1]);
        if gone + st >= total {
            let k = if st > 0. { (total - gone) / st } else { 0. };
            let end = [
                pair[0][0] + (pair[1][0] - pair[0][0]) * k,
                pair[0][1] + (pair[1][1] - pair[0][1]) * k,
            ];
            stroke_seg(out, prev, transform(end), ink, a, w);
            return;
        }
        let next = transform(pair[1]);
        stroke_seg(out, prev, next, ink, a, w);
        prev = next;
        gone += st;
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "2D elliptical arc geometry and stroke styling"
)]
pub(super) fn stroke_arc(
    out: &mut Prims,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    a0: f64,
    a1: f64,
    ink: Rgba,
    a: f64,
    w: f64,
) {
    let span = (a1 - a0).abs();
    if span <= 1e-6 || rx <= 0. || ry <= 0. {
        return;
    }
    let steps = ((span * 3.5).ceil() as usize).clamp(4, 22);
    let mut prev = [cx + a0.cos() * rx, cy + a0.sin() * ry];
    for i in 1..=steps {
        let ang = a0 + (a1 - a0) * (i as f64 / steps as f64);
        let curr = [cx + ang.cos() * rx, cy + ang.sin() * ry];
        stroke_seg(out, prev, curr, ink, a, w);
        prev = curr;
    }
}

pub(super) fn stroke_circle(out: &mut Prims, cx: f64, cy: f64, r: f64, ink: Rgba, a: f64, w: f64) {
    stroke_arc(out, cx, cy, r, r, 0., TAU, ink, a, w);
}

pub(crate) fn draw_dot_ending(
    success: bool,
    slot: f64,
    age: f64,
    palette: StatePalette,
    out: &mut Prims,
) {
    dots::draw_ending(success, slot, age, palette, out);
}

pub fn draw(
    family: OrbFamily,
    motion: OrbMotion,
    slot: f64,
    times: (f64, f64),
    inks: &Inks,
    out: &mut Prims,
) {
    out.size = slot;
    out.strokes.clear();
    out.dots.clear();
    let palette = inks.state_palette(motion, family);
    match family {
        OrbFamily::Dots => dots::draw(motion, slot, times, palette, out),
        OrbFamily::Rings => rings::draw(motion, slot, times, palette, out),
        OrbFamily::Lattice => lattice::draw(motion, slot, times, palette, out),
        OrbFamily::Matrix => {
            super::matrix::draw_motion(motion, super::OrbTier::Flat, slot, times, inks, out)
        }
    }
}
