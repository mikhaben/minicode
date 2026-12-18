use std::f64::consts::{PI, TAU};

use super::pen::{
    CUBE, ICOSA, MAX_VERTICES, OCTA, Pen, ROW_LINE_SCALE, Solid, TETRA, Turn, V3, Vertices, add,
    clamp01, ease, fading, frac, gap_of, gap_signal, grains, hover, mix, mul, pulse, rest,
    rest_yaw, settle, sway, turn,
};

const ICOSA_FROM: f64 = 28.;

fn body(pen: &Pen) -> &'static Solid {
    if pen.large || pen.size >= ICOSA_FROM {
        &ICOSA
    } else {
        &OCTA
    }
}

pub fn working(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0., 0.2);
    let (yaw, pitch) = (Turn::new(t * 0.7), Turn::new(t * 0.45));
    pen.solid(body(pen), |p| mul(pitch.x(yaw.y(p)), 0.9), 1., 1.);
}

pub fn sending(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0., 0.21);
    if pen.row {
        pen.line_scale = ROW_LINE_SCALE;
    }
    let rx = Turn::new(-PI / 4.);
    let rz = Turn::new((1. / 2.0_f64.sqrt()).atan());
    let ry = Turn::new(t * 1.5);
    for j in 0..2 {
        let f = frac(t * 0.7 + j as f64 / 2.);
        let p_wave = (PI * f).sin();
        let width = 0.16 + 0.69 * p_wave;
        let height = 0.12 + 0.53 * p_wave;
        let opacity = ease(clamp01(p_wave * 1.41));
        pen.solid(
            &TETRA,
            |p| {
                let [x, y, z] = ry.y(rz.z(rx.x(p)));
                [x * width, (f - 0.5) * 1.62 + (y - 0.28) * height, z * width]
            },
            opacity,
            1.08,
        );
    }
}

const LOOSE: usize = 5;
const CUBE_VERTICES: usize = 8;

pub fn error(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0.5 + sway(t, 0.3, 0.35), 0.4);
    let out = 1.42 + 0.06 * (t * 0.6).sin();
    let v: [V3; CUBE_VERTICES] =
        std::array::from_fn(|i| mul(CUBE.v[i], if i == LOOSE { 0.76 * out } else { 0.76 }));
    for (i, j) in &CUBE.e {
        if *i != LOOSE && *j != LOOSE {
            pen.line(v[*i], v[*j], 0.6, 0.85);
        }
    }
    for (i, p) in v.iter().enumerate() {
        pen.dot(*p, if i == LOOSE { 1.5 } else { 1. }, 1.);
    }
    let home = mul(CUBE.v[LOOSE], 0.76);
    for (i, j) in &CUBE.e {
        if *i == LOOSE || *j == LOOSE {
            let other = if *i == LOOSE { *j } else { *i };
            pen.line(v[other], mix(v[other], home, 0.4), 0.45, 0.85);
        }
    }
}

const FLASH_RISE: f64 = 0.15;

fn flash(age: f64) -> f64 {
    fading(age, 2.) * ease(clamp01(age / FLASH_RISE))
}

pub fn done(pen: &mut Pen, t: f64, age: f64) {
    pen.cam(0., 0.2);
    let s = 0.9 * (1. + 0.06 * settle(age));
    let (yaw, pitch) = (
        Turn::new(PI * (1. - fading(age, 1.5)) + t * 0.15),
        Turn::new(0.35),
    );
    pen.solid(
        body(pen),
        |p| mul(pitch.x(yaw.y(p)), s),
        1.,
        1. + 0.6 * flash(age),
    );
}

pub fn idle(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0., 0.2);
    let s = 0.9 * rest(t);
    let (yaw, pitch) = (Turn::new(rest_yaw(t)), Turn::new(0.35));
    pen.solid(body(pen), |p| mul(pitch.x(yaw.y(p)), s), 0.85, 1.);
}

