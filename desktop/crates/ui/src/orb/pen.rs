use std::f64::consts::GOLDEN_RATIO as PHI;
use std::sync::{LazyLock, OnceLock};

use gpui::Rgba;

use super::palette::{StatePalette, mix_rgb};
use super::track::DONE_LOOP;
use super::{OrbFamily, OrbState};

pub type V3 = [f64; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turn {
    s: f64,
    c: f64,
}

impl Turn {
    pub const NONE: Self = Self { s: 0., c: 1. };

    pub fn new(angle: f64) -> Self {
        let (s, c) = angle.sin_cos();
        Self { s, c }
    }

    pub fn x(self, p: V3) -> V3 {
        [
            p[0],
            p[1] * self.c - p[2] * self.s,
            p[1] * self.s + p[2] * self.c,
        ]
    }

    pub fn y(self, p: V3) -> V3 {
        [
            p[0] * self.c + p[2] * self.s,
            p[1],
            -p[0] * self.s + p[2] * self.c,
        ]
    }

    pub fn z(self, p: V3) -> V3 {
        [
            p[0] * self.c - p[1] * self.s,
            p[0] * self.s + p[1] * self.c,
            p[2],
        ]
    }

    fn then(self, step: Self) -> Self {
        Self {
            s: self.s * step.c + self.c * step.s,
            c: self.c * step.c - self.s * step.s,
        }
    }
}

pub fn add(p: V3, q: V3) -> V3 {
    [p[0] + q[0], p[1] + q[1], p[2] + q[2]]
}

pub fn mul(p: V3, k: f64) -> V3 {
    [p[0] * k, p[1] * k, p[2] * k]
}

pub fn mix(p: V3, q: V3, f: f64) -> V3 {
    [
        p[0] + (q[0] - p[0]) * f,
        p[1] + (q[1] - p[1]) * f,
        p[2] + (q[2] - p[2]) * f,
    ]
}

pub fn dist(p: V3, q: V3) -> f64 {
    ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
}

pub fn ease(x: f64) -> f64 {
    x * x * (3. - 2. * x)
}

pub fn clamp01(x: f64) -> f64 {
    x.clamp(0., 1.)
}

pub fn frac(x: f64) -> f64 {
    x - x.floor()
}

fn fib(i: usize, n: usize) -> V3 {
    let y = 1. - (2. * (i as f64 + 0.5)) / n as f64;
    let r = (1. - y * y).sqrt();
    let a = i as f64 * 2.399963;
    [r * a.cos(), y, r * a.sin()]
}

const FIB_MAX: usize = 100;

static FIB: [OnceLock<Box<[V3]>>; FIB_MAX + 1] = [const { OnceLock::new() }; FIB_MAX + 1];

pub fn fib_points(n: usize) -> &'static [V3] {
    FIB[n].get_or_init(|| (0..n).map(|i| fib(i, n)).collect())
}

pub fn pulse(t: f64, amount: f64, rate: f64) -> f64 {
    1. + amount * (t * rate).sin()
}

pub fn breath(t: f64) -> f64 {
    pulse(t, 0.035, 1.5)
}

pub fn wrap(a: f64) -> f64 {
    a.sin().atan2(a.cos())
}

pub fn hover(t: f64) -> f64 {
    0.55 + 0.11 * (t * 1.1).sin()
}

