use std::f64::consts::{PI, TAU};
use std::sync::LazyLock;

use super::palette::{Inks, StatePalette, mix_rgb};
use super::pen::{Dot, Prims, clamp01, frac};
use super::{OrbFamily, OrbMotion, OrbState, OrbTier};

const LARGE_FROM: f64 = 24.;

static CLOUD_SMALL: LazyLock<[[f64; 3]; 19]> = LazyLock::new(build_shell::<19>);
static CLOUD_LARGE: LazyLock<[[f64; 3]; 46]> = LazyLock::new(build_shell::<46>);

fn build_shell<const N: usize>() -> [[f64; 3]; N] {
    let mut out = [[0.; 3]; N];
    let golden = PI * (3. - 5.0_f64.sqrt());
    for (i, slot) in out.iter_mut().enumerate() {
        let y = 1. - (2 * i + 1) as f64 / N as f64;
        *slot = latitude(i as f64 * golden, y);
    }
    out
}

fn ease(x: f64) -> f64 {
    let u = clamp01(x);
    u * u * (3. - 2. * u)
}

fn wave(x: f64) -> f64 {
    (1. - (TAU * x).cos()) * 0.5
}

fn bell(x: f64, r: f64) -> f64 {
    (-(x / r).powi(2)).exp()
}

fn angle(x: f64) -> f64 {
    x.sin().atan2(x.cos())
}

fn spin(p: [f64; 3], a: f64) -> [f64; 3] {
    let (s, c) = a.sin_cos();
    [p[0] * c + p[2] * s, p[1], p[2] * c - p[0] * s]
}

fn pitch(p: [f64; 3], a: f64) -> [f64; 3] {
    let (s, c) = a.sin_cos();
    [p[0], p[1] * c - p[2] * s, p[1] * s + p[2] * c]
}

fn roll(p: [f64; 3], a: f64) -> [f64; 3] {
    let (s, c) = a.sin_cos();
    [p[0] * c - p[1] * s, p[0] * s + p[1] * c, p[2]]
}

fn scale(p: [f64; 3], s: f64) -> [f64; 3] {
    [p[0] * s, p[1] * s, p[2] * s]
}

fn circle(a: f64, r: f64) -> [f64; 3] {
    [r * a.cos(), r * a.sin(), 0.]
}

fn latitude(a: f64, y: f64) -> [f64; 3] {
    let r = (1. - y * y).max(0.).sqrt();
    [a.sin() * r, y, a.cos() * r]
}

fn orbit(a: f64, tilt: f64, r: f64, flat: bool) -> [f64; 3] {
    if flat {
        circle(a, r)
    } else {
        scale(pitch(latitude(a, 0.), tilt), r)
    }
}

fn beat(t: f64, period: f64, offset: f64) -> f64 {
    0.5 - 0.5 * (TAU * (t / period - offset)).cos()
}

fn lerp3(a: [f64; 3], b: [f64; 3], f: f64) -> [f64; 3] {
    [
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
    ]
}

