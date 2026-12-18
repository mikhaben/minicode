use super::pen::{Pen, V3, clamp01, dist, ease, fading, mix};

const CHECK: [V3; 3] = [[-0.58, 0.02, 0.], [-0.17, -0.4, 0.], [0.62, 0.44, 0.]];
const CROSS_DOWN: [V3; 2] = [[-0.5, -0.5, 0.], [0.5, 0.5, 0.]];
const CROSS_UP: [V3; 2] = [[-0.5, 0.5, 0.], [0.5, -0.5, 0.]];
const CHECK_PATHS: [&[V3]; 1] = [&CHECK];
const CROSS_PATHS: [&[V3]; 2] = [&CROSS_DOWN, &CROSS_UP];
const SHAKE: f64 = 0.07;
const SEGMENT_FADE_IN: f64 = 8.;

pub fn paths(ok: bool) -> &'static [&'static [V3]] {
    if ok { &CHECK_PATHS } else { &CROSS_PATHS }
}

pub fn drawn_in(age: f64, over: f64) -> f64 {
    ease(clamp01(age / over))
}

pub fn shake(ok: bool, age: f64) -> f64 {
    if ok {
        0.
    } else {
        SHAKE * (age * 38.).sin() * fading(age, 5.)
    }
}

fn length(path: &[V3]) -> f64 {
    path.windows(2).map(|pair| dist(pair[0], pair[1])).sum()
}

pub fn trace(pen: &mut Pen, path: &[V3], s: f64, at: &impl Fn(V3) -> V3) {
    let total = length(path);
    let mut before = 0.;
    for pair in path.windows(2) {
        let step = dist(pair[0], pair[1]);
        let local = clamp01((s * total - before) / step);
        let shown = clamp01(local * SEGMENT_FADE_IN);
        pen.line(at(pair[0]), at(mix(pair[0], pair[1], local)), shown, 1.);
        before += step;
    }
}
