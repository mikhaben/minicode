use std::f64::consts::{PI, TAU};

use super::palette::{Inks, StatePalette, mix_rgb};
use super::pen::{Dot, ICOSA, OCTA, Prims, Stroke, Tri, Turn, clamp01, frac};
use super::{OrbFamily, OrbMotion, OrbState, OrbTier};

const LARGE_FROM: f64 = 24.;

fn ease(x: f64) -> f64 {
    let u = clamp01(x);
    u * u * (3. - 2. * u)
}

fn wave(x: f64) -> f64 {
    0.5 - 0.5 * (x * TAU).cos()
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(p: [f64; 3], s: f64) -> [f64; 3] {
    [p[0] * s, p[1] * s, p[2] * s]
}

fn mix(p: [f64; 3], q: [f64; 3], t: f64) -> [f64; 3] {
    [
        p[0] + (q[0] - p[0]) * t,
        p[1] + (q[1] - p[1]) * t,
        p[2] + (q[2] - p[2]) * t,
    ]
}

fn spin(p: [f64; 3], a: f64) -> [f64; 3] {
    let (s, c) = a.sin_cos();
    [p[0] * c + p[2] * s, p[1], p[2] * c - p[0] * s]
}

fn tip(p: [f64; 3], a: f64) -> [f64; 3] {
    let (s, c) = a.sin_cos();
    [p[0], p[1] * c - p[2] * s, p[2] * c + p[1] * s]
}

fn roll(p: [f64; 3], a: f64) -> [f64; 3] {
    let (s, c) = a.sin_cos();
    [p[0] * c - p[1] * s, p[0] * s + p[1] * c, p[2]]
}

fn poly<const N: usize>(r: f64, a: f64, c: [f64; 3]) -> [[f64; 3]; N] {
    std::array::from_fn(|i| {
        let ang = a + i as f64 * TAU / N as f64;
        add(c, [r * ang.cos(), r * ang.sin(), 0.])
    })
}

fn diamond() -> [[f64; 3]; 4] {
    poly(0.93, -PI / 2., [0.; 3])
}

fn tier_flags(tier: OrbTier, slot: f64) -> (bool, bool) {
    match tier {
        OrbTier::Large => (true, false),
        OrbTier::Small => (false, false),
        OrbTier::Flat => (false, true),
        OrbTier::Auto => (slot >= LARGE_FROM, false),
    }
}

pub fn handles(motion: OrbMotion, flat: bool) -> bool {
    if !flat && motion == OrbMotion::State(OrbState::Thinking) {
        return true;
    }
    if flat && motion == OrbMotion::State(OrbState::Limit) {
        return true;
    }
    matches!(
        motion,
        OrbMotion::TodoPending
            | OrbMotion::TodoWorking
            | OrbMotion::State(
                OrbState::Writing
                    | OrbState::Reading
                    | OrbState::Exploring
                    | OrbState::Editing
                    | OrbState::Running
                    | OrbState::BackgroundCommand
                    | OrbState::Web
                    | OrbState::Tool
                    | OrbState::Agents
                    | OrbState::Background
                    | OrbState::Compacting
                    | OrbState::Updating
                    | OrbState::Updated
                    | OrbState::UpdateFailed
                    | OrbState::Attention
            )
    )
}

struct LatticeCanvas<'a> {
    out: &'a mut Prims,
    palette: StatePalette,
    half: f64,
    r: f64,
    stroke: f64,
    pin_r: f64,
    flat: bool,
}

impl<'a> LatticeCanvas<'a> {
    fn new(out: &'a mut Prims, palette: StatePalette, slot: f64, large: bool, flat: bool) -> Self {
        out.size = slot;
        out.strokes.clear();
        out.dots.clear();
        out.tris.clear();
        let (stroke, pin_r) = if large {
            (1.39 * (slot / 34.), 1.76 * (slot / 34.))
        } else if flat {
            (1.04 * (slot / 16.), 0.98 * (slot / 16.))
        } else {
            (1.04 * (slot / 18.), 0.98 * (slot / 18.))
        };
        Self {
            out,
            palette,
            half: slot / 2.,
            r: slot * 0.428,
            stroke,
            pin_r,
            flat,
        }
    }

