use std::f64::consts::{PI, TAU};

use gpui::Rgba;

use super::palette::StatePalette;
use super::pen::{Dot, Prims, clamp01, frac};
use super::{OrbMotion, OrbState};

const CELLS: usize = 49;
const LINE_PITCH: f64 = 0.14;
const DEFAULT_BAND: f64 = 0.55;

const CHECK_MARK: [&str; 5] = ["00000", "00001", "00010", "10100", "01000"];
const CROSS_MARK: [&str; 5] = ["10001", "01010", "00100", "01010", "10001"];

const STITCH_POINTS: [[f64; 2]; 4] = [[-0.74, 0.12], [-0.38, 0.55], [0.12, -0.05], [0.74, -0.68]];

fn ease(x: f64) -> f64 {
    let u = clamp01(x);
    u * u * (3. - 2. * u)
}

fn polar(a: f64, r: f64) -> [f64; 2] {
    [r * a.cos(), r * a.sin()]
}

fn lerp2(a: [f64; 2], b: [f64; 2], f: f64) -> [f64; 2] {
    [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]
}

fn phase(t: f64, period: f64) -> f64 {
    frac(t / period)
}

fn beat(t: f64, period: f64, offset: f64) -> f64 {
    0.5 - 0.5 * (TAU * (t / period - offset)).cos()
}

struct Canvas {
    n: usize,
    large: bool,
    mid: f64,
    band: f64,
    grid: [f64; CELLS],
    highlights: [f64; CELLS],
    bands: [f64; CELLS],
}

impl Canvas {
    fn new(n: usize) -> Self {
        Self {
            n,
            large: n > 5,
            mid: (n as f64 - 1.) / 2.,
            band: DEFAULT_BAND,
            grid: [0.; CELLS],
            highlights: [0.; CELLS],
            bands: [0.; CELLS],
        }
    }

    fn pixel(&mut self, x: f64, y: f64, a: f64, hot: bool) {
        let x = self.mid * (1. + x);
        let y = self.mid * (1. + y);
        let nearest = (x - x.round()).powi(2) + (y - y.round()).powi(2);
        let j_min = (y.floor() as isize - 1).max(0) as usize;
        let j_max = ((y + 1.5).floor() as isize).min(self.n as isize - 1);
        let i_min = (x.floor() as isize - 1).max(0) as usize;
        let i_max = ((x + 1.5).floor() as isize).min(self.n as isize - 1);
        if j_max < j_min as isize || i_max < i_min as isize {
            return;
        }
        for j in j_min..=j_max as usize {
            for i in i_min..=i_max as usize {
                let index = j * self.n + i;
                let distance = (x - i as f64).powi(2) + (y - j as f64).powi(2);
                let power = a * (-2.2 * distance).exp();
                if power > self.grid[index] {
                    self.grid[index] = power;
                    self.bands[index] = self.band;
                }
                if hot {
                    let h = clamp01(a * 1.2) * (-5.4 * (distance - nearest)).exp();
                    if h > self.highlights[index] {
                        self.highlights[index] = h;
                    }
                }
            }
        }
    }

    fn bead(&mut self, p: [f64; 2], a: f64, hot: bool) {
        self.pixel(p[0], p[1], a, hot);
    }

