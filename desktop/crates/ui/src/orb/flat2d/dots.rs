use std::f64::consts::{PI, TAU};

use super::*;
use crate::orb::palette::{StatePalette, mix_rgb};
use crate::orb::pen::{Prims, clamp01, frac};
use crate::orb::{OrbFamily, OrbMotion, OrbState};

pub(super) fn draw(
    motion: OrbMotion,
    slot: f64,
    (t, age): (f64, f64),
    p: StatePalette,
    out: &mut Prims,
) {
    let f = Frame::new(slot, OrbFamily::Dots);
    let (b1, b2, bv, bt, bg, wh, text) = (
        p.main, p.accent, p.depth, p.accent, p.depth, p.shine, p.guide,
    );
    let (am, rd, gr) = (p.main, p.main, p.main);

    match motion {
        OrbMotion::TodoPending | OrbMotion::State(OrbState::Idle) => {
            let breath = if motion == OrbMotion::State(OrbState::Idle) {
                0.18 + 0.1 * (0.5 + 0.5 * (t * 1.4).sin())
            } else {
                0.30
            };
            for i in 0..9 {
                let a = PI / 2. - (i as f64 / 9.) * TAU;
                dot(
                    out,
                    f.at([a.cos() * 0.82, a.sin() * 0.82]),
                    f.u * 0.92,
                    text,
                    breath,
                );
            }
        }
        OrbMotion::State(OrbState::Working | OrbState::Thinking) => {
            let wave_ang = t * 1.35;
            let (wx, wy) = (wave_ang.cos(), wave_ang.sin());
            for i in 0..9 {
                let a = (i as f64 / 9.) * TAU + t * 0.85;
                let pt = [a.cos() * 0.84, a.sin() * 0.84];
                let along_v = pt[0] * wx + pt[1] * wy;
                let b = (-((along_v - 0.15 * (t * 2.4).sin()).powi(2)) / 0.14).exp();
                dot(
                    out,
                    f.at(pt),
                    f.u * (0.86 + 0.56 * b),
                    mix_rgb(mix_rgb(b1, b2, b), wh, b.powi(3)),
                    0.42 + 0.58 * b,
                );
            }
            for j in 0..4 {
                let a = (j as f64 / 4.) * TAU - t * 1.25 + 0.4;
                let pt = [a.cos() * 0.36, a.sin() * 0.36];
                let along_v = pt[0] * wx + pt[1] * wy;
                let b = (-(along_v * along_v) / 0.12).exp();
                dot(
                    out,
                    f.at(pt),
                    f.u * (0.84 + 0.48 * b),
                    mix_rgb(mix_rgb(bv, b2, b), wh, b.powi(3)),
                    0.48 + 0.52 * b,
                );
            }
        }
        OrbMotion::State(OrbState::Background) => {
            let head = frac(t * 0.36);
            for i in 0..9 {
                let fr = i as f64 / 9.;
                let d = (head - fr + 1.).rem_euclid(1.);
                let w = chase_weight(d, 0.34);
                let a = PI / 2. - fr * TAU;
                let ink = mix_rgb(mix_rgb(b1, b2, w), wh, w.powi(4));
                dot(
                    out,
                    f.at([a.cos() * 0.82, a.sin() * 0.82]),
                    f.u * (0.86 + 0.42 * w),
                    mix_rgb(text, ink, smooth(w * 4.)),
                    0.15 + 0.62 * w,
                );
            }
        }
        OrbMotion::State(OrbState::Writing) => {
            let rows = [0.54, 0.0, -0.54];
            let cols = [-0.62, -0.21, 0.21, 0.62];
            let total = 11.;
            let head = (t * 5.2).rem_euclid(total + 2.5);
            let mut idx = 0usize;
            for (ri, &y) in rows.iter().enumerate() {
                let n = if ri == 2 { 3 } else { 4 };
                for &x in cols.iter().take(n) {
                    let d = head - idx as f64;
                    let on = smooth(d) * (1. - smooth((head - total) / 2.5));
                    let tip = on * (1. - smooth(d - 1.));
                    dot(
                        out,
                        f.at([x, y]),
                        f.u * (0.96 + 0.42 * tip),
                        mix_rgb(mix_rgb(text, b2, on), wh, tip),
                        0.15 + 0.63 * on + 0.22 * tip,
                    );
                    idx += 1;
                }
            }
        }
        OrbMotion::State(OrbState::Reading) => {
            let rows = [0.56, 0.0, -0.56];
            let cols = [-0.64, -0.21, 0.21, 0.64];
            let scan = 0.56 * (PI * t * 0.55).cos();
            for (ri, &y) in rows.iter().enumerate() {
                let near = (-((y - scan).powi(2)) / 0.11).exp();
                let n = if ri == 2 { 3 } else { 4 };
                for &x in cols.iter().take(n) {
                    dot(
                        out,
                        f.at([x, y]),
                        f.u * (0.88 + 0.46 * near),
                        mix_rgb(mix_rgb(b1, bt, near), wh, near.powi(3)),
                        0.28 + 0.72 * near,
                    );
                }
            }
        }
        OrbMotion::State(OrbState::Exploring) => {
            for i in 0..8 {
                let a = (i as f64 / 8.) * TAU;
                dot(
                    out,
                    f.at([a.cos() * 0.82, a.sin() * 0.82]),
                    f.u * 0.84,
                    bt,
                    0.34,
                );
            }
            for k in (0..=3).rev() {
                let tt = t - f64::from(k) * 0.08;
                let pt = [0.56 * (tt * 2.1).sin(), 0.56 * (tt * 1.43 + 1.2).sin()];
                dot(
                    out,
                    f.at(pt),
                    f.u * if k == 0 {
                        1.38
                    } else {
                        1. - f64::from(k) * 0.14
                    },
                    if k == 0 { wh } else { bt },
                    if k == 0 {
                        1.
                    } else {
                        0.65 - f64::from(k) * 0.15
                    },
                );
            }
        }
        OrbMotion::State(OrbState::Editing) => {
            let fv = 0.5 - 0.5 * (t * 2.4).cos();
            let cols = [-0.66, -0.22, 0.22, 0.66];
            for (i, &x) in cols.iter().enumerate() {
                let cf = i as f64 / 3.;
                let near = (-((cf - fv).powi(2)) / 0.08).exp();
                let spread = 0.34 * (1. - 0.55 * near);
                dot(
                    out,
                    f.at([x, spread]),
                    f.u * (0.9 + 0.45 * near),
                    mix_rgb(bv, wh, near * near),
                    0.4 + 0.6 * near,
                );
                dot(
                    out,
                    f.at([x, -spread]),
                    f.u * (0.9 + 0.45 * near),
                    mix_rgb(b2, wh, near * near),
                    0.4 + 0.6 * near,
                );
            }
        }
        OrbMotion::State(OrbState::Running) => {
            let head = frac(t * 1.35);
            for i in 0..10 {
                let fr = i as f64 / 10.;
                let d1 = (head - fr + 1.).rem_euclid(1.);
                let d2 = ((head + 0.5).rem_euclid(1.) - fr + 1.).rem_euclid(1.);
                let w1 = chase_weight(d1, 0.32);
                let w2 = chase_weight(d2, 0.32);
                let w = w1.max(w2);
                let a = PI / 2. - fr * TAU;
                let ink = mix_rgb(if w1 >= w2 { b2 } else { bg }, wh, w.powi(4));
                dot(
                    out,
                    f.at([a.cos() * 0.84, a.sin() * 0.84]),
                    f.u * (0.82 + 0.55 * w),
                    mix_rgb(text, ink, smooth(w * 5.)),
                    0.15 + 0.85 * w,
                );
            }
        }
        OrbMotion::State(OrbState::BackgroundCommand) => {
            let head = frac(t * 0.42);
            for i in 0..9 {
                let fr = i as f64 / 9.;
                let d = (head - fr + 1.).rem_euclid(1.);
                let w = chase_weight(d, 0.3);
                let a = PI / 2. - fr * TAU;
                dot(
                    out,
                    f.at([a.cos() * 0.82, a.sin() * 0.82]),
                    f.u * (0.85 + 0.35 * w),
                    mix_rgb(text, b1, smooth(w * 5.)),
                    0.15 + 0.65 * w,
                );
            }
            let pulse = 0.5 + 0.5 * (t * 5.).sin();
            dot(
                out,
                f.at([0., 0.]),
                f.u * 1.15,
                mix_rgb(b2, wh, pulse),
                0.3 + 0.62 * pulse,
            );
        }
        OrbMotion::State(OrbState::Web) => {
            let mut v = [[0.; 2]; 7];
            for i in 0..6 {
                let a = (i as f64 * TAU) / 6.;
                v[i + 1] = [a.cos() * 0.82, a.sin() * 0.82];
            }
            let active = t * 3.2 + 1.;
            for i in 1..=6 {
                stroke_seg(
                    out,
                    f.at(v[0]),
                    f.at(v[i]),
                    bt,
                    0.22 + 0.48 * beacon(active, i),
                    0.9,
                );
                stroke_seg(out, f.at(v[i]), f.at(v[(i % 6) + 1]), b1, 0.24, 0.85);
            }
            for (i, &pt) in v.iter().enumerate() {
                let hot = if i > 0 { beacon(active, i) } else { 0. };
                dot(
                    out,
                    f.at(pt),
                    f.u * (1.02 + 0.3 * hot),
                    if i > 0 { mix_rgb(bt, wh, hot) } else { b2 },
                    if i > 0 { 0.72 + 0.24 * hot } else { 0.96 },
                );
            }
        }
        OrbMotion::State(OrbState::Tool) => {
            for i in 0..6 {
                let a = (i as f64 / 6.) * TAU + t * 1.5;
                dot(
                    out,
                    f.at([a.cos() * 0.84, a.sin() * 0.84]),
                    f.u * 1.08,
                    if i % 2 == 0 { b2 } else { b1 },
                    0.9,
                );
            }
            for j in 0..3 {
                let a = (j as f64 / 3.) * TAU - t * 2.2;
                dot(out, f.at([a.cos() * 0.40, a.sin() * 0.40]), f.u, wh, 0.88);
            }
        }
        OrbMotion::State(OrbState::Agents) => {
            let hues = [b2, bv];
            for (g, &hue) in hues.iter().enumerate() {
                let ca = t * 1.25 + g as f64 * PI;
                let (cx0, cy0) = (ca.cos() * 0.46, ca.sin() * 0.46);
                for i in 0..4 {
                    let a = (i as f64 / 4.) * TAU - t * 2.6;
                    dot(
                        out,
                        f.at([cx0 + a.cos() * 0.30, cy0 + a.sin() * 0.30]),
                        f.u * if i == 0 { 1.12 } else { 0.9 },
                        if i == 0 { wh } else { hue },
                        0.92,
                    );
                }
            }
        }
        OrbMotion::State(OrbState::Compacting) => {
            let s = 0.36 + 0.50 * (0.5 + 0.5 * (t * 2.2).sin());
            for i in 0..8 {
                let a = (i as f64 / 8.) * TAU + t * 0.45;
                dot(
                    out,
                    f.at([a.cos() * s, a.sin() * s]),
                    f.u * (1.28 - 0.35 * s),
                    mix_rgb(bv, wh, smooth((0.58 - s) * 5.)),
                    0.88,
                );
            }
            dot(
                out,
                f.at([0., 0.]),
                f.u * (1.35 - 0.5 * s),
                wh,
                0.95 - 0.5 * s,
            );
        }
        OrbMotion::State(OrbState::Sending) => {
            let lanes = [-0.58, -0.34, -0.14, 0.0, 0.14, 0.34, 0.58];
            let offsets = [0.0, 0.42, 0.74, 0.18, 0.58, 0.86, 0.30];
            for (&x0, &off) in lanes.iter().zip(&offsets) {
                let fv = frac(t * 0.72 + off);
                let y = -0.78 + fv * 1.62;
                let x = x0 * (1. - fv).powf(1.25);
                let env = (PI * fv).sin();
                let hot = smooth((fv - 0.53) / 0.28);
                dot(
                    out,
                    f.at([x, y]),
                    f.u * (0.85 + 0.55 * env * (0.9 + 0.22 * hot)),
                    mix_rgb(mix_rgb(b1, b2, fv), wh, hot),
                    env,
                );
            }
        }
        OrbMotion::TodoWorking => {
            let lit = fill_phase(t * 0.58) * 10.;
            for i in 0..9 {
                let a = PI / 2. - (i as f64 / 9.) * TAU;
                let ok = smooth(lit - i as f64);
                let act = ok * (1. - smooth(lit - i as f64 - 1.));
                dot(
                    out,
                    f.at([a.cos() * 0.82, a.sin() * 0.82]),
                    f.u * (0.88 + 0.26 * ok + 0.31 * act),
                    mix_rgb(mix_rgb(text, b1, ok), wh, act),
                    0.18 + 0.72 * ok + 0.1 * act,
                );
            }
        }
        OrbMotion::State(OrbState::Updating) => {
            let fv = frac(t / 2.4);
            let out_f = if fv > 0.84 {
                smooth((fv - 0.84) / 0.16)
            } else {
                0.
            };
            for i in 0..9 {
                let a = PI / 2. - (i as f64 / 9.) * TAU;
                let loc = clamp01((fv - (i as f64 / 9.) * 0.62) / 0.18);
                let rad = 0.82 * (1.34 - 0.34 * ease_cubic(loc));
                let lit = smooth(loc * 3.) * (1. - out_f);
                let tip = (PI * loc).sin();
                dot(
                    out,
                    f.at([a.cos() * 0.82, a.sin() * 0.82]),
                    f.u * 0.8,
                    text,
                    0.14 * (1. - lit),
                );
                dot(
                    out,
                    f.at([a.cos() * rad, a.sin() * rad]),
                    f.u * (1.05 + 0.42 * tip),
                    mix_rgb(b1, wh, tip),
                    lit,
                );
            }
        }
        OrbMotion::State(OrbState::Attention) => {
            let pv = 0.65 + 0.35 * (t * 4.2).sin();
            let pts = [
                [0., 0.82],
                [0.46, 0.46],
                [0.82, 0.],
                [0.46, -0.46],
                [0., -0.82],
                [-0.46, -0.46],
                [-0.82, 0.],
                [-0.46, 0.46],
            ];
            for q in pts {
                dot(out, f.at(q), f.u * 1.05, am, 0.55 + 0.35 * pv);
            }
            dot(out, f.at([0., 0.]), f.u * (1.25 + 0.3 * pv), wh, pv);
        }
        OrbMotion::State(OrbState::Question) => {
            let at = frac((t + 1.4) / 3.4) * 3.4;
            let fade = smooth(at / 0.16) * (1. - smooth((at - 3.) / 0.4));
            let drawn = (Q_DOTS.len() as f64).min((at / 0.75) * Q_DOTS.len() as f64);
            for (i, &pt) in Q_DOTS.iter().enumerate() {
                if (i as f64) < drawn {
                    let tip = 1. - smooth(drawn - i as f64 - 0.6);
                    dot(
                        out,
                        f.at(pt),
                        f.u * (1.14 + 0.18 * tip),
                        mix_rgb(am, wh, tip),
                        smooth(drawn - i as f64) * (0.9 + 0.1 * tip) * fade,
                    );
                }
            }
            if at > 0.78 {
                let fv = ((at - 0.78) / 0.45).min(1.);
                let pulse = if fv < 1. {
                    1.
                } else {
                    0.5 + 0.5 * (at * 5.5).sin()
                };
                dot(
                    out,
                    f.at(Q_DOTS_PT),
                    f.u * (1.34 + 0.22 * pulse),
                    mix_rgb(wh, am, smooth(fv) * (1. - 0.35 * pulse)),
                    smooth(fv * 4.) * (0.9 + 0.1 * pulse) * fade,
                );
            }
        }
        OrbMotion::State(OrbState::Limit) => {
            let blink = 0.45 + 0.55 * (0.5 + 0.5 * (t * 5.2).sin());
            for i in 0..9 {
                let a = PI / 2. - (i as f64 / 9.) * TAU;
                let cap = i == 7;
                dot(
                    out,
                    f.at([a.cos() * 0.82, a.sin() * 0.82]),
                    f.u * if cap { 1.35 } else { 1.02 },
                    if cap {
                        wh
                    } else if i < 7 {
                        am
                    } else {
                        text
                    },
                    if i < 7 {
                        0.88
                    } else if cap {
                        blink
                    } else {
                        0.16
                    },
                );
            }
        }
        OrbMotion::State(OrbState::Retry) => {
            let q = step_turn(t, 1.5);
            for i in 0..7 {
                let fr = i as f64 / 6.;
                let a = PI * 0.8 - fr * TAU * 0.72 - q * (TAU / 3.);
                let tip = i == 6;
                dot(
                    out,
                    f.at([a.cos() * 0.82, a.sin() * 0.82]),
                    f.u * if tip { 1.42 } else { 0.9 + 0.22 * fr },
                    if tip { wh } else { am },
                    0.38 + 0.62 * fr,
                );
            }
        }
        OrbMotion::State(OrbState::Reconnect) => {
            let g = gap_wave(t);
            for s in [-1., 1.] {
                for y in [-0.42, 0., 0.42] {
                    let x = s * (0.34 + g + if y == 0. { 0.14 } else { 0. });
                    dot(out, f.at([x, y]), f.u * 1.04, text, 0.72);
                }
            }
            let link = clamp01(1. - (g - 0.08) / 0.14);
            dot(
                out,
                f.at([0., 0.]),
                f.u * (1.05 + 0.45 * link),
                mix_rgb(am, wh, link),
                0.22 + 0.78 * link,
            );
        }
        OrbMotion::State(OrbState::Done | OrbState::Updated) => {
            let s = ease_cubic(age / 0.45);
            let drawing = clamp01((1. - s) * 8.);
            let mid_ab = [
                (CHECK_DOTS_A[0] + CHECK_DOTS_B[0]) * 0.5,
                (CHECK_DOTS_A[1] + CHECK_DOTS_B[1]) * 0.5,
            ];
            let pts = [
                CHECK_DOTS_A,
                mid_ab,
                CHECK_DOTS_B,
                [
                    CHECK_DOTS_B[0] + (CHECK_DOTS_C[0] - CHECK_DOTS_B[0]) * 0.25,
                    CHECK_DOTS_B[1] + (CHECK_DOTS_C[1] - CHECK_DOTS_B[1]) * 0.25,
                ],
                [
                    CHECK_DOTS_B[0] + (CHECK_DOTS_C[0] - CHECK_DOTS_B[0]) * 0.5,
                    CHECK_DOTS_B[1] + (CHECK_DOTS_C[1] - CHECK_DOTS_B[1]) * 0.5,
                ],
                [
                    CHECK_DOTS_B[0] + (CHECK_DOTS_C[0] - CHECK_DOTS_B[0]) * 0.75,
                    CHECK_DOTS_B[1] + (CHECK_DOTS_C[1] - CHECK_DOTS_B[1]) * 0.75,
                ],
                CHECK_DOTS_C,
            ];
            let n = (pts.len() - 1) as f64;
            for (i, &pt) in pts.iter().enumerate() {
                let fr = i as f64 / n;
                let head = clamp01(1. - (s - fr) / 0.14) * drawing;
                let dr = clamp01((s - fr) * n + 1.);
                dot(
                    out,
                    f.at(pt),
                    f.u * (1.24 + 0.42 * head),
                    if head > 0.5 { wh } else { gr },
                    0.05 + 0.95 * dr,
                );
            }
        }
        OrbMotion::State(OrbState::Error | OrbState::UpdateFailed) => {
            let s = ease_cubic(age / 0.45);
            let dx = shake(age);
            let drawing = clamp01((1. - s) * 8.);
            let n = 6usize;
            for (pi, path) in [CROSS_DOTS_A, CROSS_DOTS_B].iter().enumerate() {
                for i in 0..=n {
                    if pi == 1 && i == 3 {
                        continue;
                    }
                    let fr = i as f64 / n as f64;
                    let head = clamp01(1. - (s - fr) / 0.14) * drawing;
                    let dr = clamp01((s - fr) * n as f64 + 1.);
                    dot(
                        out,
                        f.at_scaled(along(path, fr), 1., dx),
                        f.u * (1.18 + 0.36 * head),
                        if head > 0.55 { wh } else { rd },
                        0.04 + 0.96 * dr,
                    );
                }
            }
        }
        OrbMotion::State(OrbState::Interrupted) => {
            for x in [-0.34, 0.34] {
                for y in [-0.46, 0., 0.46] {
                    dot(out, f.at([x, y]), f.u * 1.05, text, 0.62);
                }
            }
        }
        OrbMotion::State(OrbState::Stopped) => {
            for pt in [[-0.36, 0.36], [0.36, 0.36], [-0.36, -0.36], [0.36, -0.36]] {
                dot(out, f.at(pt), f.u * 1.18, text, 0.58);
            }
        }
    }
}

