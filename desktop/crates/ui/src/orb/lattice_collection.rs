use std::f64::consts::{PI, TAU};

use super::palette::StatePalette;
use super::pen::{Dot, Prims, Stroke, clamp01, frac};
use super::{OrbMotion, OrbState};

fn ease(x: f64) -> f64 {
    let u = clamp01(x);
    u * u * (3. - 2. * u)
}

fn beat(t: f64, period: f64, offset: f64) -> f64 {
    0.5 - 0.5 * (TAU * (t / period - offset)).cos()
}

fn mix(p: [f64; 3], q: [f64; 3], t: f64) -> [f64; 3] {
    [
        p[0] + (q[0] - p[0]) * t,
        p[1] + (q[1] - p[1]) * t,
        p[2] + (q[2] - p[2]) * t,
    ]
}

fn polar(a: f64, r: f64, z: f64) -> [f64; 3] {
    [r * a.cos(), r * a.sin(), z]
}

struct CollectionLattice<'a> {
    out: &'a mut Prims,
    palette: StatePalette,
    half: f64,
    r: f64,
    thickness: f64,
    bead_base: f64,
    large: bool,
    planar: bool,
    depth: f64,
    sy: f64,
    cy: f64,
    st: f64,
    ct: f64,
    band: f64,
}

impl<'a> CollectionLattice<'a> {
    fn new(
        out: &'a mut Prims,
        palette: StatePalette,
        slot: f64,
        t: f64,
        (large, flat, planar, no_camera): (bool, bool, bool, bool),
    ) -> Self {
        out.size = slot;
        out.strokes.clear();
        out.dots.clear();
        out.tris.clear();
        let depth = if flat {
            0.
        } else if large {
            1.
        } else {
            0.75
        };
        let camera = if no_camera { 0. } else { depth };
        let yaw = camera * 0.29 * (t * 1.35).sin();
        let tilt = 0.31 * camera * (t * 1.1).cos();
        let (sy, cy) = yaw.sin_cos();
        let (st, ct) = tilt.sin_cos();
        let (thickness, bead_base) = if large {
            (1.82 * (slot / 34.), 1.58 * (slot / 34.))
        } else if flat {
            (1.19 * (slot / 16.), 0.96 * (slot / 16.))
        } else {
            (1.19 * (slot / 18.), 0.96 * (slot / 18.))
        };
        Self {
            out,
            palette,
            half: slot / 2.,
            r: slot * 0.427,
            thickness,
            bead_base,
            large,
            planar,
            depth,
            sy,
            cy,
            st,
            ct,
            band: 0.55,
        }
    }

    fn project(&self, p: [f64; 3]) -> [f64; 3] {
        if self.depth == 0. || self.planar {
            return [p[0], p[1], 0.];
        }
        let x = p[0] * self.cy + p[2] * self.sy;
        let z = p[2] * self.cy - p[0] * self.sy;
        let y = p[1] * self.ct - z * self.st;
        let d = (z * self.ct + p[1] * self.st) * self.depth;
        let k = (1. + 0.09 * d).min(0.94 / 0.1_f64.max(x.abs()).max(y.abs()));
        [x * k, y * k, d]
    }

    fn depth_ink(&self, z: f64, a: f64) -> gpui::Rgba {
        self.palette.at(self.band + z * 0.52 - (1. - a) * 0.46)
    }

    fn bead(&mut self, p: [f64; 3], a: f64, scale_r: f64, hot: bool) {
        if a <= 0.005 {
            return;
        }
        let q = self.project(p);
        let z = q[2];
        let s = if hot { scale_r * 0.83 } else { scale_r };
        let color = if hot {
            self.palette.shine
        } else {
            self.depth_ink(z, a)
        };
        let light = clamp01(if hot {
            a * 1.2
        } else {
            a * (1. + z.min(0.) * 0.58)
        });
        self.out.dots.push(Dot {
            x: self.half + q[0] * self.r,
            y: self.half + q[1] * self.r,
            z,
            r: (self.bead_base * s * (1. + 0.24 * z)).max(0.45),
            a: light,
            ink: color,
        });
    }