pub fn handles(motion: OrbMotion) -> bool {
    matches!(
        motion,
        OrbMotion::State(
            OrbState::Thinking
                | OrbState::Writing
                | OrbState::Reading
                | OrbState::Exploring
                | OrbState::Running
                | OrbState::BackgroundCommand
                | OrbState::Agents
                | OrbState::Background
                | OrbState::Limit
                | OrbState::Retry
                | OrbState::Done
                | OrbState::Updated
                | OrbState::Error
                | OrbState::UpdateFailed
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

struct DotsCanvas<'a> {
    out: &'a mut Prims,
    palette: StatePalette,
    half: f64,
    r_orbit: f64,
    radius: f64,
    large: bool,
    flat: bool,
}

impl<'a> DotsCanvas<'a> {
    fn new(out: &'a mut Prims, palette: StatePalette, slot: f64, large: bool, flat: bool) -> Self {
        out.size = slot;
        out.strokes.clear();
        out.dots.clear();
        let radius = if large {
            1.39 * (slot / 34.)
        } else if flat {
            1.01 * (slot / 16.)
        } else {
            1.11 * (slot / 18.)
        };
        Self {
            out,
            palette,
            half: slot / 2.,
            r_orbit: slot * 0.428,
            radius,
            large,
            flat,
        }
    }

    fn emit(&mut self, p: [f64; 3], alpha: f64, width: f64, light: f64, tone: Option<f64>) {
        let z = if self.flat { 0. } else { p[2] };
        let d = clamp01((z + 1.) * 0.5);
        let projection = 1. + 0.065 * z;
        let r = self.radius
            * width
            * if self.flat { 1. } else { 0.66 + 0.57 * d }
            * (1. + 0.19 * light);
        let base_alpha = alpha.max(0.).powf(0.81);
        let opacity = clamp01(
            base_alpha * if self.flat { 1. } else { 0.43 + 0.57 * d }
                + light * 0.42 * alpha.max(0.),
        );
        if opacity < 0.015 {
            return;
        }
        let hue = tone.unwrap_or(0.03 + 0.89 * d);
        let ink = if light > 0.996 {
            self.palette.shine
        } else if light > 0.015 {
            mix_rgb(self.palette.at(hue), self.palette.shine, light)
        } else {
            self.palette.at(hue)
        };
        self.out.dots.push(Dot {
            x: self.half + self.r_orbit * p[0] * projection,
            y: self.half - self.r_orbit * p[1] * projection,
            z: z + light * 1.4,
            r: r.max(0.4),
            a: opacity,
            ink,
        });
    }

    fn surface(&mut self, yaw: f64, tilt: f64, mut f: impl FnMut(&mut Self, [f64; 3], usize)) {
        if self.flat {
            let count = if self.large { 14 } else { 9 };
            for i in 0..count {
                let a = i as f64 * TAU / count as f64;
                f(self, circle(a, 0.92), i);
            }
        } else if self.large {
            for (i, &p) in CLOUD_LARGE.iter().enumerate() {
                f(self, pitch(spin(p, yaw), tilt), i);
            }
        } else {
            for (i, &p) in CLOUD_SMALL.iter().enumerate() {
                f(self, pitch(spin(p, yaw), tilt), i);
            }
        }
    }

    fn body(&mut self, yaw: f64, alpha: f64, r: f64) {
        self.surface(yaw, 0.27, |this, p, _| {
            this.emit(scale(p, r), alpha, 0.9, 0., None);
        });
    }

    fn comet(
        &mut self,
        path: impl Fn(f64) -> [f64; 3],
        head: f64,
        step: f64,
        n: usize,
        hue: f64,
        alpha: f64,
    ) {
        for j in (0..n).rev() {
            let q = 1. - j as f64 / n as f64;
            let light = if j == 0 { 1. } else { 0. };
            self.emit(
                path(head - j as f64 * step),
                alpha * (0.14 + 0.86 * q),
                0.66 + 0.5 * q,
                light,
                Some(hue),
            );
        }
    }

    fn latitudes(&mut self, yaw: f64, tilt: f64, mut f: impl FnMut(&mut Self, [f64; 3], f64, f64)) {
        const LARGE_RINGS: [usize; 7] = [4, 7, 9, 11, 9, 7, 4];
        const SMALL_RINGS: [usize; 5] = [3, 4, 6, 4, 3];
        let rings: &[usize] = if self.large {
            &LARGE_RINGS
        } else {
            &SMALL_RINGS
        };
        for (j, &n) in rings.iter().enumerate() {
            let h = ((j as f64 + 0.66) * PI / (rings.len() as f64 + 0.32)).cos();
            for i in 0..n {
                let a = i as f64 * TAU / n as f64;
                let u = a + yaw + 0.25 * (j % 2) as f64;
                f(self, pitch(latitude(u, h), tilt), h, u);
            }
        }
    }

    fn finish(self) {}
}

fn draw_braid(slot: f64, t: f64, large: bool, flat: bool, palette: StatePalette, out: &mut Prims) {
    out.size = slot;
    out.strokes.clear();
    out.dots.clear();
    let half = slot / 2.;
    let r = slot * 0.427;
    let depth = if flat {
        0.
    } else if large {
        1.
    } else {
        0.75
    };
    let yaw = 0.29 * depth * (t * 1.35).sin();
    let tilt = 0.31 * depth * (t * 1.1).cos();
    let (sy, cy) = yaw.sin_cos();
    let (st, ct) = tilt.sin_cos();
    let project = |p: [f64; 3]| -> [f64; 3] {
        if depth == 0. {
            return [p[0], p[1], 0.];
        }
        let x = p[0] * cy + p[2] * sy;
        let z = p[2] * cy - p[0] * sy;
        let y = p[1] * ct - z * st;
        let d = (z * ct + p[1] * st) * depth;
        let k = (1. + 0.09 * d).min(0.94 / 0.1_f64.max(x.abs()).max(y.abs()));
        [x * k, y * k, d]
    };
    let bead_base = if large {
        1.58 * (slot / 34.)
    } else if flat {
        0.96 * (slot / 16.)
    } else {
        0.96 * (slot / 18.)
    };
    let mut emit_bead = |p: [f64; 3], band: f64, a: f64, scale_w: f64, hot: bool| {
        let [x, y, z] = project(p);
        let ink = if hot {
            palette.shine
        } else {
            palette.at(band + z * 0.52 - (1. - a) * 0.46)
        };
        let alpha = if hot {
            clamp01(a * 1.2)
        } else {
            clamp01(a * (1. + z.min(0.) * 0.58))
        };
        if alpha < 0.015 {
            return;
        }
        out.dots.push(Dot {
            x: half + x * r,
            y: half + y * r,
            z: z + if hot { 0.5 } else { 0. },
            r: (bead_base * scale_w * (1. + 0.24 * z)).max(0.4),
            a: alpha,
            ink,
        });
    };

    let turn = t * 1.7;
    let pitch = if large { 0.235 } else { 0.42 };
    let steps = if large { 30 } else { 18 };
    let bands = [0.55, 0.98, 0.07];
    for (i, &band) in bands.iter().enumerate() {
        let a = turn + TAU * i as f64 / 3.;
        let point = |f: f64| -> [f64; 3] {
            let u = a + f;
            [0.79 * u.sin(), 0.65 * (2. * u).sin(), 0.7 * u.cos()]
        };
        let mut prev = point(-0.72);
        let mut next = 0.;
        for step in 1..=steps {
            let q = step as f64 / steps as f64;
            let curr = point(0.72 * q - 0.72);
            let length = (curr[0] - prev[0]).hypot(curr[1] - prev[1]);
            while next < length {
                emit_bead(lerp3(prev, curr, next / length), band, 0.65, 0.9, false);
                next += pitch;
            }
            next -= length;
            prev = curr;
        }
        if next < pitch {
            emit_bead(prev, band, 0.65 * (1. - ease(next / pitch)), 0.9, false);
        }
        let head = point(0.);
        emit_bead(head, band, 1., 1.36, false);
        emit_bead(head, band, beat(t, 2.7, i as f64 / 3.).powi(3), 1.42, true);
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
    if !handles(motion) {
        return false;
    }
    let (large, flat) = tier_flags(tier, slot);
    let palette = inks.state_palette(motion, OrbFamily::Dots);

    if flat
        && matches!(
            motion,
            OrbMotion::State(
                OrbState::Done | OrbState::Updated | OrbState::Error | OrbState::UpdateFailed
            )
        )
    {
        let success = matches!(motion, OrbMotion::State(OrbState::Done | OrbState::Updated));
        super::flat2d::draw_dot_ending(success, slot, age, palette, out);
        return true;
    }

    if motion == OrbMotion::State(OrbState::Agents) {
        draw_braid(slot, t, large, flat, palette, out);
        return true;
    }

    let mut cv = DotsCanvas::new(out, palette, slot, large, flat);
    let turn = t * 0.54;
    let rest = 0.5 + 0.5 * (t * 1.03).sin();

    match motion {
        OrbMotion::State(OrbState::Thinking) => {
            let phi = t * 1.32;
            cv.surface(turn, 0.42, |this, p, _| {
                let u = if this.flat {
                    p[1].atan2(p[0])
                } else {
                    p[0] * 0.68 + p[2] * 0.34 + p[1] * 0.64
                };
                let q = if this.flat {
                    wave(u / PI - t / 2.6).powi(4)
                } else {
                    wave(u * 0.78 - t / 2.65).powi(5)
                };
                let light = clamp01(1.7 * q * wave(p[1].atan2(p[0]) / TAU + phi / TAU).powi(2));
                this.emit(
                    p,
                    0.48 + 0.52 * q,
                    0.83 + 0.47 * q,
                    light,
                    Some(0.2 + 0.68 * q),
                );
            });
            if flat {
                cv.emit(
                    [0., 0., 0.],
                    0.67 + 0.33 * rest,
                    1. + 0.28 * rest,
                    rest,
                    None,
                );
            }
        }
        OrbMotion::State(OrbState::Writing) => {
            let rows = if large { 5usize } else { 3usize };
            let f = frac(t / 3.05);
            let clock = f * rows as f64;
            if !flat {
                cv.body(-turn * 0.52, 0.33, 1.);
            }
            for j in 0..rows {
                let y = (1. - 2. * j as f64 / (rows - 1) as f64) * if large { 0.76 } else { 0.62 };
                let n = (if large { 7isize } else { 4isize } - (y.abs() * 2.).round() as isize)
                    .max(2) as usize;
                for i in 0..n {
                    let u = (i as f64 / (n - 1) as f64 - 0.5) * 2.44;
                    let p = if flat {
                        latitude(u, y)
                    } else {
                        pitch(latitude(u + 0.19 * (t * 1.4).sin(), y), 0.32)
                    };
                    let lag = frac((clock - j as f64 - 0.76 * i as f64 / n as f64) / rows as f64)
                        * rows as f64;
                    let tip = bell(lag - 0.19, 0.15) * ease(lag / 0.14);
                    let lit = ease(lag / 0.17) * (1. - ease((lag - 0.38) / (rows as f64 - 0.52)));
                    cv.emit(
                        p,
                        0.19 + 0.81 * lit,
                        0.86 + 0.21 * lit,
                        tip,
                        Some(0.2 + 0.64 * lit),
                    );
                }
            }
        }
        OrbMotion::State(OrbState::Reading) => {
            let y = 0.86 * (2. * t).cos();
            if flat {
                let read = t / 3.2;
                for (j, &n) in [3usize, 5, 5, 3].iter().enumerate() {
                    for i in 0..n {
                        let x = (i as f64 - (n - 1) as f64 * 0.5) * 0.433;
                        let d = angle(TAU * (read - j as f64 * 0.25 - x * 0.078));
                        let band = bell(d, 0.93);
                        let tip = bell(d, 0.24);
                        cv.emit(
                            [x, (1.5 - j as f64) * 0.486, 0.],
                            0.27 + 0.73 * band,
                            0.8 + 0.26 * band,
                            tip,
                            Some(0.26 + 0.58 * band),
                        );
                    }
                }
            } else {
                let span = if large { 0.26 } else { 0.38 };
                cv.latitudes(0.23 * t, 0.18, |this, p, h, u| {
                    let q = bell(h - y, span);
                    this.emit(
                        p,
                        0.38 + 0.62 * q,
                        0.78 + q * 0.47,
                        q * bell(angle(u - 1.9 * (t * 2.).sin()), 0.55),
                        None,
                    );
                });
            }
        }
        OrbMotion::State(OrbState::Exploring) => {
            let a = t * 1.74;
            let path = |u: f64| {
                if flat {
                    circle(u, 0.9)
                } else {
                    latitude(u, 0.55 * (u * 2.).sin())
                }
            };
            cv.body(-turn, 0.53, 1.);
            for j in [0., PI] {
                let p = path(a + j);
                let fade = if flat {
                    if j > 0. { 0.46 } else { 1. }
                } else {
                    0.55 + 0.45 * p[2]
                };
                cv.emit(p, fade, 1.29, 1., None);
                if !flat {
                    cv.surface(-turn, 0.27, |this, q, _| {
                        let dx = q[0] - p[0];
                        let dy = q[1] - p[1];
                        let dz = q[2] - p[2];
                        let d = (dx * dx + dy * dy + dz * dz).sqrt();
                        this.emit(q, bell(d - 0.45, 0.23) * fade, 1.2, 0., Some(0.89));
                    });
                }
            }
            if flat {
                cv.emit([0., 0., 0.], 0.8, 1.12, 0.46, None);
            }
        }
        OrbMotion::State(OrbState::Running) => {
            if flat {
                let speed = 2.95 * t + 0.37 * (3.9 * t).sin();
                for i in 0..3 {
                    let a = TAU * i as f64 / 3. - speed;
                    for j in 0..4 {
                        let f = j as f64 / 3.;
                        let p = circle(a + 1.49 * f, 0.91 - 0.56 * f * f);
                        let light = if j == 0 {
                            0.36 + 0.64 * wave(t / 1.53 - i as f64 / 3.).powi(2)
                        } else {
                            0.
                        };
                        cv.emit(
                            p,
                            1. - 0.53 * f,
                            1.18 - 0.38 * f,
                            light,
                            Some(0.92 - 0.78 * f),
                        );
                    }
                }
            } else {
                cv.body(turn, 0.38, 0.88);
                let step = if large { 0.24 } else { 0.41 };
                let count = if large { 6 } else { 3 };
                for i in 0..3 {
                    let fi = i as f64;
                    let tilt_roll = fi * PI / 3.;
                    cv.comet(
                        |u| roll(orbit(u, 0.36, 0.97, flat), tilt_roll),
                        t * (3.25 + 0.28 * fi) + fi * PI,
                        step,
                        count,
                        0.26 + 0.33 * fi,
                        1.,
                    );
                }
            }
        }
        OrbMotion::State(OrbState::BackgroundCommand) => {
            let phase = t / 2.24;
            if flat {
                for i in -2_i32..=2 {
                    let fi = f64::from(i);
                    let power = wave(phase - fi * 0.16).powi(3);
                    let extent = 2 - i.abs();
                    for j in -extent..=extent {
                        let fj = f64::from(j);
                        let lit = wave(phase - fi * 0.16 - fj.abs() * 0.09).powi(3);
                        cv.emit(
                            [0.445 * fi, fj * (0.33 + 0.14 * power), 0.],
                            0.35 + 0.65 * lit,
                            0.85 + 0.27 * lit,
                            if j == 0 { power * power } else { 0. },
                            Some(0.24 + 0.69 * lit),
                        );
                    }
                }
            } else {
                cv.surface(-turn * 0.62, 0.21, |this, p, _| {
                    let d = angle(TAU * phase - PI * p[0] - 0.64 * p[1]);
                    let pulse = bell(d, 0.86);
                    let center = bell(p[1] - 0.16 * p[0], 0.39);
                    this.emit(
                        scale(p, 0.9 + 0.09 * pulse),
                        0.4 + 0.51 * pulse + 0.09 * center,
                        0.8 + 0.37 * pulse,
                        pulse * center * clamp01(p[2] + 0.45),
                        Some(0.18 + 0.74 * pulse),
                    );
                });
            }
        }
        OrbMotion::State(OrbState::Background) => {
            let a = t * 0.98;
            let moon = |this: &mut DotsCanvas<'_>, p: [f64; 3]| {
                let d = (p[0] - 0.8 * a.cos()).hypot(p[1] - 0.44 * a.sin()) - 0.87;
                let edge = bell(d, 0.21);
                let lit = ease(0.5 + d * 2.4);
                let hot = edge * bell(p[1] - 0.56 * (1.7 * a).sin(), 0.36) * clamp01(0.91 + p[2]);
                this.emit(
                    p,
                    0.22 + 0.63 * lit + 0.15 * edge,
                    0.77 + 0.28 * lit + 0.22 * edge,
                    hot,
                    Some(0.21 + 0.44 * lit + 0.29 * edge),
                );
            };
            if flat {
                for i in 0..10 {
                    moon(&mut cv, circle(i as f64 * TAU / 10., 0.92));
                }
                for i in 0..4 {
                    moon(&mut cv, circle(i as f64 * TAU / 4. + PI / 4., 0.38));
                }
            } else {
                cv.surface(-turn * 0.46, 0.21, |this, p, _| moon(this, p));
            }
        }
        OrbMotion::State(OrbState::Limit) => {
            const FLAT_ROWS: [usize; 2] = [4, 2];
            const LARGE_ROWS: [usize; 3] = [10, 7, 4];
            const SMALL_ROWS: [usize; 2] = [6, 3];
            let rows: &[usize] = if flat {
                &FLAT_ROWS
            } else if large {
                &LARGE_ROWS
            } else {
                &SMALL_ROWS
            };
            for sign in [-1., 1.] {
                for (j, &n) in rows.iter().enumerate() {
                    let h = 0.82 - j as f64 * if large { 0.25 } else { 0.43 };
                    let w = 0.67 * (h / 0.82).powf(0.78);
                    for i in 0..n {
                        let a = t * 0.68 + TAU * i as f64 / n as f64 + 0.46 * j as f64;
                        let p = if flat {
                            [w * (2. * i as f64 / (n - 1) as f64 - 1.), sign * h, 0.]
                        } else {
                            pitch([w * a.sin(), sign * h, w * a.cos()], 0.26)
                        };
                        cv.emit(
                            p,
                            if sign > 0. { 0.64 } else { 0.95 },
                            if large { 0.91 } else { 0.87 },
                            0.,
                            Some(0.44 + 0.3 * p[2]),
                        );
                    }
                }
            }
            let grains = if large { 3 } else { 1 };
            let period = if large { 2.16 } else { 0.96 };
            for i in 0..grains {
                let f = frac(t / period + i as f64 / grains as f64);
                let y = 0.47 - 1.11 * f * f;
                let alpha = (PI * f).sin();
                cv.emit([0., y, 0.14], alpha, 1.12, alpha, None);
            }
            cv.emit([0., 0., 0.], 0.65, 0.8, 0.21, Some(0.82));
        }
        OrbMotion::State(OrbState::Retry) => {
            let phase = frac(t / 3.15);
            let wind = TAU * phase - 0.64 * (TAU * phase).sin();
            let tension = wave(phase);
            if flat {
                let pitch_y = 0.71 - 0.21 * tension;
                for j in 0..3 {
                    let y = (1. - j as f64) * pitch_y;
                    for i in 0..4 {
                        let x = (i as f64 - 1.5) * (0.38 + 0.058 * tension);
                        let step = if j == 1 { i } else { 3 - i } as f64;
                        let d = angle(wind * 2. + TAU * (j as f64 + step * 0.21) / 3.);
                        let light = bell(d, 0.44);
                        let p = roll([x, y + 0.16 * x - 0.06 * (x * 4.).cos(), 0.], -0.36);
                        cv.emit(
                            p,
                            0.48 + 0.51 * bell(d, 1.54),
                            0.94 + 0.19 * light,
                            light,
                            Some(0.47 + 0.34 * bell(d, 1.33)),
                        );
                    }
                    if j != 2 {
                        let x = if j == 0 { 0.83 } else { -0.83 };
                        let light = bell(angle(wind * 2. + TAU * (j as f64 + 0.81) / 3.), 0.44);
                        cv.emit(
                            roll([x, y - 0.5 * pitch_y + 0.16 * x, 0.], -0.36),
                            0.55 + 0.44 * light,
                            0.91,
                            light,
                            None,
                        );
                    }
                }
            } else {
                let turns = if large { 2.35 } else { 1.75 };
                let n = if large { 32 } else { 16 };
                for i in 0..n {
                    let f = i as f64 / (n - 1) as f64;
                    let a = TAU * turns * f - wind;
                    let r = 0.64 + 0.11 * tension;
                    let p = roll(
                        pitch(
                            [
                                r * a.sin(),
                                (2. * f - 1.) * (0.8 - 0.31 * tension),
                                r * a.cos(),
                            ],
                            0.28,
                        ),
                        -0.26,
                    );
                    let hot = bell(f - (1.14 - 1.28 * phase), 0.077)
                        * ease(phase * 12.)
                        * ease((1. - phase) * 12.);
                    cv.emit(
                        p,
                        0.71 + 0.27 * f,
                        0.87 + 0.22 * f,
                        hot.max(if i == n - 1 { 0.79 } else { 0. }),
                        Some(0.2 + 0.69 * f),
                    );
                }
            }
        }
        OrbMotion::State(OrbState::Done | OrbState::Updated) => {
            let progress = ease(age / 1.26);
            let sweep = 2.6 * progress - 1.3;
            cv.surface(0.7 + progress * 1.74, 0.32, |this, p, i| {
                let distance = p[1] - sweep;
                let light = bell(distance, 0.32) * (0.37 + 0.63 * wave(i as f64 * 0.34));
                let settle = ease((age - 0.12 * wave(i as f64 * 0.43)) / 0.78);
                let r = 0.59 + 0.38 * settle + 0.1 * light;
                let star = bell(p[0] - 0.34, 0.38) * bell(p[1] - 0.55, 0.36) * clamp01(p[2]);
                this.emit(
                    scale(p, r),
                    0.53 + 0.41 * settle + 0.06 * light,
                    0.88 + 0.36 * light + 0.17 * settle,
                    light.max(star),
                    Some(0.39 + p[2] * 0.26 + 0.28 * light),
                );
            });
        }
        OrbMotion::State(OrbState::Error | OrbState::UpdateFailed) => {
            let split = ease(age / 0.46);
            let kick = if age >= 4. {
                0.
            } else {
                (age * 22.).sin() * (-5. * age).exp()
            };
            cv.surface(0.06, 0.15, |this, p, _| {
                let side = if p[0] > 0. {
                    1.
                } else if p[0] < 0. {
                    -1.
                } else {
                    0.
                };
                let edge = bell(p[0], 0.23);
                let x = p[0] * (0.96 - 0.24 * split) + side * (0.23 * split + 0.075 * kick);
                let q = roll([x, p[1] * 0.86 - side * 0.11 * split, p[2]], -0.53);
                this.emit(
                    q,
                    0.89,
                    0.97 + 0.1 * edge,
                    edge * clamp01(p[2] + 0.12) * (1. - 0.61 * split),
                    Some(0.45 + 0.36 * edge),
                );
            });
            for sign in [-1., 1.] {
                cv.emit(
                    [0.36 * sign * split, 0.77 * sign * split, 0.14],
                    0.79 * split,
                    0.81,
                    0.64,
                    None,
                );
            }
        }
        _ => return false,
    }

    cv.finish();
    true
}