    fn project(&self, p: [f64; 3]) -> [f64; 3] {
        let s = self.r * (1. + 0.07 * p[2]);
        [self.half + p[0] * s, self.half + p[1] * s, p[2]]
    }

    fn color(&self, ink: f64, z: f64) -> gpui::Rgba {
        if ink > 1. {
            let hot = clamp01((ink - 1.) * 10.);
            mix_rgb(self.palette.at(1. + 0.26 * z), self.palette.shine, hot)
        } else {
            self.palette.at(ink + 0.26 * z)
        }
    }

    fn alpha(&self, a: f64, z: f64) -> f64 {
        clamp01(a * if self.flat { 1. } else { 0.79 + 0.21 * z })
    }

    fn pin(&mut self, p: [f64; 3], ink: f64, a: f64, w: f64) {
        if a <= 0.015 {
            return;
        }
        let q = self.project(p);
        let z = q[2];
        self.out.dots.push(Dot {
            x: q[0],
            y: q[1],
            z: z + 0.12,
            r: (self.pin_r * w * (1. + 0.2 * z)).max(0.45),
            a: self.alpha(a, z),
            ink: self.color(ink, z),
        });
    }

    fn edge(&mut self, p: [f64; 3], q: [f64; 3], ink: f64, a: f64, w: f64) {
        if a <= 0.015 {
            return;
        }
        let p0 = self.project(p);
        let p1 = self.project(q);
        let z = 0.5 * (p0[2] + p1[2]);
        self.out.strokes.push(Stroke {
            x1: p0[0],
            y1: p0[1],
            x2: p1[0],
            y2: p1[1],
            z,
            w: (self.stroke * w * (1. + 0.2 * z)).max(0.55),
            a: self.alpha(a, z),
            ink: self.color(ink, z),
        });
    }

    fn pane(&mut self, p: [f64; 3], q: [f64; 3], u: [f64; 3], ink: f64, a: f64) {
        if a <= 0.015 {
            return;
        }
        let p0 = self.project(p);
        let p1 = self.project(q);
        let p2 = self.project(u);
        let z = (p0[2] + p1[2] + p2[2]) / 3.;
        self.out.tris.push(Tri {
            p: [[p0[0], p0[1]], [p1[0], p1[1]], [p2[0], p2[1]]],
            z: z - 0.09,
            a: self.alpha(a, z),
            ink: self.color(ink, z),
        });
    }

    fn quad_face(&mut self, pts: [[f64; 3]; 4], ink: f64, a: f64) {
        if a <= 0.015 {
            return;
        }
        let q = pts.map(|p| self.project(p));
        let z = (q[0][2] + q[1][2] + q[2][2] + q[3][2]) * 0.25;
        let color = self.color(ink, z);
        let alpha = self.alpha(a, z);
        self.out.tris.push(Tri {
            p: [[q[0][0], q[0][1]], [q[1][0], q[1][1]], [q[2][0], q[2][1]]],
            z: z - 0.09,
            a: alpha,
            ink: color,
        });
        self.out.tris.push(Tri {
            p: [[q[0][0], q[0][1]], [q[2][0], q[2][1]], [q[3][0], q[3][1]]],
            z: z - 0.09,
            a: alpha,
            ink: color,
        });
    }

    fn star_face(&mut self, center: [f64; 3], rays: &[[f64; 3]; 8], ink: f64, a: f64) {
        if a <= 0.015 {
            return;
        }
        let c = self.project(center);
        let mut q = [[0.; 3]; 8];
        let mut z_sum = 0.;
        for i in 0..8 {
            q[i] = self.project(rays[i]);
            z_sum += q[i][2];
        }
        let z = z_sum / 8.;
        let color = self.color(ink, z);
        let alpha = self.alpha(a, z);
        for i in 0..8 {
            let j = (i + 1) % 8;
            self.out.tris.push(Tri {
                p: [[c[0], c[1]], [q[i][0], q[i][1]], [q[j][0], q[j][1]]],
                z: z - 0.09,
                a: alpha,
                ink: color,
            });
        }
    }

    fn path(&mut self, v: &[[f64; 3]], ink: f64, a: f64, close: bool, pins: bool, w: f64) {
        let len = v.len();
        for i in 0..len {
            if close || i + 1 < len {
                self.edge(v[i], v[(i + 1) % len], ink, a, w);
            }
            if pins {
                self.pin(v[i], ink, a, w);
            }
        }
    }

