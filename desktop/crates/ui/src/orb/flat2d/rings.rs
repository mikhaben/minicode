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
    let f = Frame::new(slot, OrbFamily::Rings);
    let r = f.r * 0.86;
    let c = f.c;
    let (b1, b2, bv, bt, bg, wh, text) = (
        p.main, p.accent, p.depth, p.accent, p.depth, p.shine, p.guide,
    );
    let (am, rd, gr) = (p.main, p.main, p.main);

    match motion {
        OrbMotion::TodoPending | OrbMotion::State(OrbState::Idle) => {
            let a = if motion == OrbMotion::State(OrbState::Idle) {
                0.16 + 0.08 * (0.5 + 0.5 * (t * 1.4).sin())
            } else {
                0.25
            };
            stroke_circle(out, c, c, r, text, a, 1.2);
        }
        OrbMotion::State(OrbState::Working | OrbState::Thinking) => {
            stroke_circle(out, c, c, r, text, 0.11, 1.05);
            let a1 = t * 1.9;
            let s1 = 1.8 + 0.65 * (t * 1.6).sin();
            stroke_arc(out, c, c, r, r, a1, a1 + s1, b2, 0.95, 1.5);
            let a2 = -t * 2.35 + 1.4;
            let s2 = 1.9 + 0.55 * (t * 1.9).cos();
            stroke_arc(out, c, c, r * 0.62, r * 0.62, a2, a2 + s2, bv, 0.9, 1.32);
            let a3 = t * 2.9 + 3.1;
            stroke_arc(out, c, c, r * 0.30, r * 0.30, a3, a3 + 2.4, b1, 0.88, 1.2);
        }
        OrbMotion::State(OrbState::Background) => {
            stroke_circle(out, c, c, r, text, 0.14, 1.15);
            let a1 = t * 1.05;
            stroke_arc(out, c, c, r, r, a1, a1 + 1.1, b1, 0.62, 1.45);
        }
        OrbMotion::State(OrbState::Writing) => {
            stroke_circle(out, c, c, r, text, 0.14, 1.1);
            let fv = frac(t * 0.48);
            let span = (TAU * smooth(clamp01(fv / 0.82))).max(0.08);
            let fade = smooth(fv * 10.) * (1. - smooth((fv - 0.8) / 0.2));
            let a0 = -PI / 2.;
            stroke_arc(out, c, c, r, r, a0, a0 + span, b2, 0.92 * fade, 1.48);
        }
        OrbMotion::State(OrbState::Reading) => {
            stroke_circle(out, c, c, r, b1, 0.24, 1.1);
            let ys = [0.46, 0.0, -0.46];
            let scan = 0.46 * (PI * t * 0.55).cos();
            for (i, &y) in ys.iter().enumerate() {
                let near = (-((y - scan).powi(2)) / 0.10).exp();
                let hw = if i == 1 { 0.58 } else { 0.44 };
                stroke_seg(
                    out,
                    f.at([-hw, y]),
                    f.at([hw, y]),
                    mix_rgb(mix_rgb(b1, bt, near), wh, near.powi(3)),
                    0.34 + 0.66 * near,
                    1.25 + 0.35 * near,
                );
            }
        }
        OrbMotion::State(OrbState::Exploring) => {
            stroke_circle(out, c, c, r, bt, 0.36, 1.15);
            let a = t * 1.75;
            stroke_arc(out, c, c, r, r, a - 0.9, a, b2, 0.92, 1.45);
            stroke_seg(
                out,
                [c, c],
                [c + a.cos() * r, c + a.sin() * r],
                bt,
                0.72,
                1.15,
            );
        }
        OrbMotion::State(OrbState::Editing) => {
            stroke_circle(out, c, c, r, text, 0.16, 1.15);
            let len_a = (0.15 + 0.72 * (0.5 - 0.5 * (t * 2.2).cos())) * TAU;
            let a0 = -PI / 2.;
            stroke_arc(out, c, c, r, r, a0, a0 + len_a, bv, 0.94, 1.5);
        }
        OrbMotion::State(OrbState::Running) => {
            let (a1, a2) = (t * 3.4, -t * 2.6);
            stroke_arc(out, c, c, r, r, a1, a1 + 2.1, b2, 0.95, 1.55);
            stroke_arc(out, c, c, r * 0.52, r * 0.52, a2, a2 + 1.9, bg, 0.88, 1.35);
        }
        OrbMotion::State(OrbState::BackgroundCommand) => {
            stroke_circle(out, c, c, r * 0.86, b1, 0.42, 1.15);
            let a = t * 0.95;
            let (mx, my) = (c + a.cos() * r * 0.86, c + a.sin() * r * 0.86);
            stroke_circle(out, mx, my, r * 0.24, b2, 0.95, 1.25);
        }
        OrbMotion::State(OrbState::Web) => {
            stroke_circle(out, c, c, r, b1, 0.78, 1.25);
            stroke_seg(out, [c - r, c], [c + r, c], bt, 0.55, 1.05);
            let rx = (t * 1.35).cos().abs().max(0.12) * r;
            stroke_arc(out, c, c, rx, r, 0., TAU, b2, 0.92, 1.25);
        }
        OrbMotion::State(OrbState::Tool) => {
            for i in 0..6 {
                let a0 = t * 1.1 + (i as f64 / 6.) * TAU;
                stroke_arc(out, c, c, r, r, a0, a0 + 0.58, b2, 0.92, 1.45);
            }
            for j in 0..4 {
                let a0 = -t * 1.8 + (j as f64 / 4.) * TAU;
                stroke_arc(out, c, c, r * 0.52, r * 0.52, a0, a0 + 0.82, b1, 0.85, 1.25);
            }
        }
        OrbMotion::State(OrbState::Agents) => {
            stroke_circle(out, c, c, r * 0.58, text, 0.14, 1.0);
            for (g, ink) in [b2, bv].into_iter().enumerate() {
                let a = (t - 1.35) * 1.25 + g as f64 * PI;
                stroke_circle(
                    out,
                    c + a.cos() * r * 0.56,
                    c + a.sin() * r * 0.56,
                    r * 0.36,
                    ink,
                    0.95,
                    1.35,
                );
            }
        }
        OrbMotion::State(OrbState::Compacting) => {
            for j in 0..3 {
                let fv = frac(t * 0.52 + j as f64 / 3.);
                let rr = (r * (1. - fv)).max(0.6);
                stroke_circle(
                    out,
                    c,
                    c,
                    rr,
                    if j == 0 { bv } else { b2 },
                    (PI * fv).sin() * 0.92,
                    1.3,
                );
            }
        }
        OrbMotion::State(OrbState::Sending) => {
            for j in 0..3 {
                let fv = frac(t * 0.68 + j as f64 / 3.);
                let cy_arc = -0.82 + fv * 0.88;
                let rad = r * (0.34 + 0.62 * fv);
                let span = (0.48 - 0.16 * fv) * PI;
                let env = (PI * fv).sin();
                let ink = mix_rgb(mix_rgb(b1, b2, fv), wh, smooth((fv - 0.55) / 0.25));
                stroke_arc(
                    out,
                    c,
                    c - cy_arc * f.r,
                    rad,
                    rad,
                    -PI / 2. - span,
                    -PI / 2. + span,
                    ink,
                    env,
                    1.42,
                );
            }
        }
        OrbMotion::TodoWorking => {
            let segs = 4;
            let filled = fill_phase(t * 0.72) * segs as f64;
            for i in 0..segs {
                let a0 = -PI / 2. + (i as f64 / segs as f64) * TAU + 0.16;
                let a1 = -PI / 2. + ((i + 1) as f64 / segs as f64) * TAU - 0.16;
                let amt = clamp01(filled - i as f64);
                let ink = mix_rgb(text, mix_rgb(b2, b1, amt), smooth(amt * 3.));
                stroke_arc(
                    out,
                    c,
                    c,
                    r,
                    r,
                    a0,
                    a1,
                    ink,
                    0.16 + 0.84 * amt,
                    1.35 + 0.3 * (PI * amt).sin(),
                );
            }
        }
        OrbMotion::State(OrbState::Updating) => {
            let fv = frac(t / 2.2);
            let shut = (fv * PI).sin();
            let rot = t * 1.1;
            for ring in 0..2 {
                let rr = if ring == 0 { r } else { r * 0.56 };
                let span = (0.32 + 0.62 * shut) * PI;
                for k in 0..2 {
                    let a0 = rot * if ring == 0 { 1. } else { -1.3 } + k as f64 * PI;
                    stroke_arc(
                        out,
                        c,
                        c,
                        rr,
                        rr,
                        a0,
                        a0 + span,
                        if ring == 0 { b1 } else { b2 },
                        0.55 + 0.45 * shut,
                        if ring == 0 { 1.4 } else { 1.25 },
                    );
                }
            }
        }
        OrbMotion::State(OrbState::Attention) => {
            let pv = 0.65 + 0.35 * (t * 4.2).sin();
            stroke_circle(out, c, c, r * (0.92 + 0.06 * pv), am, 0.55 + 0.4 * pv, 1.45);
            stroke_circle(out, c, c, r * (0.28 + 0.16 * pv), am, 0.55 + 0.4 * pv, 1.45);
        }
        OrbMotion::State(OrbState::Question) => {
            let at = frac((t + 1.4) / 3.4) * 3.4;
            let fade = smooth(at / 0.16) * (1. - smooth((at - 3.) / 0.4));
            let draw_amt = clamp01(at / 0.75);
            stroke_partial(out, &*Q_RINGS, draw_amt, |q| f.at(q), am, 0.92 * fade, 1.55);
            if at > 0.78 {
                let fv = ((at - 0.78) / 0.45).min(1.);
                let pulse = if fv < 1. {
                    1.
                } else {
                    0.5 + 0.5 * (at * 5.5).sin()
                };
                dot(
                    out,
                    f.at(Q_RINGS_PT),
                    f.u * (1.34 + 0.22 * pulse),
                    am,
                    smooth(fv * 4.) * (0.88 + 0.12 * pulse) * fade,
                );
            }
        }
        OrbMotion::State(OrbState::Limit) => {
            stroke_circle(out, c, c, r, text, 0.14, 1.25);
            let end_a = -PI / 2. + TAU * 0.82;
            stroke_arc(
                out,
                c,
                c,
                r,
                r,
                -PI / 2.,
                end_a,
                am,
                0.82 + 0.16 * (t * 3.).sin(),
                1.5,
            );
        }
        OrbMotion::State(OrbState::Retry) => {
            let a0 = step_turn(t, 1.5) * (TAU / 3.) - PI / 2.;
            stroke_arc(out, c, c, r, r, a0, a0 + TAU * 0.68, am, 0.9, 1.45);
        }
        OrbMotion::State(OrbState::Reconnect) => {
            let off = gap_wave(t) * f.r * 0.85;
            stroke_arc(
                out,
                c - off,
                c,
                r * 0.72,
                r * 0.72,
                PI * 0.62,
                PI * 1.38,
                text,
                0.72,
                1.35,
            );
            stroke_arc(
                out,
                c + off,
                c,
                r * 0.72,
                r * 0.72,
                -PI * 0.38,
                PI * 0.38,
                text,
                0.72,
                1.35,
            );
        }
        OrbMotion::State(OrbState::Done | OrbState::Updated) => {
            let s = ease_cubic(age / 0.5);
            let from = -PI / 2.;
            stroke_arc(
                out,
                c,
                c,
                r,
                r,
                from,
                from + (TAU * s).max(0.05),
                gr,
                0.92,
                1.3,
            );
            let dr = ease_cubic((s - 0.35) / 0.65);
            if dr > 0. {
                stroke_partial(
                    out,
                    &CHECK_RING,
                    dr,
                    |q| f.at_scaled(q, 0.58, 0.),
                    gr,
                    1.,
                    1.5,
                );
            }
        }
        OrbMotion::State(OrbState::Error | OrbState::UpdateFailed) => {
            let s = ease_cubic(age / 0.5);
            let dx = shake(age);
            let from = PI * 0.3;
            stroke_arc(
                out,
                c + dx * f.r,
                c,
                r,
                r,
                from,
                from + (TAU * 0.8 * s).max(0.05),
                rd,
                0.88,
                1.3,
            );
            let dr = ease_cubic((s - 0.35) / 0.65);
            if dr > 0. {
                for path in [CROSS_RING_A, CROSS_RING_B] {
                    stroke_partial(out, &path, dr, |q| f.at_scaled(q, 0.60, dx), rd, 1., 1.45);
                }
            }
        }
        OrbMotion::State(OrbState::Interrupted) => {
            for (a0, a1) in [(PI * 0.62, PI * 1.38), (-PI * 0.38, PI * 0.38)] {
                stroke_arc(out, c, c, r * 0.9, r * 0.9, a0, a1, text, 0.6, 1.35);
            }
        }
        OrbMotion::State(OrbState::Stopped) => {
            stroke_circle(out, c, c, r, text, 0.28, 1.2);
            stroke_seg(out, f.at([-0.38, 0.]), f.at([0.38, 0.]), text, 0.58, 1.45);
        }
    }
}
