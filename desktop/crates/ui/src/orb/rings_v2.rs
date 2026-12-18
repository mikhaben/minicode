use std::f64::consts::{PI, TAU};

use super::palette::{Inks, StatePalette};
use super::pen::{Dot, Prims, Stroke, clamp01, frac};
use super::{OrbFamily, OrbMotion, OrbState, OrbTier};

const LARGE_FROM: f64 = 24.;

fn ease(x: f64) -> f64 {
    let u = clamp01(x);
    u * u * (3. - 2. * u)
}

fn wave(x: f64) -> f64 {
    0.5 - 0.5 * (x * TAU).cos()
}

fn turn(p: [f64; 3], a: f64) -> [f64; 3] {
    let (s, c) = a.sin_cos();
    [p[0] * c - p[1] * s, p[0] * s + p[1] * c, p[2]]
}

fn tip(p: [f64; 3], a: f64) -> [f64; 3] {
    let (s, c) = a.sin_cos();
    [p[0], p[1] * c - p[2] * s, p[2] * c + p[1] * s]
}

fn polar(a: f64, r: f64) -> [f64; 3] {
    [r * a.cos(), r * a.sin(), 0.]
}

fn beat(t: f64, period: f64) -> f64 {
    0.5 - 0.5 * (TAU * t / period).cos()
}

pub fn handles(motion: OrbMotion) -> bool {
    matches!(
        motion,
        OrbMotion::TodoPending
            | OrbMotion::TodoWorking
            | OrbMotion::State(
                OrbState::Thinking
                    | OrbState::Writing
                    | OrbState::Reading
                    | OrbState::Exploring
                    | OrbState::Editing
                    | OrbState::BackgroundCommand
                    | OrbState::Web
                    | OrbState::Tool
                    | OrbState::Agents
                    | OrbState::Background
                    | OrbState::Updating
                    | OrbState::Attention
                    | OrbState::Question
                    | OrbState::Limit
                    | OrbState::Idle
            )
    )
}

fn tier_flags(tier: OrbTier, slot: f64) -> (bool, bool) {
    match tier {
        OrbTier::Large => (true, false),
        OrbTier::Small => (false, false),
        OrbTier::Flat => (false, true),
        OrbTier::Auto => (slot >= LARGE_FROM, false),
    }
}

struct RingsCanvas<'a> {
    out: &'a mut Prims,
    palette: StatePalette,
    half: f64,
    radius: f64,
    weight: f64,
    large: bool,
    flat: bool,
    depth: f64,
}

impl<'a> RingsCanvas<'a> {
    fn new(out: &'a mut Prims, palette: StatePalette, slot: f64, large: bool, flat: bool) -> Self {
        out.size = slot;
        out.strokes.clear();
        out.dots.clear();
        let weight = if large {
            1.82 * (slot / 34.)
        } else if flat {
            1.28 * (slot / 16.)
        } else {
            1.28 * (slot / 18.)
        };
        Self {
            out,
            palette,
            half: slot / 2.,
            radius: slot * 0.428,
            weight,
            large,
            flat,
            depth: if flat { 0. } else { 1. },
        }
    }

    fn trace(
        &mut self,
        fn_pt: impl Fn(f64) -> [f64; 3],
        ink: f64,
        alpha: f64,
        width: f64,
        segments: usize,
    ) {
        if alpha < 0.015 {
            return;
        }
        let n = if self.large {
            (segments / 2).max(12)
        } else if self.flat {
            (segments / 4).max(6)
        } else {
            (segments / 3).max(8)
        }
        .min(64);
        let mut pts = [[0.; 3]; 65];
        for (i, slot) in pts.iter_mut().take(n + 1).enumerate() {
            *slot = fn_pt(i as f64 / n as f64);
        }
        for i in 0..n {
            let p0 = pts[i];
            let p1 = pts[i + 1];
            let z = if self.flat { 0. } else { 0.5 * (p0[2] + p1[2]) };
            let shade = ink + z * 0.37;
            let strength = clamp01(if self.flat {
                alpha
            } else {
                alpha * (0.78 + 0.22 * z)
            });
            let color = self.palette.at(shade);
            let w = (self.weight * width * (1. + 0.21 * z)).max(0.55);
            let s0 = self.radius * (1. + 0.04 * p0[2] * self.depth);
            let s1 = self.radius * (1. + 0.04 * p1[2] * self.depth);
            self.out.strokes.push(Stroke {
                x1: self.half + p0[0] * s0,
                y1: self.half + p0[1] * s0,
                x2: self.half + p1[0] * s1,
                y2: self.half + p1[1] * s1,
                z,
                w,
                a: strength,
                ink: color,
            });
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "3D ring arc geometry and stroke styling"
    )]
    fn arc(
        &mut self,
        r: f64,
        from: f64,
        span: f64,
        tilt: f64,
        roll: f64,
        ink: f64,
        alpha: f64,
        w: f64,
        center: [f64; 3],
    ) {
        if span.abs() < 0.015 {
            return;
        }
        self.trace(
            |f| {
                let p = turn(tip(polar(from + f * span, r), tilt), roll);
                [p[0] + center[0], p[1] + center[1], p[2] + center[2]]
            },
            ink,
            alpha,
            w,
            48,
        );
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "3D ring geometry and stroke styling"
    )]
    fn loop_ring(
        &mut self,
        r: f64,
        tilt: f64,
        roll: f64,
        ink: f64,
        alpha: f64,
        w: f64,
        center: [f64; 3],
    ) {
        self.arc(r, 0., TAU, tilt, roll, ink, alpha, w, center);
    }

    fn finish(self) {}
}