    fn line(&mut self, path: &[[f64; 2]], alpha: f64) {
        if path.len() < 2 || alpha <= 0. {
            return;
        }
        let mut next = 0.;
        for pair in path.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let length = (b[0] - a[0]).hypot(b[1] - a[1]);
            while next < length {
                self.bead(lerp2(a, b, next / length), alpha, false);
                next += LINE_PITCH;
            }
            next -= length;
        }
        if next < LINE_PITCH {
            let last = path[path.len() - 1];
            self.bead(last, alpha * (1. - ease(next / LINE_PITCH)), false);
        }
    }

    fn curve(&mut self, alpha: f64, sample: impl Fn(f64) -> [f64; 2]) {
        if alpha <= 0. {
            return;
        }
        let steps = if self.large { 30 } else { 18 };
        let mut prev = sample(0.);
        let mut next = 0.;
        for i in 1..=steps {
            let curr = sample(i as f64 / steps as f64);
            let length = (curr[0] - prev[0]).hypot(curr[1] - prev[1]);
            while next < length {
                self.bead(lerp2(prev, curr, next / length), alpha, false);
                next += LINE_PITCH;
            }
            next -= length;
            prev = curr;
        }
        if next < LINE_PITCH {
            self.bead(prev, alpha * (1. - ease(next / LINE_PITCH)), false);
        }
    }

    fn arc(&mut self, radius: f64, start: f64, span: f64, alpha: f64) {
        self.curve(alpha, |f| {
            let u = start + span * f;
            [radius * u.cos(), radius * u.sin()]
        });
    }

    fn trace_segment(&mut self, a: [f64; 2], b: [f64; 2], f: f64, alpha: f64) {
        let s = clamp01(f);
        let tip = lerp2(a, b, s);
        self.line(&[a, tip], alpha);
        if f < 1. {
            self.bead(tip, alpha * ease(f * 9.) * ease((1. - f) * 9.), true);
        }
    }

    fn end_mark(&mut self, check: bool, border: bool, age: f64) {
        let rows = if check { &CHECK_MARK } else { &CROSS_MARK };
        let pad = usize::from(self.large);
        for (j, row) in rows.iter().enumerate() {
            for (i, byte) in row.bytes().enumerate() {
                if byte == b'0' {
                    continue;
                }
                let step = if check {
                    i as f64
                } else {
                    0.55 * j as f64 + if i == j { 0. } else { 2. }
                };
                let f = clamp01((age - step * 0.082) / 0.12);
                self.grid[(j + pad) * self.n + i + pad] = f + 0.38 * (PI * f).sin();
            }
        }
        if self.large && border {
            let rim = 0.3 * ease(age * 2.);
            let n = self.n;
            for k in 1..6 {
                self.grid[k] = rim;
                self.grid[n * n - 1 - k] = rim;
                self.grid[k * n] = rim;
                self.grid[k * n + n - 1] = rim;
            }
        }
    }

    fn dynamo(&mut self, t: f64) {
        let turn = t * 1.7;
        let bands = [0.55, 0.96, 0.08];
        for (i, &band) in bands.iter().enumerate() {
            self.band = band;
            let base = turn + TAU * i as f64 / 3.;
            let path = |f: f64| {
                let u = base + f * 1.62;
                polar(u, 0.22 + f * 0.68)
            };
            self.curve(0.9, path);
            let spark = beat(t, 2.4, i as f64 / 3.);
            self.bead(path(1.), 0.38 + 0.62 * spark, true);
        }
        self.band = DEFAULT_BAND;
        self.bead([0., 0.], 0.76, false);
        self.bead([0., 0.], beat(t, 1.6, 0.).powi(4), true);
    }

    fn page_turn(&mut self, t: f64) {
        let pad = usize::from(self.large);
        let n = self.n;
        let nf = n as f64;
        let distance = |x: f64| x - nf * (x / nf).round();
        for j in 0..3 {
            let fold = nf * (1. - frac(t / 2.08 - j as f64 * 0.065));
            for x in 0..n {
                let idx = (pad + 2 * j) * n + x;
                let d = distance(x as f64 - fold);
                let edge = (-2.6 * d * d).exp();
                let text = x >= pad && x < n - pad - usize::from(j == 2);
                let base = if text {
                    0.26 - 0.19 * (-0.84 * distance(d - 1.6).powi(2)).exp()
                } else {
                    0.
                };
                self.grid[idx] = base + 0.67 * edge;
                self.bands[idx] = 0.58 + 0.31 * edge;
                if j == 0 {
                    self.highlights[idx] = edge;
                }
                if j != 2 {
                    self.grid[idx + n] = 0.36 * (-2.6 * distance(d - 0.26).powi(2)).exp();
                }
            }
        }
    }

    fn braid(&mut self, t: f64) {
        let turn = t * 1.7;
        let bands = [0.55, 0.98, 0.07];
        for (i, &band) in bands.iter().enumerate() {
            self.band = band;
            let a = turn + TAU * i as f64 / 3.;
            let point = |f: f64| [0.79 * (a + f).sin(), 0.65 * (2. * (a + f)).sin()];
            self.curve(0.65, |f| point(0.72 * f - 0.72));
            self.bead(point(0.), 1., false);
            self.bead(point(0.), beat(t, 2.7, i as f64 / 3.).powi(3), true);
        }
    }

    fn press(&mut self, t: f64) {
        let f = phase(t, 2.45);
        let close = ease(f / 0.62) - ease((f - 0.74) / 0.26);
        for i in -1_i32..=1 {
            let y = f64::from(i) * 0.54 * (1. - close);
            let w = 0.76 - 0.28 * close;
            let shape = |q: f64| {
                let u = TAU * q;
                [w * u.cos(), y + (0.18 + 0.15 * close) * u.sin()]
            };
            self.band = 0.56 + 0.39 * f64::from(i);
            self.curve(0.56 + 0.36 * close, shape);
            if i != 0 {
                self.bead(
                    shape(if i < 0 { 0.25 } else { 0.75 }),
                    0.88 * (1. - close),
                    true,
                );
            }
        }
        self.bead([0., 0.], close.powi(5), true);
    }

    fn seed(&mut self) {
        for i in 0..4 {
            self.arc(0.75, i as f64 * PI / 2. + 0.22, PI / 2. - 0.44, 0.44);
        }
        self.bead([0., 0.], 0.52, false);
    }

    fn stitch(&mut self, t: f64) {
        let f = phase(t, 2.24);
        let fade = ease(f * 12.) * (1. - ease((f - 0.78) / 0.22));
        self.line(&STITCH_POINTS, 0.2);
        for i in 0..3 {
            let u = ease((f - i as f64 * 0.24) / 0.21);
            if u > 0. {
                self.trace_segment(
                    STITCH_POINTS[i],
                    STITCH_POINTS[i + 1],
                    u,
                    fade * ease(u * 7.),
                );
            }
            self.bead(STITCH_POINTS[i], 0.54 * fade, false);
        }
        self.arc(0.9, -PI / 2., TAU * clamp01(f / 0.8), 0.49 * fade);
    }

    fn brake(&mut self) {
        let w = 0.52;
        self.line(&[[-w, -w], [w, -w], [w, w], [-w, w], [-w, -w]], 0.88);
        self.bead([0., 0.], 0.53, false);
    }

    fn drift(&mut self, t: f64) {
        let turn = t * 1.7;
        let breath = beat(t, 5.8, 0.);
        self.arc(
            0.66 + 0.09 * breath,
            turn * 0.14,
            1.68 * PI,
            0.32 + 0.12 * breath,
        );
        self.bead([0., 0.15 * (t * 1.1).sin()], 0.55, false);
    }

    fn emit(&self, slot: f64, palette: StatePalette, out: &mut Prims) {
        let n = self.n;
        let pitch = slot * 0.92 / n as f64;
        let radius = pitch * if self.large { 0.37 } else { 0.4 };
        let half = slot / 2.;
        out.size = slot;
        out.strokes.clear();
        out.dots.clear();
        out.dots.reserve(n * n);
        for y in 0..n {
            for x in 0..n {
                let idx = y * n + x;
                let v = self.grid[idx];
                let cx = half + (x as f64 - self.mid) * pitch;
                let cy = half + (y as f64 - self.mid) * pitch;
                let hot = self.highlights[idx].max(clamp01((v - 1.) / 0.36));
                let level = if v > 0. {
                    if self.bands[idx] > 0. {
                        self.bands[idx]
                    } else {
                        0.56
                    }
                } else {
                    DEFAULT_BAND
                };
                let base_color = palette.at(level * (0.32 + 0.68 * clamp01(v)));
                let base_a = 0.11 + 0.89 * clamp01(v);
                let (ink, a) = composite_led(base_color, base_a, palette.shine, hot);
                out.dots.push(Dot {
                    x: cx,
                    y: cy,
                    z: 0.,
                    r: radius,
                    a,
                    ink,
                });
            }
        }
    }
}