    fn line(&mut self, pts: &[[f64; 3]], alpha: f64, weight: f64) {
        if pts.len() < 2 || alpha <= 0. {
            return;
        }
        let mut prev = self.project(pts[0]);
        for &pt in &pts[1..] {
            let curr = self.project(pt);
            let avg = (prev[2] + curr[2]) * 0.5;
            let a = clamp01(alpha * (1. + avg.min(0.) * 0.62));
            let w = (self.thickness * weight * 0.79 * (1. + avg * 0.23)).max(0.55);
            self.out.strokes.push(Stroke {
                x1: self.half + prev[0] * self.r,
                y1: self.half + prev[1] * self.r,
                x2: self.half + curr[0] * self.r,
                y2: self.half + curr[1] * self.r,
                z: avg,
                w,
                a,
                ink: self.depth_ink(avg, alpha),
            });
            prev = curr;
        }
        for &pt in pts {
            self.bead(pt, alpha, weight, false);
        }
    }

    fn curve(&mut self, sample: impl Fn(f64) -> [f64; 3], alpha: f64, weight: f64, corners: usize) {
        let steps = corners.clamp(1, 16);
        let mut buf = [[0.; 3]; 17];
        for (i, slot) in buf.iter_mut().take(steps + 1).enumerate() {
            *slot = sample(i as f64 / steps as f64);
        }
        self.line(&buf[..=steps], alpha, weight);
    }

    fn arc(&mut self, radius: f64, start: f64, span: f64, alpha: f64, weight: f64) {
        let corners = ((span.abs() / TAU) * if self.large { 6. } else { 4. })
            .round()
            .max(1.) as usize;
        self.curve(
            |f| {
                let u = start + span * f;
                [radius * u.cos(), radius * u.sin(), 0.]
            },
            alpha,
            weight,
            corners,
        );
    }

    fn trace(&mut self, pts: &[[f64; 3]], f: f64, alpha: f64) {
        if pts.len() < 2 || alpha <= 0. {
            return;
        }
        let mut parts = [0.; 8];
        let segs = (pts.len() - 1).min(8);
        let mut total = 0.;
        for i in 0..segs {
            let d = (pts[i + 1][0] - pts[i][0]).hypot(pts[i + 1][1] - pts[i][1]);
            parts[i] = d;
            total += d;
        }
        let mut left = clamp01(f) * total;
        let mut path = [[0.; 3]; 9];
        path[0] = pts[0];
        let mut len = 1usize;
        for i in 0..segs {
            let s = if parts[i] > 1e-9 {
                (left / parts[i]).min(1.)
            } else {
                1.
            };
            path[len] = mix(pts[i], pts[i + 1], s);
            len += 1;
            left -= parts[i];
            if left <= 0. {
                break;
            }
        }
        self.line(&path[..len], alpha, 1.18);
        if f < 1. {
            self.bead(
                path[len - 1],
                alpha * ease(f * 9.) * ease((1. - f) * 9.),
                1.32,
                true,
            );
        }
    }
}

