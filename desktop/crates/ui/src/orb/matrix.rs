use std::f64::consts::{PI, SQRT_2, TAU};
use std::sync::LazyLock;

use super::matrix_collection;
use super::palette::Inks;
use super::pen::{Dot, Prims, clamp01, frac};
use super::{OrbFamily, OrbMotion, OrbState, OrbTier};

pub const FEED_GRID_FROM: f64 = 24.;
const ROW_GRID: usize = 5;
const FEED_GRID: usize = 7;
const CELLS: usize = FEED_GRID * FEED_GRID;
const PAD: f64 = 0.04;
const ROW_DOT: f64 = 0.4;
const FEED_DOT: f64 = 0.37;
const ROW_OFF: f64 = 0.1;
const FEED_OFF: f64 = 0.12;
const LIT_FLOOR: f64 = 0.16;
const UNLIT: f64 = 0.03;
const HALT_DIM: f64 = 0.7;

const PERIMETER_5: [(f64, f64); 16] = [
    (0., 0.),
    (1., 0.),
    (2., 0.),
    (3., 0.),
    (4., 0.),
    (4., 1.),
    (4., 2.),
    (4., 3.),
    (4., 4.),
    (3., 4.),
    (2., 4.),
    (1., 4.),
    (0., 4.),
    (0., 3.),
    (0., 2.),
    (0., 1.),
];

const PERIMETER_7: [(f64, f64); 24] = [
    (0., 0.),
    (1., 0.),
    (2., 0.),
    (3., 0.),
    (4., 0.),
    (5., 0.),
    (6., 0.),
    (6., 1.),
    (6., 2.),
    (6., 3.),
    (6., 4.),
    (6., 5.),
    (6., 6.),
    (5., 6.),
    (4., 6.),
    (3., 6.),
    (2., 6.),
    (1., 6.),
    (0., 6.),
    (0., 5.),
    (0., 4.),
    (0., 3.),
    (0., 2.),
    (0., 1.),
];

const QUESTION_ROW: [(f64, f64); 7] = [
    (0., 1.),
    (1., 0.),
    (2., 0.),
    (3., 0.),
    (4., 1.),
    (3., 2.),
    (2., 2.),
];

const QUESTION_FEED: [(f64, f64); 8] = [
    (1., 1.),
    (2., 0.),
    (3., 0.),
    (4., 0.),
    (5., 1.),
    (5., 2.),
    (4., 3.),
    (3., 4.),
];

const PAUSE_ROW: [&str; 5] = [".....", ".#.#.", ".#.#.", ".#.#.", "....."];
const PAUSE_FEED: [&str; 7] = [
    ".......", "..#.#..", "..#.#..", "..#.#..", "..#.#..", "..#.#..", ".......",
];

const LETTERS: [[&str; 5]; 6] = [
    ["####.", "#...#", "####.", "#..#.", "#...#"],
    ["#####", "#....", "####.", "#....", "#####"],
    [".###.", "#...#", "#####", "#...#", "#...#"],
    [".####", "#....", ".###.", "....#", "####."],
    [".###.", "#...#", "#...#", "#...#", ".###."],
    ["#...#", "#..#.", "###..", "#..#.", "#...#"],
];

const SWAP_ROW: [[&str; 5]; 2] = [
    ["#####", "#...#", "#...#", "#...#", "#####"],
    ["..#..", ".###.", "#####", ".###.", "..#.."],
];

const SWAP_FEED: [[&str; 7]; 2] = [
    [
        "#######", "#.....#", "#.....#", "#.....#", "#.....#", "#.....#", "#######",
    ],
    [
        "...#...", "..###..", ".#####.", "#######", ".#####.", "..###..", "...#...",
    ],
];

const TRACK_SAMPLES: usize = 513;

struct SweepTrack {
    points: [[f64; 2]; TRACK_SAMPLES],
    distance: [f64; TRACK_SAMPLES],
}