fn composite_led(base: Rgba, base_a: f64, shine: Rgba, hot: f64) -> (Rgba, f64) {
    let hot = clamp01(hot);
    if hot <= 0. {
        return (base, base_a);
    }
    let keep = base_a * (1. - hot);
    let a = hot + keep;
    if a <= 1e-6 {
        return (base, 0.);
    }
    let w_hot = (hot / a) as f32;
    let w_base = (keep / a) as f32;
    (
        Rgba {
            r: shine.r * w_hot + base.r * w_base,
            g: shine.g * w_hot + base.g * w_base,
            b: shine.b * w_hot + base.b * w_base,
            a: base.a,
        },
        a,
    )
}

pub(super) fn draw(
    motion: OrbMotion,
    n: usize,
    slot: f64,
    (t, age): (f64, f64),
    palette: StatePalette,
    out: &mut Prims,
) -> bool {
    let mut canvas = Canvas::new(n);
    match motion {
        OrbMotion::State(OrbState::Working) => canvas.dynamo(t),
        OrbMotion::State(OrbState::Reading) => canvas.page_turn(t),
        OrbMotion::State(OrbState::Agents) => canvas.braid(t),
        OrbMotion::State(OrbState::Compacting) => canvas.press(t),
        OrbMotion::TodoPending => canvas.seed(),
        OrbMotion::TodoWorking => canvas.stitch(t),
        OrbMotion::State(OrbState::Done) => canvas.end_mark(true, false, age),
        OrbMotion::State(OrbState::Updated) => canvas.end_mark(true, true, age),
        OrbMotion::State(OrbState::Error) => canvas.end_mark(false, false, age),
        OrbMotion::State(OrbState::UpdateFailed) => canvas.end_mark(false, true, age),
        OrbMotion::State(OrbState::Stopped) => canvas.brake(),
        OrbMotion::State(OrbState::Idle) => canvas.drift(t),
        _ => return false,
    }
    canvas.emit(slot, palette, out);
    true
}
