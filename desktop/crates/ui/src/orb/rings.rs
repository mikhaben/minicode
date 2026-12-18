use std::f64::consts::{FRAC_PI_2, PI, TAU};

use super::ending;
use super::pen::{
    Pen, ROW_LINE_SCALE, Ring, SWEEP_EDGE, Turn, V3, add, clamp01, ease, faded_ends, frac, gap_of,
    gap_signal, kick, pulse, settle, sway, turn,
};

const SEGMENTS: f64 = 36.;

fn solid_line(_: f64) -> f64 {
    1.
}

pub fn working(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0., 0.2);
    let quarter = Turn::new(FRAC_PI_2);
    let (drift, lean) = (Turn::new(t * 0.2), Turn::new(0.45));
    let outer = Turn::new(t * 0.55);
    let middle = Turn::new(1.1 - t * 0.8);
    let inner = Turn::new(2.3 + t * 1.15);
    let mount = |p: V3| drift.y(lean.z(outer.y(p)));
    let ring = Ring::full(0.82, SEGMENTS);
    pen.ring_line(ring, |p| mount(quarter.x(p)), 1., solid_line);
    pen.ring_line(ring, |p| mount(middle.x(p)), 1., solid_line);
    pen.ring_line(
        ring,
        |p| mount(middle.x(inner.z(quarter.z(p)))),
        1.,
        solid_line,
    );
}

pub fn sending(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0., 0.5);
    if pen.row {
        pen.line_scale = ROW_LINE_SCALE;
        for j in 0..3 {
            let f = frac(t * 0.6 + j as f64 / 3.);
            pen.ring_line(
                Ring::full((1. - f) * 0.6 + 0.25, 28.),
                level(f * 1.2 - 0.6),
                faded_ends(f, 0.3),
                solid_line,
            );
        }
        return;
    }
    for j in 0..3 {
        let f = frac(t * 0.6 + j as f64 / 3.);
        pen.ring_line(
            Ring::full((1. - f) * 0.62 + 0.05, 28.),
            level(f * 1.6 - 0.8),
            (PI * f).sin(),
            solid_line,
        );
    }
}

pub fn error(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(sway(t, 0.25, 0.35), 0.3);
    if pen.row {
        pen.line_scale = ROW_LINE_SCALE;
    }
    let lean = Turn::new(1.2);
    pen.ring_line(
        Ring::arc(0.8, SEGMENTS, 0.5, TAU * 0.78),
        |p| lean.x(p),
        1.,
        solid_line,
    );
    let shard_roll = Turn::new(0.5);
    let lift = [0.2, 0.25 + 0.04 * (t * 0.6).sin(), 0.];
    pen.ring_line(
        Ring::arc(0.8, 8., 0.5 + TAU * 0.82, 0.7),
        |p| add(lean.x(shard_roll.z(p)), lift),
        0.8,
        solid_line,
    );
    let tilt = Turn::new(0.35 + 0.1 * (t * 0.7).sin());
    pen.ring_line(
        Ring::full(0.45, 24.),
        |p| add(shard_roll.z(tilt.x(p)), [-0.12, -0.3, 0.]),
        0.7,
        solid_line,
    );
}

pub fn done(pen: &mut Pen, t: f64, age: f64) {
    pen.cam(t * 0.12, 0.35);
    let swing = |rate: f64| Turn::new(1.1 * kick(age, 2.6, rate));
    let (first, second, third) = (swing(6.), swing(7.4), swing(8.8));
    let ring = Ring::full(0.82 * (1. + 0.05 * settle(age)), SEGMENTS);
    let quarter = Turn::new(FRAC_PI_2);
    pen.ring_line(ring, |p| first.x(p), 1., solid_line);
    pen.ring_line(ring, |p| quarter.x(second.z(p)), 1., solid_line);
    pen.ring_line(ring, |p| quarter.y(quarter.x(third.x(p))), 1., solid_line);
}

fn level(y: f64) -> impl Fn(V3) -> V3 {
    move |p| [p[0], y, p[2]]
}

fn flat(p: V3) -> V3 {
    p
}

pub fn running(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0.3, 0.6);
    pen.ring_line(Ring::arc(0.84, SEGMENTS, t * 3.2, 2.3), flat, 1., |f| f);
    let lean = Turn::new(0.9);
    pen.ring_line(
        Ring::arc(0.46, 24., -t * 2.3, 2.),
        |p| lean.x(p),
        0.85,
        |f| 1. - f,
    );
}

