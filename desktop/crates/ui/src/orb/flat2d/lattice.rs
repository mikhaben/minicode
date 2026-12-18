use std::f64::consts::{PI, TAU};

use super::*;
use crate::orb::palette::{StatePalette, mix_rgb};
use crate::orb::pen::{Prims, Tri, clamp01, frac};
use crate::orb::{OrbFamily, OrbMotion, OrbState};

pub(super) fn draw(
    motion: OrbMotion,
    slot: f64,
    (t, age): (f64, f64),
    p: StatePalette,
    out: &mut Prims,
) {
    let f = Frame::new(slot, OrbFamily::Lattice);
    let (b1, b2, bv, wh, text) = (p.main, p.accent, p.depth, p.shine, p.guide);
    let (am, rd, gr) = (p.main, p.main, p.main);

    match motion {
        OrbMotion::State(OrbState::Idle) => {
            let v = DIA.map(|pt| f.at(pt));
            let a = 0.14 + 0.08 * (0.5 + 0.5 * (t * 1.4).sin());
            stroke_closed(out, &v, text, a, 1.);
            for pt in v {
                dot(out, pt, f.u * 1.02, text, a + 0.12);
            }
        }
        OrbMotion::State(OrbState::Working) => {
            let center = f.at([0., 0.]);
            for i in 0..2 {
                let phase = frac(t / 2.7 + i as f64 / 2.);
                let v = DIA.map(|pt| f.at_scaled(pt, 0.24 + 0.84 * phase, 0.));
                let alpha = (PI * phase).sin();
                stroke_closed(out, &v, mix_rgb(bv, b2, phase), alpha, 1.12);
                for pt in v {
                    dot(out, pt, f.u * 1.17, b2, alpha);
                }
            }
            dot(out, center, f.u * 1.22, wh, 0.85);
        }
        OrbMotion::State(OrbState::Thinking) => {
            let hub = f.at([0.24 * (t * 3.).sin(), 0.23 * (t * 3.).cos()]);
            let mut verts = [[0.; 2]; 6];
            for (i, slot_v) in verts.iter_mut().enumerate() {
                let a = i as f64 * TAU / 6. + 0.27 * (1.7 * t).sin();
                let rad = 0.87 + 0.06 * (a * 2. - t * 3.).cos();
                *slot_v = f.at([a.sin() * rad, a.cos() * rad]);
            }
            for i in 0..6 {
                let vp = verts[i];
                let vq = verts[(i + 1) % 6];
                let light = (0.5 + 0.5 * (i as f64 * TAU / 6. - t * 3.).cos()).powi(3);
                out.tris.push(Tri {
                    p: [hub, vp, vq],
                    z: -0.1,
                    a: 0.05 + 0.43 * light,
                    ink: b1,
                });
                stroke_seg(out, vp, vq, b2, 0.54 + 0.46 * light, 1.12);
                if i % 2 == 0 {
                    stroke_seg(out, vp, hub, bv, 0.8, 1.);
                }
                dot(
                    out,
                    vp,
                    f.u * (1. + 0.36 * light),
                    mix_rgb(b2, wh, light),
                    1.,
                );
            }
            dot(out, hub, f.u * 1.26, wh, 1.);
        }
        OrbMotion::State(OrbState::Sending) => {
            let top = f.at([0., 0.86]);
            for sign in [-1., 1.] {
                let path = [f.at([sign * 0.74, -0.62]), f.at([0., -0.08]), top];
                stroke_poly(out, &path, b1, 0.46, 1.14);
                dot(out, path[0], f.u * 1.28, b2, 0.9);
                for j in 0..6 {
                    let phase = frac(t / 1.42 - j as f64 * 0.032);
                    let a = (1. - j as f64 / 6.) * smooth(phase * 9.) * smooth((1. - phase) * 9.);
                    dot(
                        out,
                        along(&path, phase),
                        f.u * (1.36 - j as f64 * 0.12),
                        if j > 0 { b2 } else { wh },
                        a,
                    );
                }
            }
            dot(
                out,
                top,
                f.u * (1.32 + 0.46 * (t * TAU / 1.42).cos()),
                b2,
                1.,
            );
        }
        OrbMotion::State(OrbState::Question) => {
            let at = frac((t + 1.4) / 3.4) * 3.4;
            let fade = smooth(at / 0.16) * (1. - smooth((at - 3.) / 0.4));
            let draw_amt = clamp01(at / 0.75);
            stroke_partial(out, &Q_LAT, draw_amt, |q| f.at(q), am, 0.90 * fade, 1.28);
            let total = path_len(&Q_LAT);
            for idx in Q_LAT_JOINTS {
                let before = if idx == 0 {
                    0.
                } else {
                    path_len(&Q_LAT[..=idx])
                };
                let reach = clamp01((draw_amt * total - before) * 7. / total + 1.);
                if reach > 0.05 {
                    dot(
                        out,
                        f.at(Q_LAT[idx]),
                        f.u * 0.96,
                        if reach < 0.95 && draw_amt < 1. {
                            wh
                        } else {
                            am
                        },
                        0.92 * reach * fade,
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
                    f.at(Q_LAT_PT),
                    f.u * (1.32 + 0.2 * pulse),
                    mix_rgb(wh, am, smooth(fv) * (1. - 0.35 * pulse)),
                    smooth(fv * 4.) * (0.9 + 0.1 * pulse) * fade,
                );
            }
        }
        OrbMotion::State(OrbState::Retry) => {
            let v = [
                f.at([-0.74, 0.05]),
                f.at([0., 0.79]),
                f.at([0.8, 0.]),
                f.at([0., -0.79]),
                f.at([-0.46, -0.33]),
            ];
            stroke_poly(out, &v, am, 0.52, 1.1);
            let rev = [v[4], v[3], v[2], v[1], v[0]];
            let phase = frac(t / 2.18);
            stroke_partial(
                out,
                &rev,
                smooth(phase / 0.8),
                |pt| pt,
                am,
                1. - smooth((phase - 0.78) / 0.22),
                1.39,
            );
            stroke_poly(
                out,
                &[f.at([-0.74, 0.55]), v[0], f.at([-0.2, 0.05])],
                am,
                0.97,
                1.31,
            );
            for pt in &v[1..4] {
                dot(out, *pt, f.u * 1.14, am, 0.88);
            }
        }
        OrbMotion::State(OrbState::Reconnect) => {
            let g = gap_wave(t);
            let left = [
                f.at([-0.68 - g * 0.5, 0.44]),
                f.at([-0.14 - g, 0.]),
                f.at([-0.68 - g * 0.5, -0.44]),
            ];
            let right = [
                f.at([0.68 + g * 0.5, 0.44]),
                f.at([0.14 + g, 0.]),
                f.at([0.68 + g * 0.5, -0.44]),
            ];
            stroke_poly(out, &left, text, 0.68, 1.15);
            stroke_poly(out, &right, text, 0.68, 1.15);
            for pt in left.into_iter().chain(right) {
                dot(out, pt, f.u * 0.96, text, 0.78);
            }
            let link = clamp01(1. - (g - 0.08) / 0.14);
            dot(
                out,
                f.at([0., 0.]),
                f.u * (1.02 + 0.45 * link),
                mix_rgb(am, wh, link),
                0.22 + 0.78 * link,
            );
        }
        OrbMotion::State(OrbState::Done) => {
            let s = ease_cubic(age / 0.45);
            let drawing = clamp01((1. - s) * 8.);
            stroke_partial(out, &CHECK_LAT, s, |q| f.at(q), gr, 0.92, 1.32);
            let total = path_len(&CHECK_LAT);
            for (i, &pt) in CHECK_LAT.iter().enumerate() {
                let before = path_len(&CHECK_LAT[..=i]);
                let reach = clamp01((s * total - before) * 8. / total + 1.);
                dot(out, f.at(pt), f.u * 1.52, gr, reach);
            }
            if drawing > 0. {
                dot(
                    out,
                    f.at(along(&CHECK_LAT, s)),
                    f.u * 1.78,
                    wh,
                    0.8 * drawing,
                );
            }
        }
        OrbMotion::State(OrbState::Error) => {
            let s = ease_cubic(age / 0.45);
            let dx = shake(age);
            let drawing = clamp01((1. - s) * 8.);
            for path in [CROSS_LAT_A, CROSS_LAT_B] {
                stroke_partial(out, &path, s, |q| f.at_scaled(q, 1., dx), rd, 0.92, 1.3);
                let total = path_len(&path);
                for (i, &pt) in path.iter().enumerate() {
                    let before = path_len(&path[..=i]);
                    let reach = clamp01((s * total - before) * 8. / total + 1.);
                    dot(out, f.at_scaled(pt, 1., dx), f.u * 1.46, rd, reach);
                }
                if drawing > 0. {
                    dot(
                        out,
                        f.at_scaled(along(&path, s), 1., dx),
                        f.u * 1.7,
                        wh,
                        0.75 * drawing,
                    );
                }
            }
            dot(out, f.at_scaled([0., 0.], 1., dx), f.u * 1.52, rd, s);
        }
        OrbMotion::State(OrbState::Interrupted) => {
            for x in [-0.34, 0.34] {
                let a_pt = f.at([x, 0.50]);
                let b_pt = f.at([x, -0.50]);
                stroke_seg(out, a_pt, b_pt, text, 0.55, 1.18);
                dot(out, a_pt, f.u * 1.08, text, 0.68);
                dot(out, b_pt, f.u * 1.08, text, 0.68);
            }
        }
        OrbMotion::State(OrbState::Stopped) => {
            let left = f.at([-0.48, 0.]);
            let right = f.at([0.48, 0.]);
            stroke_seg(out, left, right, text, 0.46, 1.18);
            dot(out, left, f.u * 1.32, text, 0.6);
            dot(out, right, f.u * 1.32, text, 0.6);
        }
        _ => {}
    }
}