impl SweepTrack {
    fn build() -> Self {
        let mut points = [[0.; 2]; TRACK_SAMPLES];
        let mut distance = [0.; TRACK_SAMPLES];
        for (i, point) in points.iter_mut().enumerate() {
            let a = TAU * i as f64 / (TRACK_SAMPLES - 1) as f64;
            *point = [0.94 * (3. * a).sin(), 0.92 * a.cos()];
        }
        for i in 1..TRACK_SAMPLES {
            let [x, y] = points[i];
            let [px, py] = points[i - 1];
            distance[i] = distance[i - 1] + (x - px).hypot(y - py);
        }
        Self { points, distance }
    }

    fn at(&self, phase: f64) -> [f64; 2] {
        let s = frac(phase) * self.distance[TRACK_SAMPLES - 1];
        let (mut lo, mut hi) = (0usize, TRACK_SAMPLES - 1);
        while hi > lo + 1 {
            let mid = (lo + hi) >> 1;
            if self.distance[mid] > s {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let span = self.distance[hi] - self.distance[lo];
        let f = if span > 0. {
            (s - self.distance[lo]) / span
        } else {
            0.
        };
        let a = self.points[lo];
        let b = self.points[hi];
        [a[0] + f * (b[0] - a[0]), a[1] + f * (b[1] - a[1])]
    }
}

static SWEEP_TRACK: LazyLock<SweepTrack> = LazyLock::new(SweepTrack::build);

struct SwapOrders {
    row: [usize; 25],
    feed: [usize; 49],
}

static SWAP_ORDERS: LazyLock<SwapOrders> = LazyLock::new(|| {
    let mut row = [0usize; 25];
    for (i, slot) in row.iter_mut().enumerate() {
        *slot = i;
    }
    row.sort_by(|&a, &b| hash(a as f64 * 13. + 5.).total_cmp(&hash(b as f64 * 13. + 5.)));

    let mut feed = [0usize; 49];
    for (i, slot) in feed.iter_mut().enumerate() {
        *slot = i;
    }
    feed.sort_by(|&a, &b| hash(a as f64 * 13. + 5.).total_cmp(&hash(b as f64 * 13. + 5.)));

    SwapOrders { row, feed }
});

pub fn grid_of(slot: f64) -> usize {
    if slot < FEED_GRID_FROM {
        ROW_GRID
    } else {
        FEED_GRID
    }
}

pub fn grid_for_tier(tier: OrbTier, slot: f64) -> usize {
    match tier {
        OrbTier::Large => FEED_GRID,
        OrbTier::Small | OrbTier::Flat => ROW_GRID,
        OrbTier::Auto => grid_of(slot),
    }
}

fn hash(i: f64) -> f64 {
    frac((i * 127.1 + 311.7).sin() * 43_758.545_3)
}

fn smooth(x: f64) -> f64 {
    x * x * (3. - 2. * x)
}

fn smooth01(x: f64) -> f64 {
    smooth(clamp01(x))
}

fn bump(x: f64, w: f64) -> f64 {
    (-(x / w).powi(2)).exp()
}

fn sweep_phase(cycles: f64) -> f64 {
    0.5 - 0.5 * (PI * cycles).cos()
}

fn perimeter(n: usize) -> &'static [(f64, f64)] {
    if n == ROW_GRID {
        &PERIMETER_5
    } else {
        &PERIMETER_7
    }
}

#[derive(Clone, Copy)]
struct Grid {
    n: usize,
    v: [f64; CELLS],
}

impl Grid {
    fn new(n: usize) -> Self {
        Self { n, v: [0.; CELLS] }
    }

    fn c(&self) -> f64 {
        (self.n as f64 - 1.) / 2.
    }

    fn nf(&self) -> f64 {
        self.n as f64
    }

    fn lines(&self) -> [usize; 3] {
        if self.n == ROW_GRID {
            [0, 2, 4]
        } else {
            [1, 3, 5]
        }
    }