pub(super) fn draw_ending(success: bool, slot: f64, age: f64, p: StatePalette, out: &mut Prims) {
    out.size = slot;
    out.strokes.clear();
    out.dots.clear();
    let progress = clamp01(age / if success { 1.1 } else { 0.79 });
    let release = smooth((age - 0.32) / 0.42);
    let scale = 0.84 + 0.16 * release;
    let c = slot / 2.;
    if progress < 1. {
        let count = if success { 10usize } else { 8usize };
        let r = slot
            * 0.428
            * if success {
                0.61 + 0.39 * progress
            } else {
                0.96
            };
        let alpha = if success { 0.84 } else { 0.48 } * (PI * progress).sin().powi(2);
        let offset = if success { 0. } else { 0.5 };
        for i in 0..count {
            let a = (i as f64 + offset) * TAU / count as f64;
            dot(
                out,
                [c + r * a.cos(), c + r * a.sin()],
                slot * 0.043,
                p.accent,
                alpha,
            );
        }
    }
    let mark_start = out.dots.len();
    let mark_motion = if success {
        OrbMotion::State(OrbState::Done)
    } else {
        OrbMotion::State(OrbState::Error)
    };
    let mark_age = if release >= 1. { 10. } else { age };
    draw(mark_motion, slot, (0., mark_age), p, out);
    if (scale - 1.).abs() > 1e-9 {
        for d in &mut out.dots[mark_start..] {
            d.x = c + (d.x - c) * scale;
            d.y = c + (d.y - c) * scale;
            d.r = (d.r * scale).max(0.45);
        }
    }
}