fn square(e: f64, y: f64) -> [V3; 4] {
    [[-e, y, -e], [e, y, -e], [e, y, e], [-e, y, e]]
}

pub fn question(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(t * 0.25, 0.5);
    let (lo, hi) = (square(0.56, -0.62), square(0.56, 0.1));
    for i in 0..4 {
        pen.line(lo[i], lo[(i + 1) % 4], 0.6, 0.85);
        pen.line(lo[i], hi[i], 0.6, 0.85);
        pen.dot(lo[i], 1., 1.);
        pen.dot(hi[i], 1., 1.);
    }
    pen.dot([0., hover(t) + 0.03, 0.], 2.2, 1.);
}

pub fn limit(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(t * 0.22, 0.35);
    for (y, a) in [(0.8, 0.5), (-0.8, 0.95)] {
        let q = square(0.52, y);
        for i in 0..4 {
            pen.line(q[i], q[(i + 1) % 4], a * 0.6, 0.85);
            pen.line(q[i], [0.; 3], a * 0.6, 0.85);
            pen.dot(q[i], 1., a);
        }
    }
    pen.dot([0.; 3], 0.9, 1.);
    grains(pen, t);
}

pub fn retry(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0.3, 0.3);
    let q = turn(t);
    let (yaw, pitch) = (Turn::new(q * TAU / 3.), Turn::new(q * TAU / 4.));
    let v: [V3; 4] = std::array::from_fn(|i| mul(pitch.x(yaw.y(TETRA.v[i])), 0.82));
    pen.edges(&v, &TETRA.e, 1.);
    for (i, p) in v.into_iter().enumerate() {
        if i == 0 {
            pen.dot(p, 1.9, 1.);
        } else {
            pen.dot(p, 1., 0.8);
        }
    }
}

pub fn reconnect(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0., 0.25);
    let g = gap_of(t);
    let e = 0.42;
    for s in [-1., 1.] {
        let apex = [s * (g + 0.1), 0., 0.];
        let roll = Turn::new(s * t * 0.3);
        let base = [(1., 1.), (1., -1.), (-1., -1.), (-1., 1.)]
            .map(|(y, z)| add(roll.x([0., y * e, z * e]), [s * (g + 0.74), 0., 0.]));
        for i in 0..4 {
            pen.line(base[i], base[(i + 1) % 4], 0.55, 0.85);
            pen.line(base[i], apex, 0.55, 0.85);
            pen.dot(base[i], 0.9, 0.85);
        }
        pen.dot(apex, 1.1, 1.);
    }
    pen.dot([0., 0., 0.6], 1.3, gap_signal(g));
}

pub fn stopped(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0.78 + sway(t, 0.1, 0.3), 0.6);
    let s = 0.86 * pulse(t, 0.02, 0.8);
    pen.solid(&CUBE, |p| mul(p, s), 0.95, 1.);
}

pub fn interrupted(pen: &mut Pen, t: f64, _: f64) {
    pen.cam(0.4 + sway(t, 0.3, 0.35), 0.3);
    let shape = body(pen);
    let mut v: Vertices = [[0.; 3]; MAX_VERTICES];
    let mut kept = [false; MAX_VERTICES];
    for (i, p) in shape.v.iter().enumerate() {
        v[i] = mul(*p, 0.88);
        kept[i] = p[0] + 0.3 * p[1] <= 0.25;
    }
    for (i, j) in &shape.e {
        let (i, j) = (*i, *j);
        if kept[i] && kept[j] {
            pen.line(v[i], v[j], 0.6, 0.85);
        } else if kept[i] || kept[j] {
            let (stays, breaks) = if kept[i] { (i, j) } else { (j, i) };
            let end = mix(v[stays], v[breaks], 0.45);
            pen.line(v[stays], end, 0.4, 0.85);
            pen.dot(end, 0.7, 0.8);
        }
    }
    for (p, kept) in v.iter().zip(&kept) {
        if *kept {
            pen.dot(*p, 1., 1.);
        }
    }
}