pub fn turn(t: f64) -> f64 {
    const CYCLE: f64 = 3.6;
    (t / CYCLE).floor() + ease(clamp01(t.rem_euclid(CYCLE) / 1.7))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sweep {
    pub at: f64,
    pub heading: f64,
}

pub fn back_and_forth(x: f64) -> Sweep {
    let u = x.rem_euclid(2.);
    let (leg, direction) = if u < 1. { (u, 1.) } else { (2. - u, -1.) };
    Sweep {
        at: ease(leg),
        heading: direction * 4. * leg * (1. - leg),
    }
}

pub fn gap_of(t: f64) -> f64 {
    0.08 + 0.2 * (0.5 + 0.5 * (t * 0.85).sin())
}

pub fn gap_signal(gap: f64) -> f64 {
    1. - (gap - 0.08) / 0.2
}

pub fn sway(t: f64, amount: f64, rate: f64) -> f64 {
    (t * rate).sin() * amount
}

pub const IDLE_CYCLE: f64 = 10.;

fn rest_phase(t: f64) -> f64 {
    t * std::f64::consts::TAU / IDLE_CYCLE
}

pub fn rest(t: f64) -> f64 {
    1. + 0.035 * rest_phase(t).sin()
}

pub fn rest_yaw(t: f64) -> f64 {
    0.6 + 0.16 * (rest_phase(t) - 1.2).sin()
}

pub fn fading(age: f64, decay: f64) -> f64 {
    let end = (-decay * DONE_LOOP).exp();
    (((-decay * age).exp() - end) / (1. - end)).max(0.)
}

pub fn kick(age: f64, decay: f64, rate: f64) -> f64 {
    let crest = (rate / decay).atan() / rate;
    let height = (-decay * crest).exp() * (rate * crest).sin();
    fading(age, decay) * (rate * age).sin() / height
}

pub fn settle(age: f64) -> f64 {
    kick(age, 3.2, 7.)
}

pub const SWEEP_EDGE: f64 = 0.1;

pub fn faded_ends(f: f64, edge: f64) -> f64 {
    clamp01(f.min(1. - f) / edge)
}

pub const MAX_VERTICES: usize = 12;

pub type Vertices = [V3; MAX_VERTICES];

pub struct Solid {
    pub v: Vec<V3>,
    pub e: Vec<(usize, usize)>,
}

fn solid(raw: &[V3]) -> Solid {
    let v: Vec<V3> = raw
        .iter()
        .map(|p| mul(*p, 1. / dist(*p, [0.; 3])))
        .collect();
    let mut shortest = f64::INFINITY;
    for i in 0..v.len() {
        for j in i + 1..v.len() {
            shortest = shortest.min(dist(v[i], v[j]));
        }
    }
    let mut e = Vec::new();
    for i in 0..v.len() {
        for j in i + 1..v.len() {
            if dist(v[i], v[j]) < shortest * 1.05 {
                e.push((i, j));
            }
        }
    }
    Solid { v, e }
}

pub static TETRA: LazyLock<Solid> =
    LazyLock::new(|| solid(&[[1., 1., 1.], [1., -1., -1.], [-1., 1., -1.], [-1., -1., 1.]]));

pub static CUBE: LazyLock<Solid> = LazyLock::new(|| {
    solid(&[
        [-1., -1., -1.],
        [-1., -1., 1.],
        [-1., 1., 1.],
        [-1., 1., -1.],
        [1., 1., -1.],
        [1., 1., 1.],
        [1., -1., 1.],
        [1., -1., -1.],
    ])
});

pub static OCTA: LazyLock<Solid> = LazyLock::new(|| {
    solid(&[
        [0., 1., 0.],
        [1., 0., 0.],
        [0., 0., 1.],
        [-1., 0., 0.],
        [0., 0., -1.],
        [0., -1., 0.],
    ])
});

pub static ICOSA: LazyLock<Solid> = LazyLock::new(|| {
    solid(&[
        [0., 1., PHI],
        [0., -1., PHI],
        [0., 1., -PHI],
        [0., -1., -PHI],
        [1., PHI, 0.],
        [-1., PHI, 0.],
        [1., -PHI, 0.],
        [-1., -PHI, 0.],
        [PHI, 0., 1.],
        [-PHI, 0., 1.],
        [PHI, 0., -1.],
        [-PHI, 0., -1.],
    ])
});

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dot {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub r: f64,
    pub a: f64,
    pub ink: Rgba,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub z: f64,
    pub w: f64,
    pub a: f64,
    pub ink: Rgba,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tri {
    pub p: [[f64; 2]; 3],
    pub z: f64,
    pub a: f64,
    pub ink: Rgba,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prims {
    pub size: f64,
    pub dots: Vec<Dot>,
    pub strokes: Vec<Stroke>,
    pub tris: Vec<Tri>,
}

impl Prims {
    pub fn len(&self) -> usize {
        self.dots.len() + self.strokes.len() + self.tris.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PenScale {
    pub k: f64,
    pub radius: f64,
    pub unit: f64,
    pub weight: f64,
}

struct Optics {
    reach: f64,
    weight: &'static [(f64, f64)],
}

const OUTLINE_WEIGHT: &[(f64, f64)] = &[(20., 1.), (40., 1.35), (64., 1.75)];

fn optics(family: OrbFamily) -> Optics {
    match family {
        OrbFamily::Dots | OrbFamily::Matrix => Optics {
            reach: 1.,
            weight: &[(20., 1.), (64., 1.)],
        },
        OrbFamily::Rings => Optics {
            reach: 1.15,
            weight: OUTLINE_WEIGHT,
        },
        OrbFamily::Lattice => Optics {
            reach: 1.06,
            weight: OUTLINE_WEIGHT,
        },
    }
}

fn weight_at(stops: &[(f64, f64)], size: f64) -> f64 {
    if size <= stops[0].0 {
        return stops[0].1;
    }
    for pair in stops.windows(2) {
        let ((s0, w0), (s1, w1)) = (pair[0], pair[1]);
        if size <= s1 {
            return w0 + (w1 - w0) * (size - s0) / (s1 - s0);
        }
    }
    stops[stops.len() - 1].1
}

const STEADY_DEPTH: f64 = 0.5;

fn k_at(size: f64) -> f64 {
    (size / 56.).clamp(0.3, 1.)
}

pub fn pen_scale(family: OrbFamily, size: f64) -> PenScale {
    let optics = optics(family);
    let weight = weight_at(optics.weight, size);
    PenScale {
        k: k_at(size),
        radius: size / 2. * 0.82 * optics.reach,
        unit: 0.9 * (size / 20.).powf(0.6) * weight,
        weight,
    }
}

fn pixel_k(size: f64) -> f64 {
    if size <= 16. {
        0.2
    } else if size <= 24. {
        0.33
    } else {
        (size / 62.).clamp(0.3, 1.)
    }
}

fn pixel_ring_scale(size: f64) -> f64 {
    if size <= 16. {
        0.4
    } else if size <= 24. {
        0.5
    } else if size <= 40. {
        0.8
    } else {
        1.
    }
}

fn pixel_dot_diameter(size: f64) -> f64 {
    if size <= 16. {
        1.75
    } else if size <= 24. {
        2.1
    } else if size <= 40. {
        3.
    } else {
        size / 12.
    }
}

fn pixel_stroke_width(size: f64) -> f64 {
    if size <= 24. {
        1.
    } else if size <= 40. {
        1.5
    } else {
        size / 24.
    }
}

pub fn snap(x: f64) -> f64 {
    let whole = x.floor();
    whole + ease(clamp01((x - whole - 0.4) * 5.))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Nib {
    #[default]
    Soft,
    Pixel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DotKind {
    Depth,
    Steady,
    Mark,
}

struct RawDot {
    p: V3,
    r: f64,
    a: f64,
    d: f64,
    kind: DotKind,
}

struct RawLine {
    p: V3,
    q: V3,
    a: f64,
    w: f64,
    d: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ink {
    pub ink: Rgba,
    pub ground: Rgba,
}

const STROKE_TINT_LEVELS: f64 = 32.;
const PIXEL_INVISIBLE: f64 = 0.02;

fn tint(ground: Rgba, ink: Rgba, f: f64) -> Rgba {
    let f = f as f32;
    Rgba {
        r: ground.r + (ink.r - ground.r) * f,
        g: ground.g + (ink.g - ground.g) * f,
        b: ground.b + (ink.b - ground.b) * f,
        a: ink.a,
    }
}

pub struct Pen {
    pub k: f64,
    pub size: f64,
    pub zk: f64,
    pub row: bool,
    pub large: bool,
    pub line_scale: f64,
    nib: Nib,
    ring_scale: f64,
    yaw: Turn,
    tilt: Turn,
    dots: Vec<RawDot>,
    lines: Vec<RawLine>,
}

fn active_light(state: OrbState) -> bool {
    matches!(
        state,
        OrbState::Working
            | OrbState::Thinking
            | OrbState::Writing
            | OrbState::Reading
            | OrbState::Exploring
            | OrbState::Editing
            | OrbState::Running
            | OrbState::Web
            | OrbState::Tool
            | OrbState::Agents
            | OrbState::Background
            | OrbState::BackgroundCommand
            | OrbState::Compacting
            | OrbState::Sending
            | OrbState::Updating
            | OrbState::Retry
    )
}

fn glint_energy(dot: &RawDot, index: usize, t: f64) -> f64 {
    let i = index as f64;
    let phase = i * 2.4 + t * (1.9 + 0.63 * (i * 17.).sin());
    0.48 * phase.sin() + 0.34 * dot.p[2] + 0.18 * dot.r + 0.6 * dot.a
}

fn dot_channel_color(palette: StatePalette, kind: DotKind, depth: f64) -> Rgba {
    if kind == DotKind::Mark {
        palette.shine
    } else {
        palette.at(depth)
    }
}

fn dot_spark(dot: &RawDot, index: usize, glint_t: Option<f64>, peak: Option<f64>) -> f64 {
    match (glint_t, peak) {
        (Some(t), Some(peak)) => {
            let energy = glint_energy(dot, index, t);
            ease(clamp01(1. - (peak - energy) * 5.)) * clamp01(dot.a * 1.4)
        }
        _ => 0.,
    }
}

fn dot_scale(_family: OrbFamily, _kind: DotKind) -> f64 {
    1.
}

impl Pen {
    pub fn new(nib: Nib, size: f64) -> Self {
        let mut pen = Self {
            k: 0.,
            size: 0.,
            zk: 1.,
            row: false,
            large: false,
            line_scale: 1.,
            nib,
            ring_scale: 1.,
            yaw: Turn::NONE,
            tilt: Turn::NONE,
            dots: Vec::new(),
            lines: Vec::new(),
        };
        pen.reset(nib, size, false);
        pen
    }

    pub fn reset(&mut self, nib: Nib, size: f64, row: bool) {
        self.nib = nib;
        self.size = size;
        self.row = row;
        self.large = !row && size >= 28.;
        self.line_scale = 1.;
        (self.k, self.ring_scale) = match nib {
            Nib::Soft => (k_at(size), if size <= 24. { 0.62 } else { 1. }),
            Nib::Pixel => (pixel_k(size), pixel_ring_scale(size)),
        };
        self.zk = 1.;
        self.yaw = Turn::NONE;
        self.tilt = Turn::NONE;
        self.dots.clear();
        self.lines.clear();
    }

    pub fn n(&self, base: f64, min: usize) -> usize {
        min.max((base * self.k).round() as usize)
    }

    pub fn cam(&mut self, yaw: f64, tilt: f64) {
        self.yaw = Turn::new(yaw);
        self.tilt = Turn::new(tilt);
    }

    fn project(&self, p: V3) -> V3 {
        self.tilt.x(self.yaw.y(p))
    }

    fn depth(&self, z: f64) -> f64 {
        clamp01(0.5 + z * self.zk * 0.5)
    }

    fn push_dot(&mut self, p: V3, r: f64, a: f64, kind: DotKind) {
        let p = self.project(p);
        let d = self.depth(p[2]);
        self.dots.push(RawDot { p, r, a, d, kind });
    }

    pub fn dot(&mut self, p: V3, r: f64, a: f64) {
        self.push_dot(p, r, a, DotKind::Depth);
    }

    #[cfg(test)]
    pub fn steady_dot(&mut self, p: V3, r: f64, a: f64) {
        self.push_dot(p, r, a, DotKind::Steady);
    }

    pub fn mark(&mut self, p: V3, r: f64, a: f64) {
        self.push_dot(p, r, a, DotKind::Mark);
    }

    pub fn line(&mut self, p: V3, q: V3, a: f64, w: f64) {
        let (p, q) = (self.project(p), self.project(q));
        self.push_line(p, q, a, w);
    }

    fn push_line(&mut self, p: V3, q: V3, a: f64, w: f64) {
        let d = self.depth((p[2] + q[2]) / 2.);
        let w = w * self.line_scale;
        self.lines.push(RawLine { p, q, a, w, d });
    }

    fn ring_steps(&self, count: f64) -> usize {
        8.max((count * self.ring_scale).round() as usize)
    }

    fn ring_point(r: f64, at: Turn) -> V3 {
        [at.c * r, 0., at.s * r]
    }

    pub fn ring_line(
        &mut self,
        ring: Ring,
        transform: impl Fn(V3) -> V3,
        a: f64,
        alpha_of: impl Fn(f64) -> f64,
    ) {
        let n = self.ring_steps(ring.count);
        let step = Turn::new(ring.len / n as f64);
        let mut at = Turn::new(ring.from);
        let mut previous = transform(Self::ring_point(ring.r, at));
        for i in 1..=n {
            at = at.then(step);
            let next = transform(Self::ring_point(ring.r, at));
            self.line(previous, next, a * alpha_of((i - 1) as f64 / n as f64), 1.);
            previous = next;
        }
    }

    #[cfg(test)]
    pub fn ring_dots(&mut self, ring: Ring, a: f64, r: f64) {
        let n = self.ring_steps(ring.count);
        let step = Turn::new(ring.len / n as f64);
        let mut at = Turn::new(ring.from);
        for i in 0..=n {
            if i > 0 {
                at = at.then(step);
            }
            self.dot(Self::ring_point(ring.r, at), r, a);
        }
    }

    pub fn solid(&mut self, s: &Solid, transform: impl Fn(V3) -> V3, a: f64, vr: f64) -> Vertices {
        let mut placed = [[0.; 3]; MAX_VERTICES];
        let mut projected = [[0.; 3]; MAX_VERTICES];
        for ((slot, at), p) in projected.iter_mut().zip(placed.iter_mut()).zip(&s.v) {
            *at = transform(*p);
            *slot = self.project(*at);
        }
        let projected = &projected[..s.v.len()];
        for (i, j) in &s.e {
            self.push_line(projected[*i], projected[*j], a * 0.6, 0.85);
        }
        for p in projected {
            let d = self.depth(p[2]);
            self.dots.push(RawDot {
                p: *p,
                r: vr,
                a,
                d,
                kind: DotKind::Depth,
            });
        }
        placed
    }

    pub fn edges(&mut self, v: &[V3], e: &[(usize, usize)], a: f64) {
        for (i, j) in e {
            self.line(v[*i], v[*j], a * 0.6, 0.85);
        }
    }

    pub fn extent(&self) -> f64 {
        let reach = |p: &V3| p[0].hypot(p[1]);
        let dots = self.dots.iter().map(|dot| reach(&dot.p));
        let lines = self
            .lines
            .iter()
            .flat_map(|line| [reach(&line.p), reach(&line.q)]);
        dots.chain(lines).fold(0., f64::max)
    }

    pub fn resolve_into(&self, family: OrbFamily, ink: Ink, radius: f64, out: &mut Prims) {
        let palette = StatePalette {
            main: ink.ink,
            accent: ink.ink,
            depth: ink.ink,
            shine: ink.ink,
            guide: ink.ink,
        };
        self.resolve_with_palette(family, palette, ink.ground, None, radius, out);
    }

    pub fn resolve_with_palette(
        &self,
        family: OrbFamily,
        palette: StatePalette,
        ground: Rgba,
        glint: Option<(OrbState, f64)>,
        radius: f64,
        out: &mut Prims,
    ) {
        out.size = self.size;
        out.strokes.clear();
        out.dots.clear();
        out.tris.clear();
        let glint_t = glint.and_then(|(state, t)| {
            (family == OrbFamily::Dots
                && active_light(state)
                && !self.dots.iter().any(|dot| dot.kind == DotKind::Mark))
            .then_some(t)
        });
        match self.nib {
            Nib::Soft => self.resolve_soft(family, palette, glint_t, radius, out),
            Nib::Pixel => self.resolve_pixel(family, palette, ground, glint_t, radius, out),
        }
    }

    fn peak_glint(&self, t: f64) -> f64 {
        self.dots
            .iter()
            .enumerate()
            .map(|(i, dot)| glint_energy(dot, i, t))
            .fold(f64::NEG_INFINITY, f64::max)
    }

    fn resolve_soft(
        &self,
        family: OrbFamily,
        palette: StatePalette,
        glint_t: Option<f64>,
        radius: f64,
        out: &mut Prims,
    ) {
        let c = self.size / 2.;
        let unit = pen_scale(family, self.size).unit;
        let peak = glint_t.map(|t| self.peak_glint(t));
        out.strokes.reserve(self.lines.len());
        out.strokes.extend(self.lines.iter().map(|line| Stroke {
            x1: c + line.p[0] * radius,
            y1: c - line.p[1] * radius,
            x2: c + line.q[0] * radius,
            y2: c - line.q[1] * radius,
            z: (line.p[2] + line.q[2]) / 2.,
            w: (unit * 0.62 * line.w * (0.75 + 0.45 * line.d)).max(0.8),
            a: clamp01(line.a * (0.3 + 0.7 * line.d)),
            ink: palette.at(line.d),
        }));
        out.dots.reserve(self.dots.len());
        out.dots
            .extend(self.dots.iter().enumerate().map(|(i, dot)| {
                let size_depth = if dot.kind == DotKind::Steady {
                    STEADY_DEPTH
                } else {
                    dot.d
                };
                let base_ink = dot_channel_color(palette, dot.kind, dot.d);
                let spark = dot_spark(dot, i, glint_t, peak);
                let ink = if spark > 0. {
                    mix_rgb(base_ink, palette.shine, spark)
                } else {
                    base_ink
                };
                let r = (unit * (0.5 + 0.8 * size_depth) * dot.r * dot_scale(family, dot.kind))
                    .max(unit * 1.08 * spark)
                    .max(0.45);
                Dot {
                    x: c + dot.p[0] * radius,
                    y: c - dot.p[1] * radius,
                    z: dot.p[2],
                    r,
                    a: clamp01(dot.a * (0.32 + 0.68 * dot.d)),
                    ink,
                }
            }));
    }

    fn resolve_pixel(
        &self,
        family: OrbFamily,
        palette: StatePalette,
        ground: Rgba,
        glint_t: Option<f64>,
        radius: f64,
        out: &mut Prims,
    ) {
        let (size, c) = (self.size, self.size / 2.);
        let (diameter, width) = (pixel_dot_diameter(size), pixel_stroke_width(size));
        let widest = size * 0.3;
        let unseen = PIXEL_INVISIBLE / f64::from(palette.main.a.max(1e-6));
        let peak = glint_t.map(|t| self.peak_glint(t));
        out.strokes.reserve(self.lines.len());
        for line in &self.lines {
            let vis = clamp01(line.a / 0.25);
            if vis < unseen {
                continue;
            }
            let f = (0.4 + 0.6 * line.d) * (0.45 + 0.55 * clamp01(line.a));
            let f = (f * STROKE_TINT_LEVELS).round() / STROKE_TINT_LEVELS;
            out.strokes.push(Stroke {
                x1: c + line.p[0] * radius,
                y1: c - line.p[1] * radius,
                x2: c + line.q[0] * radius,
                y2: c - line.q[1] * radius,
                z: (line.p[2] + line.q[2]) / 2.,
                w: snap((width * line.w * (0.75 + 0.5 * line.d)).max(1.)),
                a: vis,
                ink: tint(ground, palette.at(line.d), f),
            });
        }
        out.dots.reserve(self.dots.len());
        for (i, dot) in self.dots.iter().enumerate() {
            let vis = clamp01(dot.a / 0.25);
            if vis < unseen {
                continue;
            }
            let (near, size_depth) = match dot.kind {
                DotKind::Mark => (0.94 + 0.06 * dot.d, dot.d),
                DotKind::Depth => (0.36 + 0.64 * dot.d, dot.d),
                DotKind::Steady => (0.36 + 0.64 * dot.d, STEADY_DEPTH),
            };
            let base = dot_channel_color(palette, dot.kind, dot.d);
            let lit = tint(ground, base, near * (0.45 + 0.55 * clamp01(dot.a)));
            let spark = dot_spark(dot, i, glint_t, peak);
            let ink = if spark > 0. {
                mix_rgb(lit, palette.shine, spark)
            } else {
                lit
            };
            let across =
                snap(diameter * dot.r * dot_scale(family, dot.kind) * (0.55 + 0.6 * size_depth))
                    .max(diameter * 1.08 * spark)
                    .clamp(1., widest);
            out.dots.push(Dot {
                x: c + dot.p[0] * radius,
                y: c - dot.p[1] * radius,
                z: dot.p[2],
                r: across / 2.,
                a: vis,
                ink,
            });
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Ring {
    pub r: f64,
    pub count: f64,
    pub from: f64,
    pub len: f64,
}

impl Ring {
    pub fn full(r: f64, count: f64) -> Self {
        Self {
            r,
            count,
            from: 0.,
            len: std::f64::consts::TAU,
        }
    }

    pub fn arc(r: f64, count: f64, from: f64, len: f64) -> Self {
        Self {
            r,
            count,
            from,
            len,
        }
    }
}

pub const ROW_LINE_SCALE: f64 = 2.2;

#[cfg(test)]
pub const COMET_TRAIL_STEP: f64 = 0.4;
#[cfg(test)]
pub const COMET_TRAIL_DOT: f64 = 0.7;
#[cfg(test)]
pub const COMET_MOST_DOTS: usize = 4;

#[cfg(test)]
pub fn comet(pen: &mut Pen, at: impl Fn(f64) -> V3, steps: usize, r0: f64) {
    let steps = steps.min(COMET_MOST_DOTS);
    pen.steady_dot(at(0.), r0, 1.);
    for j in 1..steps {
        let j = j as f64;
        pen.steady_dot(
            at(j * COMET_TRAIL_STEP),
            COMET_TRAIL_DOT,
            0.8 * (1. - j / steps as f64),
        );
    }
}

pub fn grains(pen: &mut Pen, t: f64) {
    let count = if pen.row { 2 } else { 3 };
    for j in 0..count {
        let f = frac(t * 0.22 + j as f64 / f64::from(count));
        pen.mark([0., -f * 0.75, 0.], 1.05, (std::f64::consts::PI * f).sin());
    }
}

#[cfg(test)]
pub fn orbit_ring(t: f64, back: f64, speed: f64, lag: f64, r: f64) -> V3 {
    let a = t * speed - back * lag;
    [a.cos() * r, 0., a.sin() * r]
}

#[cfg(test)]
#[path = "pen_tests.rs"]
mod tests;