    fn put(&mut self, x: f64, y: f64, v: f64) {
        let peak =
            ((1. - smooth((x - x.round()).abs())) * (1. - smooth((y - y.round()).abs()))).max(1e-6);
        let gain = 1. + smooth01((v - 0.95) / 0.23) * (1. / peak - 1.);
        let j_min = y.floor() as isize;
        let j_max = y.ceil() as isize;
        let i_min = x.floor() as isize;
        let i_max = x.ceil() as isize;
        let n = self.n as isize;
        for j in j_min..=j_max {
            if j < 0 || j >= n {
                continue;
            }
            let wy = 1. - smooth((y - j as f64).abs());
            for i in i_min..=i_max {
                if i < 0 || i >= n {
                    continue;
                }
                let wx = 1. - smooth((x - i as f64).abs());
                let k = j as usize * self.n + i as usize;
                let value = v * gain * wx * wy;
                if value > self.v[k] {
                    self.v[k] = value;
                }
            }
        }
    }

    fn light(&mut self, x: f64, y: f64, power: f64) {
        let nearest = (x - x.round()).powi(2) + (y - y.round()).powi(2);
        let head = smooth01((power - 0.95) / 0.3);
        let j_min = (y.floor() as isize - 1).max(0) as usize;
        let j_max = ((y + 1.5).floor() as isize).min(self.n as isize - 1);
        let i_min = (x.floor() as isize - 1).max(0) as usize;
        let i_max = ((x + 1.5).floor() as isize).min(self.n as isize - 1);
        if j_max < j_min as isize || i_max < i_min as isize {
            return;
        }
        for j in j_min..=j_max as usize {
            for i in i_min..=i_max as usize {
                let d = (x - i as f64).powi(2) + (y - j as f64).powi(2);
                let k = j * self.n + i;
                let value = power * (-1.78 * (d - head * nearest)).exp();
                if value > self.v[k] {
                    self.v[k] = value;
                }
            }
        }
    }