pub fn compacting(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0., 0.85);
    for j in 0..3 {
        let f = frac(t * 0.5 + j as f64 / 3.);
        let r = 0.9 * (1. - f);
        pen.ring_line(
            Ring::full(r.max(0.02), SEGMENTS),
            flat,
            clamp01(r / 0.6) * faded_ends(f, SWEEP_EDGE),
            solid_line,
        );
    }
    pen.dot([0.; 3], 1.3, 1.);
}

pub fn retry(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0.4, 0.3);
    let q = turn(t) * PI;
    let (roll, quarter, back) = (Turn::new(q), Turn::new(FRAC_PI_2), Turn::new(-q));
    pen.ring_line(Ring::full(0.82, SEGMENTS), |p| roll.x(p), 1., solid_line);
    pen.ring_line(
        Ring::full(0.46, 28.),
        |p| back.z(quarter.x(p)),
        0.7,
        solid_line,
    );
    pen.dot(roll.x([0., 0., 0.82]), 1.8, 1.);
}

pub fn reconnect(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0., 0.2);
    let g = gap_of(t);
    let quarter = Turn::new(FRAC_PI_2);
    for s in [-1., 1.] {
        let face = Turn::new(s * 0.7);
        pen.ring_line(
            Ring::full(0.5, 28.),
            |p| add(face.y(quarter.x(p)), [s * (0.3 + g), 0., 0.]),
            0.9,
            solid_line,
        );
    }
    pen.dot([0., 0., 0.6], 1.3, gap_signal(g));
}

pub fn stopped(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0., 0.45 + 0.03 * (t * 0.5).sin());
    let r = 0.62 * pulse(t, 0.02, 0.8);
    for y in [-0.5, 0., 0.5] {
        pen.ring_line(Ring::full(r, SEGMENTS), level(y), 0.95, solid_line);
    }
}

fn ends(ring: Ring) -> [V3; 2] {
    [ring.from, ring.from + ring.len].map(|a| [a.cos() * ring.r, 0., a.sin() * ring.r])
}

pub fn interrupted(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0.3 + sway(t, 0.25, 0.35), 0.3);
    let (lean, twist) = (Turn::new(0.5), Turn::new(1.3));
    let first = Ring::arc(0.82, 26., 0., TAU * 0.62);
    let second = Ring::arc(0.82, 20., 1., TAU * 0.45);
    pen.ring_line(first, |p| lean.x(p), 1., solid_line);
    pen.ring_line(second, |p| twist.z(lean.x(p)), 0.8, solid_line);
    for p in ends(first) {
        pen.dot(lean.x(p), 1., 1.);
    }
    for p in ends(second) {
        pen.dot(twist.z(lean.x(p)), 1., 1.);
    }
}

const MARK_RING: f64 = 0.9;
const MARK_RING_DRAW_IN: f64 = 0.5;
const MARK_INSIDE_FROM: f64 = 0.35;

fn drawn_mark(pen: &mut Pen, ok: bool, age: f64) {
    pen.cam(0., 0.);
    if pen.row {
        pen.line_scale = ROW_LINE_SCALE;
    }
    let face = Turn::new(FRAC_PI_2);
    let s = ending::drawn_in(age, MARK_RING_DRAW_IN);
    let dx = ending::shake(ok, age);
    let (from, len, inside) = if ok {
        (FRAC_PI_2, TAU * s, 0.62)
    } else {
        (PI * 0.3, TAU * 0.8 * s, 0.64)
    };
    pen.ring_line(
        Ring::arc(MARK_RING, 40., from, len.max(0.05)),
        |p| add(face.x(p), [dx, 0., 0.]),
        1.,
        solid_line,
    );
    let drawn = ease(clamp01((s - MARK_INSIDE_FROM) / (1. - MARK_INSIDE_FROM)));
    for path in ending::paths(ok) {
        ending::trace(pen, path, drawn, &|p| {
            [p[0] * inside + dx, p[1] * inside, 0.]
        });
    }
}

pub fn updated(pen: &mut Pen, _: f64, age: f64) {
    drawn_mark(pen, true, age);
}

pub fn update_failed(pen: &mut Pen, _: f64, age: f64) {
    drawn_mark(pen, false, age);
}