pub(super) fn draw(
    motion: OrbMotion,
    slot: f64,
    t: f64,
    large: bool,
    flat: bool,
    palette: StatePalette,
    out: &mut Prims,
) -> bool {
    let planar = matches!(
        motion,
        OrbMotion::TodoPending | OrbMotion::State(OrbState::Attention | OrbState::Limit)
    );
    let no_camera = motion == OrbMotion::State(OrbState::Tool);
    let mut cl = CollectionLattice::new(out, palette, slot, t, (large, flat, planar, no_camera));
    let turn_a = t * 1.7;
    match motion {
        OrbMotion::State(OrbState::Reading) => {
            cl.band = 0.24;
            for sign in [-1., 1.] {
                cl.curve(
                    |f| [sign * f * 0.86, 0.58 - 0.19 * (f * 2.3).sin(), f * 0.3],
                    0.58,
                    0.95,
                    2,
                );
                cl.line(
                    &[
                        [sign * 0.86, 0.44, 0.],
                        [sign * 0.86, -0.56, 0.],
                        [0., -0.34, 0.],
                    ],
                    0.4,
                    0.82,
                );
            }
            cl.band = 0.66;
            for offset in [0., 0.5] {
                let f = frac(t / 3.3 + offset);
                let a = PI * f;
                let z = a.sin();
                let x = 0.85 * a.cos();
                let y = -0.56 - 0.33 * z;
                cl.line(
                    &[
                        [0., -0.34, 0.],
                        [x, y, z],
                        [x, 0.44 - 0.28 * z, z],
                        [0., 0.58, 0.],
                    ],
                    0.96 * z * z,
                    1.,
                );
                cl.bead([x, y, z], z, 1.26, true);
            }
        }
        OrbMotion::State(OrbState::Running) => {
            let columns = if large { 7 } else { 5 };
            for i in 0..columns {
                let x = (i as f64 / (columns - 1) as f64 - 0.5) * 1.64;
                let b = beat(t, 1.05, i as f64 * 0.23);
                let h = 0.12 + (0.75 - 0.45 * x.abs()) * b * 0.95;
                let z = (x * 2. + turn_a).cos() * 0.48;
                cl.band = 0.23 + 0.72 * b;
                cl.line(&[[x, h, z], [x, -h, z]], 0.55 + h * 0.56, 0.88);
                cl.bead([x, -h, z], b.powi(4), 1.17, true);
            }
        }
        OrbMotion::State(OrbState::Tool) => {
            let n = if large { 6 } else { 4 };
            if !flat {
                let phase = t / 2.68;
                let open = 0.5 - 0.5 * (TAU * phase).cos();
                let spin_a = 4.21 * (0.5 - 0.5 * (PI * phase).cos());
                let tilt = 0.11 + 0.92 * (phase * PI).sin() * open;
                let roll_a = 0.75 * (phase * PI * 0.5).cos() * open - 0.37;
                let (st, ct) = tilt.sin_cos();
                let (sr, cr) = roll_a.sin_cos();
                let xf = |p: [f64; 3]| {
                    let v = p[1] * ct - p[2] * st;
                    [
                        p[0] * cr - v * sr,
                        p[0] * sr + v * cr,
                        p[1] * st + p[2] * ct,
                    ]
                };
                for i in 0..n {
                    let a = TAU * i as f64 / n as f64 + spin_a;
                    let u = a + 0.66 + 0.59 * open;
                    let r = 0.24 + 0.29 * open;
                    cl.band = 0.52 + 0.43 * (a - 0.74).cos();
                    let outer = xf(polar(a, 0.93, -0.14));
                    let inner = xf(polar(u, r, 0.18));
                    cl.line(&[outer, inner], 0.94, 1.08);
                    if large {
                        cl.line(&[outer, xf(polar(u - TAU / n as f64, r, 0.18))], 0.46, 0.8);
                    }
                }
                cl.bead(xf([0., 0., 0.21]), 1. - open * 0.46, 1.29, true);
            } else {
                let open = beat(t, 2.5, 0.);
                for i in 0..n {
                    let a = TAU * i as f64 / n as f64 + 0.58 * open;
                    let arm = |f: f64| {
                        polar(
                            a + f * (0.66 + 0.59 * open),
                            0.87 - f * (0.68 - open * 0.29),
                            0.69 * f - 0.38,
                        )
                    };
                    cl.band = 0.52 + 0.43 * (a - turn_a).cos();
                    cl.curve(arm, 0.87, 1.08, 1);
                    let start = arm(0.);
                    cl.bead(start, 0.87, 1., false);
                    cl.bead(
                        start,
                        open * beat(t, 2.5, i as f64 / n as f64).powi(6),
                        1.18,
                        true,
                    );
                }
                cl.bead([0.; 3], 1. - open * 0.53, 1.35 - open * 0.43, true);
            }
        }
        OrbMotion::State(OrbState::Agents) => {
            let bands = [0.55, 0.98, 0.07];
            for (i, &band) in bands.iter().enumerate() {
                cl.band = band;
                let a = turn_a + TAU * i as f64 / 3.;
                let sample = |u: f64| {
                    [
                        0.79 * (a + u).sin(),
                        0.65 * (2. * (a + u)).sin(),
                        0.7 * (a + u).cos(),
                    ]
                };
                cl.curve(|f| sample(0.72 * f - 0.72), 0.65, 0.9, 2);
                let head = sample(0.);
                cl.bead(head, 1., 1.36, false);
                cl.bead(head, beat(t, 2.7, i as f64 / 3.).powi(3), 1.42, true);
            }
        }
        OrbMotion::State(OrbState::Compacting) => {
            let f = frac(t / 2.45);
            let close = ease(f / 0.62) - ease((f - 0.74) / 0.26);
            for i in -1..=1 {
                let fi = i as f64;
                let y = fi * 0.54 * (1. - close);
                let w = 0.76 - 0.28 * close;
                let shape = |q: f64| {
                    [
                        w * (TAU * q).cos(),
                        y + (0.18 + 0.15 * close) * (TAU * q).sin(),
                        0.58 * (TAU * q).sin(),
                    ]
                };
                cl.band = 0.56 + 0.39 * fi;
                cl.curve(shape, 0.56 + 0.36 * close, 1., 4);
                if i != 0 {
                    cl.bead(
                        shape(if i < 0 { 0.25 } else { 0.75 }),
                        0.88 * (1. - close),
                        1.12,
                        true,
                    );
                }
            }
            cl.bead([0.; 3], close.powi(5), 1.4, true);
        }
        OrbMotion::TodoPending => {
            for i in 0..4 {
                cl.arc(0.75, i as f64 * PI / 2. + 0.22, PI / 2. - 0.44, 0.44, 0.86);
            }
            cl.bead([0.; 3], 0.52, 0.89, false);
        }
        OrbMotion::TodoWorking => {
            let f = frac(t / 2.24);
            let fade = ease(f * 12.) * (1. - ease((f - 0.78) / 0.22));
            let pts = [
                [-0.74, 0.12, 0.],
                [-0.38, 0.55, 0.],
                [0.12, -0.05, 0.],
                [0.74, -0.68, 0.],
            ];
            cl.line(&pts, 0.2, 0.85);
            for i in 0..3 {
                let u = ease((f - i as f64 * 0.24) / 0.21);
                if u > 0. {
                    cl.trace(&pts[i..=i + 1], u, fade * ease(u * 7.));
                }
                cl.bead(pts[i], 0.54 * fade, 0.96, false);
            }
            let count = if large { 6 } else { 4 };
            let amount = clamp01(f / 0.8);
            let mut ring = [[0.; 3]; 7];
            for (i, slot_pt) in ring.iter_mut().take(count + 1).enumerate() {
                *slot_pt = polar(TAU * i as f64 / count as f64 - PI / 2., 0.9, 0.);
            }
            cl.trace(&ring[..=count], amount, 0.49 * fade);
        }
        OrbMotion::State(OrbState::Updating) => {
            for i in 0..3 {
                let f = frac(t / 1.94 + i as f64 / 3.);
                let y = 1.38 * f - 0.89;
                let w = 0.56 - 0.32 * f;
                let a = (PI * f).sin();
                cl.band = 0.1 + 0.85 * f;
                cl.curve(
                    |q| {
                        [
                            w * (2. * q - 1.),
                            y + 0.21 * (q * PI).sin(),
                            (PI * q).sin() * 0.58,
                        ]
                    },
                    a,
                    0.9,
                    2,
                );
                cl.bead([0., y + 0.21, 0.58], a * a, 1.29, true);
                let spark = (PI * clamp01(f * 1.7)).sin().powi(5);
                for s in [-1., 1.] {
                    let glint = 0.5 + 0.5 * s * (TAU * t / 1.94).cos();
                    cl.bead([s * w, y, 0.], spark * (0.29 + 0.56 * glint), 1.06, true);
                }
            }
            cl.band = 0.54;
            cl.curve(
                |q| {
                    [
                        1.46 * q - 0.73,
                        0.48 + 0.32 * (q * PI).sin(),
                        (PI * q).sin() * 0.42,
                    ]
                },
                0.92,
                1.03,
                2,
            );
            cl.bead([0., 0.8, 0.42], 0.54 + 0.46 * beat(t, 0.65, 0.), 1.34, true);
        }
        OrbMotion::State(OrbState::Attention) => {
            let gap = 0.27 + 0.19 * beat(t, 2.44, 0.);
            for s in [-1., 1.] {
                let x = s * gap;
                cl.line(
                    &[
                        [x, -0.74, 0.],
                        [s * 0.74, -0.54, -0.25],
                        [s * 0.74, 0.54, -0.25],
                        [x, 0.74, 0.],
                    ],
                    0.85,
                    1.,
                );
                cl.bead([x, 0., 0.32], 0.96, 1.14, true);
            }
        }
        OrbMotion::State(OrbState::Limit) => {
            let f = frac(t / 3.5);
            for side in [-1., 1.] {
                cl.line(
                    &[
                        [0., 0., 0.35],
                        [side * 0.57, -0.73 * side, -0.21],
                        [-side * 0.57, -0.73 * side, -0.21],
                        [0., 0., 0.35],
                    ],
                    0.72,
                    0.85,
                );
            }
            cl.bead([0., 1.08 * ease(f) - 0.54, 0.], (PI * f).sin(), 1.2, true);
        }
        _ => return false,
    }
    true
}