    fn run_spark(&mut self, v: &[[f64; 3]], f: f64, ink: f64, a: f64) {
        let len = v.len();
        let u = frac(f) * len as f64;
        let i = (u.floor() as usize) % len;
        let seg = u - i as f64;
        let p = v[i];
        let q = v[(i + 1) % len];
        let lead = mix(p, q, seg);
        self.edge(p, lead, ink, a * ease(seg * 10.), 1.3);
        self.edge(v[(i + len - 1) % len], p, ink, a * (1. - seg), 1.3);
        self.pin(lead, 1.1, a, 1.16);
    }

    fn crystal(&mut self, r: f64, yaw: f64, tilt: f64, twist: f64, alpha: f64) {
        let xf = |p: [f64; 3]| scale(roll(tip(spin(p, yaw), tilt), twist), r);
        let top = xf([0., -1., 0.]);
        let low = xf([0., 1., 0.]);
        let v: [[f64; 3]; 4] = poly::<4>(0.87, 0., [0.; 3]).map(|p| xf([p[0], 0., p[1]]));
        self.path(&v, 0.57, alpha, true, true, 1.);
        for i in 0..4 {
            let p = v[i];
            let q = v[(i + 1) % 4];
            let lit = wave(i as f64 / 4. - yaw / TAU);
            self.edge(top, p, 0.72, alpha * 0.9, 1.);
            self.edge(low, p, 0.29, alpha * 0.84, 1.);
            self.pane(top, p, q, 0.75, alpha * (0.05 + 0.32 * lit));
            self.pane(low, p, q, 0.2, alpha * (0.06 + 0.14 * (1. - lit)));
        }
        self.pin(top, 0.94, alpha, 1.);
        self.pin(low, 0.5, alpha, 1.);
    }

    fn glyph(&mut self, v: &[[f64; 3]], progress: f64, ink: f64, alpha: f64, width: f64) {
        let segs = v.len() - 1;
        for i in 0..segs {
            let f = clamp01(progress * segs as f64 - i as f64);
            if f <= 0. {
                continue;
            }
            let enter = ease(f * 10.);
            let p = v[i];
            let end = mix(p, v[i + 1], f);
            self.edge(p, end, ink, alpha * enter, width);
            if i == 0 {
                self.pin(p, ink, alpha * enter, width);
            }
            let tip_ink = ink + (1.1 - ink) * (1. - ease((f - 0.85) / 0.15));
            self.pin(end, tip_ink, alpha * enter, width);
        }
    }
}

fn draw_panels(lc: &mut LatticeCanvas<'_>, kind: OrbState, t: f64, flat: bool) {
    let sway = (t * 0.87).sin();
    let offset = if kind == OrbState::Editing {
        0.28 * (t * 2.35).sin()
    } else {
        0.
    };
    for i in 0..3 {
        let f = frac(t / 3.08 - i as f64 * 0.24);
        let y = (i as f64 - 1.) * 0.55 - 0.06;
        let w = if i == 1 { 0.88 } else { 0.7 };
        let dx = if i == 1 { offset } else { -offset * 0.54 };
        let alpha = if kind == OrbState::Editing {
            0.82
        } else {
            0.37
        };
        let ink = 0.21 + 0.33 * i as f64;
        if flat {
            let v = [[-w + dx, y, 0.], [dx, y + 0.15, 0.], [w + dx, y, 0.]];
            lc.path(&v, ink, alpha, false, true, 1.);
            match kind {
                OrbState::Writing => {
                    lc.glyph(&v, ease(f / 0.53), 0.87, 1. - ease((f - 0.58) / 0.42), 1.09);
                }
                OrbState::BackgroundCommand => {
                    let route = [v[0], v[1], v[2], v[1]];
                    lc.run_spark(&route, t / 2.97 + i as f64 / 3., 0.88, 0.9);
                }
                OrbState::Editing if i == 1 => {
                    let route = [v[0], v[1], v[2], v[1]];
                    lc.run_spark(&route, t / 1.72, 0.92, 1.);
                }
                _ => {}
            }
        } else {
            let v: [[f64; 3]; 4] = poly::<4>(w, 0.44 + 0.27 * sway, [0.; 3])
                .map(|p| [p[0] + dx, y + p[1] * 0.32, p[1]]);
            lc.path(&v, ink, alpha, true, true, 1.);
            match kind {
                OrbState::Writing => {
                    let q = [v[0], v[1], v[2], v[3], v[0]];
                    lc.glyph(&q, ease(f / 0.53), 0.87, 1. - ease((f - 0.58) / 0.42), 1.09);
                }
                OrbState::BackgroundCommand => {
                    lc.run_spark(&v, t / 2.97 + i as f64 / 3., 0.88, 0.9);
                }
                OrbState::Editing if i == 1 => {
                    lc.run_spark(&v, t / 1.72, 0.92, 1.);
                }
                _ => {}
            }
        }
    }
}

