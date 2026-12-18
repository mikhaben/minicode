use std::f64::consts::TAU;

use super::pen::{
    Pen, Turn, add, back_and_forth, breath, clamp01, dist, ease, faded_ends, fib_points, frac,
    gap_of, gap_signal, hover, mul, pulse, rest, rest_yaw, sway, wrap,
};

pub fn working(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0., 0.4);
    let n = pen.n(72., 12);
    let axis = Turn::new(0.6).z(Turn::new(t * 0.7).y([1., 0., 0.]));
    let spin = Turn::new(t * 0.9);
    for p in fib_points(n) {
        let p = spin.y(*p);
        let along = p[0] * axis[0] + p[1] * axis[1] + p[2] * axis[2];
        let b = (-along.powi(2) / 0.07).exp();
        pen.dot(p, 0.85 + 0.45 * b, 0.72 + 0.28 * b);
    }
}

const ROW_SENDING_DOTS: usize = 6;

pub fn sending(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0., 0.25);
    let (n, bead, fade) = if pen.row {
        (ROW_SENDING_DOTS, 1.9, 0.15)
    } else {
        (pen.n(34., 9), 1.25, 0.25)
    };
    for i in 0..n {
        let f = frac(i as f64 / n as f64 + t * 0.55);
        let r = (1. - f) * 0.64 + 0.03;
        let a = i as f64 * 2.4 + f * 5.;
        pen.dot(
            [a.cos() * r, f * 1.8 - 0.9, a.sin() * r],
            bead - 0.6 * f,
            faded_ends(f, fade),
        );
    }
}

pub fn attention(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(t * 0.22, 0.3);
    let n = pen.n(46., 10);
    let r = 0.84 * breath(t);
    for p in fib_points(n) {
        pen.dot(mul(*p, r), 0.85, 0.62);
    }
    pen.mark([0.; 3], 2.3 + 0.3 * (t * 1.5).sin(), 1.);
}

pub fn idle(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(rest_yaw(t), 0.35);
    let n = pen.n(72., 12);
    let s = rest(t);
    for p in fib_points(n) {
        pen.dot(mul(*p, s), 0.9, 0.8);
    }
}

pub fn editing(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0.3, 0.2);
    let n = pen.n(30., 8);
    let head = back_and_forth(t * 0.4);
    let lean = Turn::new(-0.6);
    for strand in 0..2 {
        for i in 0..n {
            let f = i as f64 / (n - 1) as f64;
            let env = (std::f64::consts::PI * f).sin() * 0.46 + 0.1;
            let a = f * TAU * 1.5 + t * 1.8 + strand as f64 * std::f64::consts::PI;
            let behind = clamp01((head.at - f).signum() * head.heading);
            let b = (-(f - head.at).powi(2) / (0.02 * (1. + 2. * behind))).exp();
            pen.dot(
                lean.z([a.cos() * env, (f - 0.5) * 1.75, a.sin() * env]),
                0.9 + 0.7 * b,
                0.6 + 0.4 * b,
            );
        }
    }
}

pub fn web(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(t * 0.5, 0.35);
    let n = pen.n(24., 7);
    let v = fib_points(n);
    let reach = 2.75 / (n as f64).sqrt();
    for i in 0..n {
        for j in i + 1..n {
            if dist(v[i], v[j]) <= reach {
                pen.line(v[i], v[j], 0.6, 0.8);
            }
        }
        pen.dot(v[i], 1.05, 0.95);
    }
}

pub fn tool(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(t * 0.5, 1.);
    let (around, across) = (pen.n(13., 6), pen.n(8., 4));
    for i in 0..around {
        let u = i as f64 / around as f64 * TAU;
        for j in 0..across {
            let v = j as f64 / across as f64 * TAU + t * 0.9;
            let r = 0.62 + 0.28 * v.cos();
            pen.dot([r * u.cos(), 0.28 * v.sin(), r * u.sin()], 0.9, 1.);
        }
    }
}

pub fn compacting(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(t * 0.5, 0.35);
    let n = pen.n(80., 14);
    let s = ease(0.5 + 0.5 * (t * 1.2).sin());
    for p in fib_points(n) {
        pen.dot(
            [
                p[0] * (0.5 + 0.5 * s),
                p[1] * (0.22 + 0.78 * s),
                p[2] * (0.5 + 0.5 * s),
            ],
            0.9,
            1.,
        );
    }
}

pub fn question(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(t * 0.25, 0.5);
    let n = pen.n(90., 18);
    for p in fib_points(n) {
        if p[1] < 0.12 {
            pen.dot(add(mul(*p, 0.8), [0., -0.12, 0.]), 0.9, 1.);
        }
    }
    pen.mark([0., hover(t), 0.], 2.2, 1.);
}

pub fn reconnect(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(sway(t, 0.25, 0.3), 0.3);
    let n = pen.n(64., 12);
    let g = gap_of(t);
    for p in fib_points(n) {
        let side = if p[0] < 0. { -g } else { g };
        pen.dot(add(mul(*p, 0.72), [side, 0., 0.]), 0.9, 0.85);
    }
    pen.mark([0., 0., 0.6], 1.3, gap_signal(g));
}

pub fn stopped(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0.78 + sway(t, 0.1, 0.3), 0.6);
    let m = if pen.k < 0.45 { 2 } else { 3 };
    let s = 0.6 * pulse(t, 0.02, 0.8);
    let at = |i: usize| {
        if m == 2 {
            if i == 0 { -0.8 } else { 0.8 }
        } else {
            i as f64 - 1.
        }
    };
    for x in 0..m {
        for y in 0..m {
            for z in 0..m {
                pen.dot(mul([at(x), at(y), at(z)], s), 1., 1.);
            }
        }
    }
}

pub fn interrupted(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0.9 + sway(t, 0.3, 0.35), 0.3);
    let n = pen.n(100., 18);
    for p in fib_points(n) {
        if wrap(p[2].atan2(p[0]) - 2.).abs() > 0.85 {
            pen.dot(mul(*p, 0.84), 0.9, 1.);
        }
    }
}

const ASSEMBLE_EVERY: f64 = 2.8;
const ASSEMBLE_FILL: f64 = 0.68;
const ASSEMBLE_LANDING: f64 = 0.14;
const ASSEMBLE_LEAVES_FROM: f64 = 0.86;
const ASSEMBLE_ARRIVAL: f64 = 3.;
const ASSEMBLE_GHOST: f64 = 0.12;
const ASSEMBLE_SCATTER: f64 = 0.25;
const ASSEMBLE_DOT: f64 = 1.05;

pub fn updating(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(t * 0.4, 0.3);
    let n = pen.n(64., 12);
    let f = frac(t / ASSEMBLE_EVERY);
    let leaving = ease(clamp01(
        (f - ASSEMBLE_LEAVES_FROM) / (1. - ASSEMBLE_LEAVES_FROM),
    ));
    for (i, p) in fib_points(n).iter().enumerate() {
        let local = clamp01((f - i as f64 / n as f64 * ASSEMBLE_FILL) / ASSEMBLE_LANDING);
        let scattered = 1. - ease(local) * (1. - leaving);
        let lit = (0.55 + 0.45 * local) * clamp01(local * ASSEMBLE_ARRIVAL) * (1. - leaving);
        pen.dot(
            mul(*p, 0.9 * (1. + ASSEMBLE_SCATTER * scattered)),
            ASSEMBLE_DOT,
            ASSEMBLE_GHOST + (1. - ASSEMBLE_GHOST) * lit,
        );
    }
}