    fn rows(&mut self, rows: &[&str], v: f64) {
        for (y, row) in rows.iter().enumerate() {
            for (x, cell) in row.bytes().enumerate() {
                if cell == b'#' {
                    self.put(x as f64, y as f64, v);
                }
            }
        }
    }
}

fn sparkle(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    for i in 0..n * n {
        let idx = i as f64;
        let wave = (t * (1.5 + hash(idx + 40.) * 2.4) + hash(idx) * TAU).sin();
        g.v[i] = wave.max(0.).powi(7) * 1.2;
    }
    g
}

fn wave(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    let c = g.c();
    for x in 0..n {
        let xf = x as f64;
        let head = if x == n - 1 { 1.15 } else { 0.85 };
        g.put(xf, c + c * 0.8 * (t * 3. - xf * 0.9).sin(), head);
        g.put(xf, c + c * 0.8 * ((t - 0.12) * 3. - xf * 0.9).sin(), 0.3);
    }
    g
}

fn lit_letter(letter: &[&str; 5], x: usize, y: usize) -> f64 {
    if letter[y].as_bytes()[x] == b'#' {
        1.
    } else {
        0.
    }
}

fn letters(n: usize, t: f64) -> Grid {
    if n == ROW_GRID {
        return wave(n, t);
    }
    let mut g = Grid::new(n);
    let per = 0.7;
    let k = (t / per).floor().rem_euclid(LETTERS.len() as f64) as usize;
    let f = frac(t / per);
    let cur = &LETTERS[k];
    let next = &LETTERS[(k + 1) % LETTERS.len()];
    for y in 0..5 {
        for x in 0..5 {
            let h = hash((y * 5 + x) as f64);
            let swap = smooth01((f - 0.42 - 0.24 * h) / 0.34);
            let lit = lit_letter(cur, x, y) * (1. - swap) + lit_letter(next, x, y) * swap;
            let gleam = (t * 3.4 + TAU * h).sin().max(0.).powi(12);
            g.put((x + 1) as f64, (y + 1) as f64, lit * (0.8 + 0.44 * gleam));
        }
    }
    g
}

fn explore_sweep(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    let c = g.c();
    let phase = t / 5.2;
    for j in 0..=12 {
        let [x, y] = SWEEP_TRACK.at(phase - f64::from(j) * 0.009);
        let power = 1.34 * (1. - f64::from(j) / 13.).powf(1.7);
        g.light(c + c * x, c + c * y, power);
    }
    g
}

fn editing(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    let lines = g.lines();
    let row = lines[1];
    for &y in &lines {
        let limit = n - if y == lines[2] { 2 } else { 0 };
        for x in 0..limit {
            g.put(x as f64, y as f64, 0.22);
        }
    }
    let b = 1. + sweep_phase(t / 1.65) * (n - 2) as f64;
    for x in 1..n {
        g.put(
            x as f64,
            row as f64,
            0.22 + 0.63 * smooth01(b - x as f64 + 0.5),
        );
    }
    g.put(b, row as f64, 1. + 0.2 * (t * 9.).sin());
    g
}

fn terminal(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    let step = (t / 0.32).floor();
    let f = smooth(frac(t / 0.32));
    let width = |i: f64| 1 + (hash(i * 3.7) * (n - 2) as f64).floor() as usize;
    for y in 0..n - 1 {
        let a = width(step + y as f64);
        let b = width(step + y as f64 + 1.);
        let shade = if y == n - 2 {
            0.75
        } else {
            0.22 + 0.3 * y as f64 / (n - 2) as f64
        };
        for x in 0..a.max(b) {
            let mix = if x < a { 1. - f } else { 0. } + if x < b { f } else { 0. };
            g.put(x as f64, y as f64, mix * shade);
        }
    }
    let last = (n - 1) as f64;
    g.put(0., last, 0.95);
    g.put(2., last, 0.58 + 0.57 * (t * 7.).sin());
    g
}

fn globe(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    let c = g.c();
    let rx = (c * (t * 1.4).cos().abs()).max(0.2);
    for y in 0..n {
        for x in 0..n {
            let (xf, yf) = (x as f64, y as f64);
            if ((xf - c).hypot(yf - c) - c).abs() < 0.55 {
                g.put(xf, yf, 0.4);
            }
        }
    }
    for x in 0..n {
        if (x as f64 - c).abs() < c {
            g.put(x as f64, c, 0.35);
        }
    }
    for y in 0..n {
        let yf = y as f64;
        let w = rx * (1. - ((yf - c) / c).powi(2)).max(0.).sqrt();
        g.put(c + w, yf, 0.95);
        g.put(c - w, yf, 0.95);
    }
    g.put(c + c * (t * 1.4).cos(), c, 1.2);
    g
}

fn spokes(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    let c = g.c();
    let a = t * 2.2;
    let steps = c.round() as usize;
    for k in 0..4 {
        let angle = a + f64::from(k) * TAU / 4.;
        for step in 1..=steps {
            let r = step as f64;
            let v = if step == steps {
                1. + 0.22 * angle.cos()
            } else {
                0.75
            };
            g.put(c + angle.cos() * r, c + angle.sin() * r, v);
        }
    }
    g.put(c, c, 0.6);
    g
}

fn rise(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    let c = g.c();
    let nf = g.nf();
    let y = nf - frac(t / 1.35) * (nf + 3.);
    for x in [c - 1., c, c + 1.] {
        g.put(x, nf - 1., 0.55);
    }
    g.put(c, y, 1.2);
    g.put(c, y + 1., 0.6);
    g.put(c, y + 2., 0.3);
    g
}

fn enhanced_rocket(n: usize, t: f64) -> Grid {
    let mut g = rise(n, t);
    let c = g.c();
    let ci = c as isize;
    let nf = g.nf();
    let y = nf - frac(t / 1.35) * (nf + 3.);
    let ignition = bump((y - nf + 1.).abs().min(y + 4.), 1.3);
    for row in 0..n {
        let behind = row as f64 - y;
        let wake = (if n == ROW_GRID { 0.56 } else { 0.48 }) * bump(behind - 1.15, 0.96)
            + 0.17 * bump(behind, 0.67);
        let plume = 0.28 * bump(behind - 2.05, 0.8) * smooth01(3. - behind);
        for sign in [-1_isize, 1] {
            let side_x = ci + sign;
            if side_x >= 0 && side_x < n as isize {
                let side = row * n + side_x as usize;
                g.v[side] = g.v[side].max(wake);
            }
            let outer_x = ci + 2 * sign;
            if outer_x >= 0 && outer_x < n as isize {
                let outer = row * n + outer_x as usize;
                g.v[outer] = plume;
            }
        }
    }
    let pad = (n - 1) * n;
    for dx in -1_isize..=1 {
        let idx = pad + (ci + dx) as usize;
        g.v[idx] = g.v[idx].max(0.55 + ignition * 0.28);
    }
    g
}

fn enhanced_chase(n: usize, t: f64, command: bool) -> Grid {
    let mut g = Grid::new(n);
    let c = g.c();
    let path = perimeter(n);
    let len = path.len() as f64;
    let head = frac(t / 2.4) * len;
    for (i, &(x, y)) in path.iter().enumerate() {
        let lag = frac((head - i as f64) / len) * len;
        let distance = lag.min(len - lag);
        let front = 1.22 * bump((distance - 0.38).max(0.), 0.66);
        let trail = 0.79 * (1. - smooth01(lag / (n as f64 - 0.5)));
        let power = front.max(trail);
        g.put(x, y, power);
        let inside_x = if x == 0. || x == (n - 1) as f64 {
            (c - x).signum()
        } else {
            0.
        };
        let inside_y = if y == 0. || y == (n - 1) as f64 {
            (c - y).signum()
        } else {
            0.
        };
        g.put(x + inside_x, y + inside_y, 0.39 * power);
    }
    if command {
        g.put(c - 1., c, 0.65);
        g.put(c + 1., c, 0.62 + 0.39 * (t * 5.).sin());
    } else {
        g.put(c, c, 0.4);
    }
    g
}

fn swap(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    let row = n == ROW_GRID;
    let (old, next, order): (&[&str], &[&str], &[usize]) = if row {
        (&SWAP_ROW[0], &SWAP_ROW[1], &SWAP_ORDERS.row)
    } else {
        (&SWAP_FEED[0], &SWAP_FEED[1], &SWAP_ORDERS.feed)
    };
    let count = (n * n) as f64;
    let cyc = t.rem_euclid(3.4);
    let half = 1.7;
    let (from, to, loc) = if cyc < half {
        (old, next, cyc)
    } else {
        (next, old, cyc - half)
    };
    for (rank, &cell) in order.iter().enumerate() {
        let (x, y) = (cell % n, cell / n);
        let lit_from = from[y].as_bytes()[x] == b'#';
        let lit_to = to[y].as_bytes()[x] == b'#';
        if !lit_from && !lit_to {
            continue;
        }
        let d = loc - (rank as f64 / count) * 1.1;
        let f = smooth01(d / 0.24);
        let base = if lit_from { 1. - f } else { 0. } + if lit_to { f } else { 0. };
        let flash = if lit_from && lit_to { 0.38 } else { 0.79 } * (PI * f).sin();
        g.put(x as f64, y as f64, 0.82 * base + flash);
    }
    g
}

fn diamond(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    let c = g.c();
    let r = frac(t / 1.5) * (c + 3.) - 1.5;
    for y in 0..n {
        for x in 0..n {
            let dx = (x as f64 - c).abs();
            let dy = (y as f64 - c).abs();
            let m = dx + dy;
            if m <= c {
                let tip = dx == 0. || dy == 0.;
                g.put(
                    x as f64,
                    y as f64,
                    if tip { 1.2 } else { 0.85 } * bump(m - r, 0.63),
                );
            }
        }
    }
    g.put(c, c, 0.22);
    g
}

fn drawq(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    let at = frac((t + 1.4) / 3.4) * 3.4;
    let (curve, dot): (&[(f64, f64)], (f64, f64)) = if n == ROW_GRID {
        (&QUESTION_ROW, (2., 4.))
    } else {
        (&QUESTION_FEED, (3., 6.))
    };
    let fade = if at > 3. { 1. - (at - 3.) / 0.4 } else { 1. };
    let drawn = (curve.len() as f64).min((at / 0.8) * curve.len() as f64);
    for (i, &(x, y)) in curve.iter().enumerate() {
        let idx = i as f64;
        g.put(
            x,
            y,
            smooth01(drawn - idx) * (0.85 + 0.35 * bump(drawn - idx - 1., 0.65)) * fade,
        );
    }
    if at > 0.85 {
        let f = ((at - 0.85) / 0.5).min(1.);
        let fall = if f < 0.6 {
            (f / 0.6).powi(2)
        } else {
            1. - 0.35 * (((f - 0.6) / 0.4) * PI).sin()
        };
        g.put(
            dot.0,
            dot.1 * fall,
            (0.95 + 0.2 * (at * 6.).sin()) * fade * smooth01(f * 5.),
        );
    }
    g
}

fn tank(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    let at = frac(t / 4.) * 4.;
    let nf = g.nf();
    let level = if at < 1.3 {
        smooth(at / 1.3)
    } else if at < 3.4 {
        1.
    } else {
        1. - smooth((at - 3.4) / 0.6)
    };
    let h = level * (nf - 1.);
    let hit = bump(at - 1.32, 0.12);
    for x in 0..n {
        let xf = x as f64;
        g.put(xf, 0., 0.45 + 0.75 * hit);
        let surf = nf - h + 0.35 * (t * 4. + xf * 1.1).sin() * level;
        for y in 1..n {
            let yf = y as f64;
            g.put(
                xf,
                yf,
                smooth01(yf - surf + 1.) * (0.35 + 0.45 * bump(yf - surf, 0.85)),
            );
        }
    }
    g
}

fn chase(n: usize, cycles: f64, span: f64) -> Grid {
    let mut g = Grid::new(n);
    let path = perimeter(n);
    let len = path.len() as f64;
    for (i, &(x, y)) in path.iter().enumerate() {
        let d = frac(cycles - i as f64 / len) * len;
        let trail = 0.76 * (1. - smooth01(d / span));
        let glint = 1.21 * bump(d.min(len - d), 0.94);
        g.put(x, y, trail.max(glint));
    }
    g
}

fn arc(n: usize, t: f64) -> Grid {
    chase(n, t / 1.2, (n - 1) as f64 * 2.8)
}

fn ripple(n: usize, t: f64) -> Grid {
    let mut g = Grid::new(n);
    let c = g.c();
    let r = frac(t / 1.6) * (c * SQRT_2 + 2.) - 1.;
    for y in 0..n {
        for x in 0..n {
            let d = (x as f64 - c).hypot(y as f64 - c);
            g.put(x as f64, y as f64, (1. - (d - r).abs() * 1.2).max(0.) * 0.8);
        }
    }
    g.put(c, c, 0.5);
    g
}

fn pause(n: usize) -> Grid {
    let mut g = Grid::new(n);
    if n == ROW_GRID {
        g.rows(&PAUSE_ROW, 0.7);
    } else {
        g.rows(&PAUSE_FEED, 0.7);
    }
    g
}

fn enhanced(n: usize, t: f64, draw: fn(usize, f64) -> Grid) -> Grid {
    let main = draw(n, t);
    let wake = draw(n, t - 0.09);
    let tail = draw(n, t - 0.18);
    let mut result = main;
    for i in 0..n * n {
        let v = main.v[i];
        let pulse = smooth01((v - 0.59) / 0.54);
        let moving = clamp01(2.4 * (v - tail.v[i]).abs());
        let light = pulse * (0.36 + 0.64 * moving);
        result.v[i] = result.v[i]
            .max(v + light * clamp01(1.22 - v) * 0.82)
            .max(wake.v[i] * 0.5)
            .max(tail.v[i] * 0.25);
        if light <= 0. {
            continue;
        }
        let (x, y) = (i % n, i / n);
        let j_min = y.saturating_sub(1);
        let j_max = (y + 1).min(n - 1);
        let i_min = x.saturating_sub(1);
        let i_max = (x + 1).min(n - 1);
        for j in j_min..=j_max {
            for k in i_min..=i_max {
                let neighbor = j * n + k;
                let weight = if j == y || k == x { 0.32 } else { 0.12 };
                result.v[neighbor] = result.v[neighbor].max(light * weight);
            }
        }
    }
    result
}

fn is_halted(motion: OrbMotion) -> bool {
    matches!(
        motion,
        OrbMotion::State(OrbState::Stopped | OrbState::Interrupted | OrbState::Reconnect)
    )
}

pub fn draw(state: OrbState, slot: f64, times: (f64, f64), inks: &Inks, out: &mut Prims) {
    draw_motion(
        OrbMotion::State(state),
        OrbTier::Auto,
        slot,
        times,
        inks,
        out,
    );
}

pub fn draw_motion(
    motion: OrbMotion,
    tier: OrbTier,
    slot: f64,
    (t, age): (f64, f64),
    inks: &Inks,
    out: &mut Prims,
) {
    let n = grid_for_tier(tier, slot);
    let palette = inks.state_palette(motion, OrbFamily::Matrix);
    if matrix_collection::draw(motion, n, slot, (t, age), palette, out) {
        return;
    }
    let grid = match motion {
        OrbMotion::State(OrbState::Thinking) => sparkle(n, t),
        OrbMotion::State(OrbState::Writing) => letters(n, t),
        OrbMotion::State(OrbState::Exploring) => enhanced(n, t, explore_sweep),
        OrbMotion::State(OrbState::Editing) => enhanced(n, t, editing),
        OrbMotion::State(OrbState::Running) => enhanced(n, t, terminal),
        OrbMotion::State(OrbState::BackgroundCommand) => enhanced_chase(n, t, true),
        OrbMotion::State(OrbState::Web) => enhanced(n, t, globe),
        OrbMotion::State(OrbState::Tool) => spokes(n, t),
        OrbMotion::State(OrbState::Background) => enhanced_chase(n, t, false),
        OrbMotion::State(OrbState::Sending) => enhanced_rocket(n, t),
        OrbMotion::State(OrbState::Updating) => swap(n, t),
        OrbMotion::State(OrbState::Attention) => enhanced(n, t, diamond),
        OrbMotion::State(OrbState::Question) => drawq(n, t),
        OrbMotion::State(OrbState::Limit) => tank(n, t),
        OrbMotion::State(OrbState::Retry) => enhanced(n, t, arc),
        OrbMotion::State(OrbState::Reconnect) => ripple(n, t),
        OrbMotion::State(OrbState::Interrupted) => pause(n),
        _ => sparkle(n, t),
    };
    let dim = if is_halted(motion) { HALT_DIM } else { 1. };
    let row = n == ROW_GRID;
    let pitch = slot * (1. - 2. * PAD) / n as f64;
    let r = pitch * if row { ROW_DOT } else { FEED_DOT };
    let off = if row { ROW_OFF } else { FEED_OFF };
    out.size = slot;
    out.strokes.clear();
    out.dots.clear();
    out.dots.reserve(n * n);
    for y in 0..n {
        for x in 0..n {
            let v = grid.v[y * n + x] * dim;
            let cx = slot * PAD + pitch * (x as f64 + 0.5);
            let cy = slot * PAD + pitch * (y as f64 + 0.5);
            let (ink, a) = if v <= UNLIT {
                (palette.main, off)
            } else {
                let hot = smooth01((v - 0.96) / 0.22);
                (
                    palette.led(v, hot),
                    LIT_FLOOR + (1. - LIT_FLOOR) * clamp01(v),
                )
            };
            out.dots.push(Dot {
                x: cx,
                y: cy,
                z: 0.,
                r,
                a,
                ink,
            });
        }
    }
}