fn draw_constellation(lc: &mut LatticeCanvas<'_>, t: f64, large: bool, flat: bool) {
    let clock = t * 0.92;
    let sky_large: [[f64; 3]; 8] = [
        [-0.88, 0.11, 0.04],
        [-0.53, -0.56, 0.39],
        [-0.06, -0.13, 0.57],
        [0.33, -0.79, -0.13],
        [0.84, -0.19, 0.24],
        [0.58, 0.57, -0.29],
        [-0.21, 0.83, 0.11],
        [-0.56, 0.37, -0.51],
    ];
    let sky_small: [[f64; 3]; 6] = [
        [-0.83, 0.09, 0.08],
        [-0.41, -0.68, 0.18],
        [0., -0.12, 0.26],
        [0.74, -0.51, -0.12],
        [0.56, 0.56, 0.2],
        [-0.39, 0.77, -0.24],
    ];
    let n = if large { 8 } else { 6 };
    let globe = !flat;
    let mut stars = [[0.; 3]; 8];
    for i in 0..n {
        let p = if large { sky_large[i] } else { sky_small[i] };
        stars[i] = if flat {
            p
        } else {
            let back = if large {
                matches!(i, 0 | 3 | 5 | 7)
            } else {
                matches!(i, 1 | 4 | 5)
            };
            let h = if back { -1. } else { 1. } * (0.94 - p[0] * p[0] - p[1] * p[1]).max(0.).sqrt();
            roll(
                tip(
                    spin([p[0], p[1], h], 0.52 * t),
                    0.38 + 0.21 * (t * 0.7).sin(),
                ),
                0.14 * clock.sin(),
            )
        };
    }
    let links_large: &[(usize, usize)] = &[
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 4),
        (2, 4),
        (4, 5),
        (2, 5),
        (5, 6),
        (6, 7),
        (7, 2),
        (7, 0),
        (0, 3),
        (1, 7),
        (2, 6),
    ];
    let links_small: &[(usize, usize)] = &[
        (0, 1),
        (1, 2),
        (2, 3),
        (2, 4),
        (4, 5),
        (5, 0),
        (0, 2),
        (3, 4),
        (1, 5),
    ];
    let link_count = if large {
        if globe { 14 } else { 11 }
    } else if globe {
        9
    } else {
        6
    };
    let links = if large {
        &links_large[..link_count]
    } else {
        &links_small[..link_count]
    };
    for &(a, b) in links {
        let z = (stars[a][2] + stars[b][2]) * 0.5;
        let alpha = if flat { 0.61 } else { 0.62 + 0.33 * z };
        lc.edge(
            stars[a],
            stars[b],
            if globe { 0.5 } else { 0.42 },
            alpha,
            if large { 0.74 } else { 0.88 },
        );
    }
    let mut power = [0.; 8];
    for (i, slot_p) in power.iter_mut().take(n).enumerate() {
        *slot_p = 0.12 * wave(t / 3. + i as f64 * 0.39);
    }
    let routes_large: [[usize; 3]; 4] = [[2, 1, 0], [2, 3, 4], [2, 5, 6], [2, 7, 0]];
    let routes_small: [[usize; 3]; 3] = [[2, 1, 0], [2, 4, 5], [2, 3, 2]];
    let phase = t / 2.36;
    let route = if large {
        routes_large[(phase.floor() as usize) % 4]
    } else {
        routes_small[(phase.floor() as usize) % 3]
    };
    let f = frac(phase);
    for (i, j, progress) in [
        (route[0], route[1], f * 2.35),
        (route[1], route[2], f * 2.35 - 0.9),
    ] {
        let q = clamp01(progress);
        power[i] = power[i].max((1. - ease(q)) * ease(progress * 5. + 0.4));
        power[j] = power[j].max(ease(q * 1.3) * (1. - ease((progress - 0.94) / 0.42)));
        if q > 0. && q < 1. {
            let pt = mix(stars[i], stars[j], ease(q));
            lc.edge(stars[i], pt, 0.91, (PI * q).sin(), 1.08);
            if large {
                lc.pin(pt, 0.94, (PI * q).sin(), 0.61);
            }
        }
    }
    for i in 0..n {
        let p = stars[i];
        let light = power[i];
        let main = i == 2;
        let reach = if globe { 0.96 + 0.2 * p[2] } else { 1. };
        let brightness = if globe { 0.86 + 0.14 * p[2] } else { 1. };
        let r = reach
            * if main {
                0.235 + 0.038 * (t * 2.7).sin()
            } else {
                0.14 + 0.068 * light
            };
        if main || (large && matches!(i, 0 | 5)) || (globe && !large && i == 4) {
            let base = poly::<8>(r, -PI / 2., [0.; 3]);
            let rays: [[f64; 3]; 8] =
                std::array::from_fn(|j| add(p, scale(base[j], if j % 2 == 1 { 0.33 } else { 1. })));
            lc.star_face(
                p,
                &rays,
                if main { 1.1 } else { 0.72 + 0.28 * light },
                brightness,
            );
        } else {
            lc.pin(
                p,
                0.42 + 0.57 * light,
                brightness * (0.89 + 0.11 * light),
                reach * (0.88 + 0.24 * light),
            );
        }
    }
}