struct CollectionRings<'a> {
    out: &'a mut Prims,
    palette: StatePalette,
    half: f64,
    r: f64,
    thickness: f64,
    large: bool,
    flat: bool,
    planar: bool,
    depth: f64,
    sy: f64,
    cy: f64,
    st: f64,
    ct: f64,
    band: f64,
}

impl<'a> CollectionRings<'a> {
    fn new(
        out: &'a mut Prims,
        palette: StatePalette,
        slot: f64,
        t: f64,
        (large, flat, planar, fast_yaw): (bool, bool, bool, bool),
    ) -> Self {
        out.size = slot;
        out.strokes.clear();
        out.dots.clear();
        let depth = if flat {
            0.
        } else if large {
            1.
        } else {
            0.75
        };
        let yaw = depth * if fast_yaw { 0.69 } else { 0.29 } * (t * 1.35).sin();
        let tilt = 0.31 * depth * (t * 1.1).cos();
        let (sy, cy) = yaw.sin_cos();
        let (st, ct) = tilt.sin_cos();
        let thickness = if large {
            1.82 * (slot / 34.)
        } else if flat {
            1.19 * (slot / 16.)
        } else {
            1.19 * (slot / 18.)
        };
        Self {
            out,
            palette,
            half: slot / 2.,
            r: slot * 0.427,
            thickness,
            large,
            flat,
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

    fn line(&mut self, pts: &[[f64; 3]], alpha: f64, weight: f64) {
        if pts.len() < 2 || alpha <= 0. {
            return;
        }
        if self.flat || self.planar {
            let color = self.depth_ink(0., alpha);
            let a = clamp01(alpha);
            let w = (self.thickness * weight).max(0.55);
            let mut prev = self.project(pts[0]);
            for &pt in &pts[1..] {
                let curr = self.project(pt);
                self.out.strokes.push(Stroke {
                    x1: self.half + prev[0] * self.r,
                    y1: self.half + prev[1] * self.r,
                    x2: self.half + curr[0] * self.r,
                    y2: self.half + curr[1] * self.r,
                    z: 0.,
                    w,
                    a,
                    ink: color,
                });
                prev = curr;
            }
            return;
        }
        let mut prev = self.project(pts[0]);
        for &pt in &pts[1..] {
            let curr = self.project(pt);
            let avg = (prev[2] + curr[2]) * 0.5;
            let a = clamp01(alpha * (1. + avg.min(0.) * 0.62));
            let w = (self.thickness * weight * (1. + avg * 0.23)).max(0.55);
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
    }

    fn curve(&mut self, sample: impl Fn(f64) -> [f64; 3], alpha: f64, weight: f64) {
        let steps = if self.large { 20 } else { 12 };
        let mut buf = [[0.; 3]; 21];
        for (i, slot) in buf.iter_mut().take(steps + 1).enumerate() {
            *slot = sample(i as f64 / steps as f64);
        }
        self.line(&buf[..=steps], alpha, weight);
    }

    fn arc(&mut self, radius: f64, start: f64, span: f64, alpha: f64, weight: f64) {
        self.curve(
            |f| {
                let u = start + span * f;
                [radius * u.cos(), radius * u.sin(), 0.]
            },
            alpha,
            weight,
        );
    }

    fn finish(self) {}
}

pub fn draw_motion(
    motion: OrbMotion,
    tier: OrbTier,
    slot: f64,
    (t, _age): (f64, f64),
    inks: &Inks,
    out: &mut Prims,
) -> bool {
    if !handles(motion) {
        return false;
    }
    let (large, flat) = tier_flags(tier, slot);
    let palette = inks.state_palette(motion, OrbFamily::Rings);

    let uses_collection = matches!(
        motion,
        OrbMotion::TodoPending
            | OrbMotion::State(OrbState::Reading | OrbState::Agents | OrbState::Updating)
    ) || (flat
        && matches!(
            motion,
            OrbMotion::State(
                OrbState::Tool | OrbState::Attention | OrbState::Question | OrbState::Limit
            )
        ));

    if uses_collection {
        let planar = matches!(
            motion,
            OrbMotion::TodoPending
                | OrbMotion::State(OrbState::Attention | OrbState::Question | OrbState::Limit)
        );
        let fast_yaw = motion == OrbMotion::State(OrbState::Tool);
        let mut cr = CollectionRings::new(out, palette, slot, t, (large, flat, planar, fast_yaw));
        match motion {
            OrbMotion::State(OrbState::Reading) => {
                cr.band = 0.24;
                for sign in [-1., 1.] {
                    cr.curve(
                        |f| [sign * f * 0.86, 0.58 - 0.19 * (f * 2.3).sin(), f * 0.3],
                        0.58,
                        0.95,
                    );
                    cr.line(
                        &[
                            [sign * 0.86, 0.44, 0.],
                            [sign * 0.86, -0.56, 0.],
                            [0., -0.34, 0.],
                        ],
                        0.4,
                        0.82,
                    );
                }
                cr.band = 0.66;
                for offset in [0., 0.5] {
                    let f = frac(t / 3.3 + offset);
                    let a = PI * f;
                    let z = a.sin();
                    let x = 0.85 * a.cos();
                    let y = -0.56 - 0.33 * z;
                    cr.line(
                        &[
                            [0., -0.34, 0.],
                            [x, y, z],
                            [x, 0.44 - 0.28 * z, z],
                            [0., 0.58, 0.],
                        ],
                        0.96 * z * z,
                        1.,
                    );
                }
            }
            OrbMotion::State(OrbState::Agents) => {
                let turn_a = t * 1.7;
                let bands = [0.55, 0.98, 0.07];
                for (i, &band) in bands.iter().enumerate() {
                    cr.band = band;
                    let a = turn_a + TAU * i as f64 / 3.;
                    cr.curve(
                        |f| {
                            let u = a + 0.72 * f - 0.72;
                            [0.79 * u.sin(), 0.65 * (2. * u).sin(), 0.7 * u.cos()]
                        },
                        0.65,
                        0.9,
                    );
                }
            }
            OrbMotion::TodoPending => {
                for i in 0..4 {
                    cr.arc(0.75, i as f64 * PI / 2. + 0.22, PI / 2. - 0.44, 0.44, 0.86);
                }
            }
            OrbMotion::State(OrbState::Updating) => {
                for i in 0..3 {
                    let f = frac(t / 1.94 + i as f64 / 3.);
                    let y = 1.38 * f - 0.89;
                    let w = 0.56 - 0.32 * f;
                    let a = (PI * f).sin();
                    cr.band = 0.1 + 0.85 * f;
                    cr.curve(
                        |q| {
                            [
                                w * (2. * q - 1.),
                                y + 0.21 * (q * PI).sin(),
                                (PI * q).sin() * 0.58,
                            ]
                        },
                        a,
                        0.9,
                    );
                }
                cr.band = 0.54;
                cr.curve(
                    |q| {
                        [
                            1.46 * q - 0.73,
                            0.48 + 0.32 * (q * PI).sin(),
                            (PI * q).sin() * 0.42,
                        ]
                    },
                    0.92,
                    1.03,
                );
            }
            OrbMotion::State(OrbState::Tool) => {
                let n = if large { 6 } else { 4 };
                let open = beat(t, 2.5);
                let turn_a = t * 1.7;
                for i in 0..n {
                    let a = TAU * i as f64 / n as f64 + 0.58 * open;
                    cr.band = 0.52 + 0.43 * (a - turn_a).cos();
                    cr.curve(
                        |f| {
                            let u = a + f * (0.66 + 0.59 * open);
                            let rad = 0.87 - f * (0.68 - open * 0.29);
                            [rad * u.cos(), rad * u.sin(), 0.69 * f - 0.38]
                        },
                        0.87,
                        1.08,
                    );
                }
            }
            OrbMotion::State(OrbState::Attention) => {
                let gap = 0.27 + 0.19 * beat(t, 2.44);
                for s in [-1., 1.] {
                    cr.curve(
                        |q| [s * (gap + 0.44 * (PI * q).sin()), 0.72 * (PI * q).cos(), 0.],
                        0.94,
                        1.14,
                    );
                }
            }
            OrbMotion::State(OrbState::Question) => {
                let f = frac(t / 3.2);
                let nod = (TAU * f).sin() * 0.065;
                let mut path = [[0.; 3]; 22];
                for (i, slot_pt) in path.iter_mut().take(21).enumerate() {
                    let u = PI + (i as f64 / 20.) * PI * 1.41;
                    *slot_pt = [0.48 * u.cos(), -0.35 + 0.42 * u.sin() + nod, 0.34 * u.sin()];
                }
                path[21] = [0., 0.25 + nod, 0.];
                cr.line(&path, 0.96, 1.06);
                let y = 0.72 - 0.23 * (PI * clamp01((f - 0.62) / 0.22)).sin();
                let ink = cr.depth_ink(0., 1.);
                let half = cr.half;
                let r = cr.r;
                let dot_r = (cr.thickness * 0.84).max(0.5);
                cr.out.dots.push(Dot {
                    x: half,
                    y: half + y * r,
                    z: 0.,
                    r: dot_r,
                    a: 1.,
                    ink,
                });
            }
            OrbMotion::State(OrbState::Limit) => {
                let f = frac(t / 3.5);
                for s in [-1., 1.] {
                    cr.curve(
                        |q| {
                            let u = 2. * q - 1.;
                            [s * (0.12 + 0.5 * u * u), 0.72 * u, 0.]
                        },
                        0.84,
                        1.,
                    );
                    cr.line(&[[-0.61, s * 0.72, 0.], [0.61, s * 0.72, 0.]], 0.78, 1.);
                }
                let y = 1.18 * ease(f) - 0.59;
                let w = 0.09 + 0.7 * y * y;
                cr.line(&[[-w, y, 0.], [w, y, 0.]], (PI * f).sin(), 1.);
            }
            _ => return false,
        }
        cr.finish();
        return true;
    }

    let mut rc = RingsCanvas::new(out, palette, slot, large, flat);
    let depth = rc.depth;
    let slow = (0.82 * t).sin();
    let breathe = wave(t / 4.6);

    match motion {
        OrbMotion::State(OrbState::Thinking) => {
            let time = t / 4.8;
            let axis = 0.46 * (time * PI).sin() + 0.13;
            for i in 0..3 {
                let f = frac(time + i as f64 / 3.);
                let tilt = depth
                    * (0.43 + 0.38 * (TAU * (f * 0.68 - time * 0.39) + 0.63).sin() + 0.16 * slow);
                let fade = ease(f / 0.29) * ease((1. - f) / 0.38);
                rc.loop_ring(
                    0.13 + 0.85 * f,
                    tilt,
                    axis + 0.39 * f,
                    0.94 - 0.76 * f,
                    fade,
                    0.85 + 0.21 * (PI * f).sin(),
                    [0.; 3],
                );
            }
        }
        OrbMotion::State(OrbState::Writing) => {
            let head = 1.69 * t - 0.24 * (1.69 * t).sin();
            let ribbon = |a: f64| {
                let p = [
                    0.89 * a.sin(),
                    0.46 * (2. * a).sin(),
                    0.69 * a.cos() * depth,
                ];
                turn(tip(p, depth * 0.38 * (t * 0.94).sin()), -0.34)
            };
            rc.trace(|f| ribbon(f * TAU), 0.29, 0.36, 0.88, 72);
            rc.trace(|f| ribbon(head - 3.59 + 3.59 * f), 0.6, 0.91, 1., 48);
            rc.trace(|f| ribbon(head - 0.8 + 0.8 * f), 0.94, 1., 1.15, 12);
        }
        OrbMotion::State(OrbState::Exploring) => {
            let a = t * 1.65;
            let tilt = depth * (0.82 + 0.27 * slow);
            for i in 0..3 {
                let fi = i as f64;
                let r = 0.94 - 0.3 * fi;
                rc.loop_ring(r, tilt, -0.45, 0.33, 0.32, 0.83, [0.; 3]);
                rc.arc(
                    r,
                    a + fi * 0.43,
                    1.47 - 0.26 * fi,
                    tilt,
                    -0.45,
                    0.91 - 0.21 * fi,
                    1.,
                    1.16,
                    [0.; 3],
                );
            }
            if !flat {
                rc.arc(0.94, 0., PI, tilt - 1.46, -0.45, 0.65, 0.85, 1., [0.; 3]);
            }
        }
        OrbMotion::State(OrbState::Editing) => {
            let f = wave(t / 2.8);
            let tilt = depth * (0.73 + 0.21 * slow);
            let a = 0.32 * slow - 0.69;
            for s in [-1., 1.] {
                let sweep = 0.48 + 4.71 * if s > 0. { f } else { 1. - f };
                let r = if s > 0. { 0.93 } else { 0.52 };
                rc.arc(
                    r,
                    -PI / 2.,
                    s * sweep,
                    tilt,
                    a,
                    if s > 0. { 0.57 } else { 0.12 },
                    1.,
                    1.14,
                    [0.; 3],
                );
                rc.arc(
                    r,
                    -PI / 2. + s * sweep,
                    -s * 0.49,
                    tilt,
                    a,
                    0.98,
                    1.,
                    1.23,
                    [0.; 3],
                );
            }
        }
        OrbMotion::State(OrbState::BackgroundCommand) => {
            if !flat {
                let a = -0.59 + 0.26 * (t * 0.68).sin();
                let tilt = 1.09 + 0.21 * (t * 1.16).sin();
                let r = if large { 0.43 } else { 0.42 };
                rc.loop_ring(r, 0.22, 0., 0.53, 0.97, 1.02, [0.; 3]);
                if large {
                    rc.loop_ring(r, 1.08 + 0.26 * slow, a + PI / 2., 0.26, 0.7, 0.76, [0.; 3]);
                }
                let n = if large { 8 } else { 6 };
                for i in 0..n {
                    let start = t * 0.78 + TAU * i as f64 / n as f64;
                    rc.arc(
                        0.99,
                        start,
                        TAU / n as f64 * 0.65,
                        tilt,
                        a,
                        0.71,
                        0.96,
                        1.09,
                        [0.; 3],
                    );
                }
                for i in 0..3 {
                    let start = -t * 0.93 + TAU * i as f64 / 3.;
                    rc.arc(
                        0.84,
                        start,
                        1.37,
                        1.23 + 0.14 * (t * 0.74).cos(),
                        a + 1.12 + 0.32 * slow,
                        0.21,
                        0.8,
                        0.79,
                        [0.; 3],
                    );
                }
            } else {
                for j in [0usize, 1] {
                    let n = if j == 0 { 6 } else { 4 };
                    let a = if j == 0 { t * 1.1 } else { -t * 1.8 };
                    for i in 0..n {
                        rc.arc(
                            if j == 1 { 0.46 } else { 0.86 },
                            a + TAU * i as f64 / n as f64,
                            if j == 1 { 0.82 } else { 0.58 },
                            0.,
                            0.22,
                            if j == 1 { 0.56 } else { 0.94 },
                            0.92,
                            if j == 1 { 0.96 } else { 1.12 },
                            [0.; 3],
                        );
                    }
                }
            }
        }
        OrbMotion::State(OrbState::Web) => {
            let knot = |u: f64| {
                turn(
                    tip(
                        [
                            (u.sin() + 2. * (2. * u).sin()) * 0.338,
                            (u.cos() - 2. * (2. * u).cos()) * 0.338,
                            depth * 0.47 * (3. * u).sin(),
                        ],
                        0.43 * depth * slow,
                    ),
                    -0.25 * t,
                )
            };
            rc.trace(|f| knot(TAU * f), 0.29, 0.84, 0.93, 96);
            rc.trace(|f| knot(1.66 * t + f * 1.53), 0.91, 1., 1.08, 32);
        }
        OrbMotion::State(OrbState::Tool) => {
            let n = if large { 6 } else { 4 };
            let phase = t / 2.68;
            let f = frac(phase);
            let open = wave(f);
            let sweep = 0.5 - 0.5 * (PI * phase).cos();
            let spin = 4.21 * sweep;
            let tilt = 0.11 + 0.92 * (phase * PI).sin() * open;
            let roll = 0.75 * (phase * PI * 0.5).cos() * open - 0.37;
            for i in 0..n {
                let a = TAU * i as f64 / n as f64 + spin;
                rc.trace(
                    |q| {
                        let u = a + q * (0.66 + 0.59 * open);
                        let r = 0.92 - q * (0.71 - 0.29 * open);
                        let p = [r * u.cos(), r * u.sin(), 0.32 * q - 0.14];
                        turn(tip(p, tilt), roll)
                    },
                    0.52 + 0.43 * (a - 0.74).cos(),
                    0.99,
                    if large { 1.33 } else { 1.16 },
                    18,
                );
            }
        }
        OrbMotion::State(OrbState::Background) => {
            let a = -0.52 + 0.29 * (0.79 * t).sin();
            let phase = wave(t / 5.8);
            if !flat {
                let r = 0.9;
                let tilt = 0.32 + 0.19 * slow;
                let shadow = 1.1 + 1.38 * phase;
                let axis = a - 0.18;
                let globe = |p: [f64; 3]| turn(tip(p, tilt), axis);
                rc.loop_ring(r, 0., axis, 0.27, 0.45, 0.87, [0.; 3]);
                for j in 0..if large { 3 } else { 2 } {
                    let ang = shadow - 0.56 - j as f64 * 0.55;
                    rc.trace(
                        |q| {
                            let v = PI * q;
                            globe([
                                r * v.sin() * ang.cos(),
                                r * v.cos(),
                                r * v.sin() * ang.sin(),
                            ])
                        },
                        0.36,
                        0.51 - j as f64 * 0.09,
                        0.79,
                        40,
                    );
                }
                rc.trace(
                    |q| {
                        let u = PI * q;
                        globe([-r * u.sin(), r * u.cos(), 0.])
                    },
                    0.55,
                    0.97,
                    1.08,
                    40,
                );
                rc.trace(
                    |q| {
                        let u = PI * q;
                        globe([
                            r * shadow.cos() * u.sin(),
                            r * u.cos(),
                            r * shadow.sin() * u.sin(),
                        ])
                    },
                    0.82,
                    1.,
                    1.06,
                    40,
                );
                rc.trace(
                    |q| globe(tip(polar(TAU * q, r), PI / 2.)),
                    0.36,
                    if large { 0.57 } else { 0.41 },
                    0.74,
                    40,
                );
            } else {
                let boundary = 0.16 + 1.23 * phase;
                let from = 1.13_f64;
                let half_y = 0.88 * from.sin();
                let edge = 0.88 * from.cos();
                rc.arc(
                    0.88,
                    from,
                    TAU - 2. * from,
                    0.,
                    a,
                    0.51,
                    0.96,
                    1.08,
                    [0.; 3],
                );
                rc.trace(
                    |f| {
                        let x = edge - boundary * (PI * f).sin();
                        let y = half_y * (PI * f).cos();
                        turn([x, y, 0.], a)
                    },
                    0.91,
                    0.97,
                    1.04,
                    40,
                );
                rc.arc(0.88, -from, 2. * from, 0., a, 0.28, 0.29, 0.9, [0.; 3]);
            }
        }
        OrbMotion::TodoWorking => {
            let tilt = depth * (0.52 + 0.19 * slow);
            for i in 0..3 {
                let a = 2. * PI * i as f64 / 3. - PI / 2.;
                let f = frac(t / 3.15 - i as f64 / 3.);
                let amount = ease(f * 3.1) * (1. - ease((f - 0.7) / 0.3));
                rc.arc(0.87, a, 1.77, tilt, 0., 0.27, 0.35, 0.9, [0.; 3]);
                rc.arc(
                    0.87,
                    a,
                    1.77 * amount,
                    tilt,
                    0.,
                    0.88 - 0.35 * amount,
                    1.,
                    1.18,
                    [0.; 3],
                );
            }
        }
        OrbMotion::State(OrbState::Attention) => {
            let n = if large { 3 } else { 2 };
            let open = wave(t / 3.18);
            let gap = 0.13 + 0.27 * open;
            let ang = 0.12 * (t * 0.94).sin();
            for s in [-1., 1.] {
                for i in 0..n {
                    let f = i as f64 / (n - 1) as f64;
                    let hinge = (0.98 - f * (0.78 - 0.08 * open)).clamp(-1., 1.).acos();
                    rc.trace(
                        |q| {
                            let a = PI * q;
                            let r = a.sin() * (0.81 - 0.31 * open);
                            let p = [
                                s * (gap + r * hinge.cos()),
                                0.78 * a.cos(),
                                r * hinge.sin() - 0.25,
                            ];
                            turn(tip(p, 0.2 + 0.14 * slow), ang)
                        },
                        0.36 + 0.39 * f,
                        1. - 0.13 * f,
                        1.08 - 0.19 * f,
                        40,
                    );
                }
            }
        }
        OrbMotion::State(OrbState::Question) => {
            let n = if large { 3 } else { 2 };
            let nod = (t * 1.46).sin();
            let yaw = 0.36 * (t * 1.04).sin();
            let (sy, cy) = yaw.sin_cos();
            for i in 0..n {
                let u = i as f64 / (n - 1) as f64;
                let offset = 2. * u - 1.;
                let r = 0.49 + 0.15 * offset;
                rc.trace(
                    |f| {
                        let a = PI + PI * 1.25 * (f / 0.72).min(1.);
                        let v = clamp01((f - 0.72) / 0.28);
                        let b = 1. - v;
                        let x0 = r * a.cos();
                        let y0 = -0.35 + r * 0.84 * a.sin() + 0.04 * nod;
                        let x1 = offset * 0.12;
                        let x = b * b * b * x0
                            + 3. * b * b * v * (x0 - 0.15)
                            + (3. * b + v) * v * v * x1;
                        let y = b * b * b * y0
                            + 3. * b * b * v * (y0 + 0.126)
                            + 3. * b * v * v * 0.12
                            + v * v * v * 0.31;
                        let z = offset * 0.14 + 0.15 * a.sin() * (1. - v);
                        [x * cy + z * sy, y, z * cy - x * sy]
                    },
                    0.32 + 0.44 * u,
                    1.,
                    if large { 0.85 } else { 0.93 },
                    64,
                );
            }
            rc.loop_ring(
                if large { 0.14 } else { 0.16 },
                0.44 + 0.26 * nod,
                0.17,
                0.82,
                1.,
                0.96,
                [0., 0.74 + 0.05 * nod, 0.2],
            );
        }
        OrbMotion::State(OrbState::Limit) => {
            let tilt = 0.34 + 0.085 * slow;
            let roll = 0.11 * (t * 0.73).sin();
            let xf = |x: f64, y: f64, z: f64| turn(tip([x, y, z], tilt), roll);
            for s in [-1., 1.] {
                let y = s * 0.71;
                rc.trace(
                    |f| xf(0.61 * (TAU * f).cos(), y, 0.61 * (TAU * f).sin()),
                    0.61,
                    1.,
                    1.04,
                    40,
                );
            }
            let n = if large { 6 } else { 4 };
            for i in 0..n {
                let a = 0.48 * t + i as f64 * TAU / n as f64;
                rc.trace(
                    |f| {
                        let y = 2. * f - 1.;
                        let r = 0.105 + 0.505 * y * y;
                        xf(r * a.cos(), 0.71 * y, r * a.sin())
                    },
                    0.5,
                    0.8,
                    0.79,
                    40,
                );
            }
            let f = frac(t / 2.63);
            let y = (2. * f - 1.) * 0.68;
            rc.trace(
                |q| {
                    let r = 0.15 + 0.38 * y * y;
                    xf(r * (TAU * q).cos(), y, r * (TAU * q).sin())
                },
                0.97,
                (PI * f).sin(),
                0.97,
                40,
            );
        }
        OrbMotion::State(OrbState::Idle) => {
            for s in [-1., 1.] {
                let ang = if s > 0. { 0. } else { PI } + 0.16 + 0.17 * slow;
                let tilt = if flat {
                    0.07
                } else {
                    0.71 + s * (0.39 + 0.1 * slow)
                };
                let roll = -0.45 * s + 0.13 * (t * 0.62).cos();
                let center = if flat {
                    polar(roll, -0.13 * s)
                } else {
                    [0.; 3]
                };
                rc.arc(
                    0.86 + 0.05 * breathe,
                    ang,
                    2.89,
                    tilt,
                    roll,
                    if s > 0. { 0.28 } else { 0.69 },
                    0.54 + 0.21 * breathe,
                    0.96,
                    center,
                );
            }
        }
        _ => return false,
    }

    rc.finish();
    true
}