pub fn draw_motion(
    motion: OrbMotion,
    tier: OrbTier,
    slot: f64,
    (t, age): (f64, f64),
    inks: &Inks,
    out: &mut Prims,
) -> bool {
    let (large, flat) = tier_flags(tier, slot);
    if !handles(motion, flat) {
        return false;
    }
    let palette = inks.state_palette(motion, OrbFamily::Lattice);

    let uses_collection = matches!(
        motion,
        OrbMotion::TodoPending
            | OrbMotion::TodoWorking
            | OrbMotion::State(
                OrbState::Reading
                    | OrbState::Running
                    | OrbState::Tool
                    | OrbState::Agents
                    | OrbState::Compacting
                    | OrbState::Updating
            )
    ) || (flat
        && matches!(
            motion,
            OrbMotion::State(OrbState::Attention | OrbState::Limit)
        ));

    if uses_collection {
        return super::lattice_collection::draw(motion, slot, t, large, flat, palette, out);
    }

    let mut lc = LatticeCanvas::new(out, palette, slot, large, flat);
    let clock = t * 0.92;
    let sway = (t * 0.87).sin();
    let depth = if flat { 0. } else { 1. };

    match motion {
        OrbMotion::State(OrbState::Thinking) => {
            let solid = if large { &*ICOSA } else { &*OCTA };
            let (yaw, pitch, cam) = (Turn::new(t * 0.7), Turn::new(t * 0.45), Turn::new(0.2));
            let pulse = frac(t / 2.32);
            let crest = wave(pulse + 0.54).powi(5);
            let mut frame = [[0.; 3]; 12];
            let mut inner = [[0.; 3]; 12];
            let n = solid.v.len();
            for i in 0..n {
                let p = cam.x(pitch.x(yaw.y(solid.v[i])));
                let v = [p[0], -p[1], p[2]];
                frame[i] = scale(v, 0.93 + 0.04 * crest);
                inner[i] = scale(frame[i], 0.16 + 0.84 * pulse);
            }
            for &(i, j) in &solid.e {
                lc.edge(
                    frame[i],
                    frame[j],
                    0.35 + 0.32 * crest,
                    0.52 + 0.26 * crest,
                    0.84,
                );
            }
            for p in frame.iter().take(n) {
                lc.pin(*p, 0.57 + 0.28 * crest, 0.94, 0.96);
            }
            let fade = ease(pulse / 0.33) * ease((1. - pulse) / 0.22);
            for &(i, j) in &solid.e {
                let z = (inner[i][2] + inner[j][2]) * 0.5;
                lc.edge(inner[i], inner[j], 0.83, fade * ease(0.61 + 1.6 * z), 0.82);
            }
            for p in inner.iter().take(n) {
                lc.pin(*p, 0.95, fade * ease(0.64 + p[2]), 0.79);
            }
        }
        OrbMotion::State(
            kind @ (OrbState::Writing | OrbState::Editing | OrbState::BackgroundCommand),
        ) => {
            draw_panels(&mut lc, kind, t, flat);
        }
        OrbMotion::State(OrbState::Exploring) => {
            if !flat {
                let tilt = 0.73 + 0.18 * (t * 0.93).sin();
                let yaw = -0.44 + 0.27 * (t * 0.68).sin();
                let xf = |p: [f64; 3]| roll(tip(p, tilt), yaw);
                let low = xf([0., 0., -0.62]);
                if large {
                    let v = poly::<8>(0.96, -PI / 2., [0.; 3]).map(xf);
                    lc.path(&v, 0.42, 0.87, true, true, 0.91);
                    for i in 0..8 {
                        if i % 2 == 1 {
                            lc.edge(v[i], low, 0.31, 0.45, 0.8);
                            lc.pane(v[i], v[(i + 1) % 8], low, 0.31, 0.16);
                        }
                    }
                } else {
                    let v = poly::<6>(0.96, -PI / 2., [0.; 3]).map(xf);
                    lc.path(&v, 0.42, 0.87, true, true, 0.91);
                    for i in [1, 3, 5] {
                        lc.edge(v[i], low, 0.31, 0.45, 0.8);
                    }
                }
                lc.pin(low, 0.46, 0.83, 0.91);
                let a = 0.76 * t + 0.42 * (t * 1.64).sin();
                let needle = |p: [f64; 3]| xf(roll(p, a));
                let left = needle([-0.239, 0., 0.21]);
                let right = needle([0.239, 0., 0.21]);
                let hub = needle([0., 0., 0.46]);
                for s in [-1., 1.] {
                    let end = needle([0., s * 0.79, 0.21]);
                    let tone = if s > 0. { 0.17 } else { 0.91 };
                    lc.pane(left, hub, end, tone, 0.87);
                    lc.pane(right, hub, end, tone, 0.45);
                    lc.path(&[left, end, right], tone, 1., false, false, 1.);
                    lc.edge(end, hub, tone, 0.97, 1.);
                    lc.pin(end, tone, 1., 1.02);
                }
                lc.pin(hub, 1.1, 1., 1.04);
            } else {
                let u = t * 1.43;
                let v = poly::<4>(0.93, -PI / 2., [0.; 3]).map(|p| tip(p, 0.44 * depth));
                lc.path(&v, 0.38, 0.69, true, true, 1.);
                let rot = u + 0.47 * (2. * u).sin();
                let arrow = [
                    [0., -0.83, 0.],
                    [0.23, 0., 0.18],
                    [0., 0.83, 0.],
                    [-0.23, 0., 0.18],
                ]
                .map(|p| roll(p, rot));
                lc.pane(arrow[0], arrow[1], arrow[3], 0.88, 0.82);
                lc.path(&arrow, 0.78, 0.98, true, false, 1.);
            }
        }
        OrbMotion::State(OrbState::Web) => {
            if !flat {
                let angle = 0.23 * clock.sin();
                let yaw = 0.64 * (0.94 * t).sin();
                let tilt = 0.33 * (0.94 * t).cos();
                let xf = |p: [f64; 3]| roll(tip(spin(p, yaw), tilt), -0.31);
                let rim = |r: f64, z: f64, a: f64| poly::<6>(r, a, [0., 0., z]).map(xf);
                let front = rim(0.87, 0.27, angle);
                let rear = rim(0.68, -0.52, angle + 0.29);
                let inner = rim(0.4 + 0.044 * sway, -0.21, angle + t * 0.94);
                lc.path(&front, 0.57, 0.97, true, true, 1.);
                lc.path(&rear, 0.32, 0.7, true, false, 0.89);
                lc.path(&inner, 0.95, 1., true, false, 1.08);
                let phase = t * 0.94 / (PI / 3.);
                let step = (phase.floor() as isize).rem_euclid(6) as usize;
                let frac_p = frac(phase);
                for i in 0..6 {
                    let j = (i + 1) % 6;
                    let f = wave(t / PI - i as f64 / 6.).powi(4);
                    lc.edge(front[i], rear[i], 0.54, 0.63 + 0.36 * f, 0.85);
                    lc.quad_face(
                        [front[i], front[j], rear[j], rear[i]],
                        0.24 + 0.62 * f,
                        0.08 + 0.31 * f,
                    );
                    if large && i % 2 == 0 {
                        let k = (i + 6 - step) % 6;
                        lc.edge(
                            front[i],
                            mix(inner[k], inner[(k + 5) % 6], frac_p),
                            0.72,
                            0.58,
                            0.88,
                        );
                    }
                }
            } else {
                let v = poly::<6>(0.89, 0.16 * sway, [0.; 3]).map(|p| tip(p, depth * 0.39));
                lc.path(&v, 0.41, 0.87, true, true, 1.);
                let w = v.map(|p| roll(scale(p, 0.45), t * 1.09));
                lc.path(&w, 0.94, 0.98, true, false, 1.);
                for i in [0, 2, 4] {
                    lc.edge(v[i], w[i], 0.48, 0.63, 1.);
                }
            }
        }
        OrbMotion::State(OrbState::Background) => {
            draw_constellation(&mut lc, t, large, flat);
        }
        OrbMotion::State(OrbState::Updated | OrbState::UpdateFailed) => {
            let cut = motion == OrbMotion::State(OrbState::Updated);
            let f = ease(age / 0.72);
            let d = diamond();
            if !flat {
                if cut {
                    lc.crystal(0.91, 0.51 + 1.91 * f, 0.41, -0.31 * f, 1.);
                } else {
                    for s in [-1., 1.] {
                        let p = [s * 0.19 * f, 0., 0.];
                        let side_v = if s > 0. { d[1] } else { d[3] };
                        let v = [d[0], side_v, d[2]].map(|pt| add(scale(pt, 0.83), p));
                        lc.path(&v, 0.67, 0.91, true, true, 1.);
                        lc.pane(v[0], v[1], v[2], 0.48, 0.19);
                    }
                }
            } else {
                lc.path(&d, 0.71, (PI * f).sin() * 0.71, true, true, 1.);
                if cut {
                    lc.glyph(
                        &[[-0.82, -0.03, 0.], [-0.23, 0.59, 0.], [0.86, -0.54, 0.]],
                        ease(age / 0.5),
                        0.62,
                        1.,
                        1.09,
                    );
                } else {
                    for s in [-1., 1.] {
                        lc.glyph(
                            &[[-0.69, 0.69 * s, 0.], [0.69, -0.69 * s, 0.]],
                            ease(age / 0.48),
                            0.62,
                            1.,
                            1.09,
                        );
                    }
                }
            }
        }
        OrbMotion::State(OrbState::Attention) => {
            let aperture = wave(t / 3.41);
            let gap = 0.11 + 0.29 * aperture;
            let xf = |p: [f64; 3]| tip(spin(p, 0.27 * sway), 0.29);
            for s in [-1., 1.] {
                let v = |x: f64, y: f64, z: f64| xf([s * (gap + x * (1. - 0.31 * aperture)), y, z]);
                let a = v(0., -0.79, 0.);
                let b = v(0., 0.79, 0.);
                let ridge = v(0.71, 0., -0.09);
                let front = v(0.14, 0., 0.56 - 0.2 * aperture);
                let back = v(0.14, 0., -0.56);
                lc.pane(a, front, ridge, 0.76, 0.21 + 0.19 * aperture);
                lc.pane(b, front, ridge, 0.31, 0.23);
                lc.path(&[a, ridge, b, front], 0.63, 0.94, true, true, 1.);
                if large {
                    lc.path(&[a, back, b], 0.18, 0.48, false, false, 0.84);
                }
                lc.edge(front, ridge, 0.76, 0.91, 1.);
            }
        }
        _ => return false,
    }
    true
}
