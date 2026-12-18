use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

use gpui::Rgba;

use super::pen::{Dot, Prims, Stroke, clamp01, ease};

pub const MORPH: f64 = 0.75;
const STAGGER: f64 = 0.3;

type At = [f64; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Same,
    Other,
    Centre,
}

#[derive(Clone, Copy, Debug)]
struct Pair {
    from: usize,
    to: usize,
    from_source: Source,
    to_source: Source,
    from_share: usize,
    to_share: usize,
    flip: bool,
    delay: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Matches {
    dots: Vec<Pair>,
    strokes: Vec<Pair>,
}

fn dot_at(dot: &Dot) -> At {
    [dot.x, dot.y]
}

fn stroke_at(stroke: &Stroke) -> At {
    [(stroke.x1 + stroke.x2) / 2., (stroke.y1 + stroke.y2) / 2.]
}

fn into_size_of(a: &Prims, b: &Prims) -> f64 {
    if a.size > 0. { b.size / a.size } else { 1. }
}

fn scaled(p: At, k: f64) -> At {
    [p[0] * k, p[1] * k]
}

fn scaled_dot(dot: Dot, k: f64) -> Dot {
    Dot {
        x: dot.x * k,
        y: dot.y * k,
        r: dot.r * k,
        ..dot
    }
}

fn scaled_stroke(stroke: Stroke, k: f64) -> Stroke {
    Stroke {
        x1: stroke.x1 * k,
        y1: stroke.y1 * k,
        x2: stroke.x2 * k,
        y2: stroke.y2 * k,
        w: stroke.w * k,
        ..stroke
    }
}

fn d2(p: At, q: At) -> f64 {
    (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)
}

fn nearest(p: At, pool: &[At]) -> usize {
    let mut best = 0;
    let mut best_d = f64::INFINITY;
    for (i, q) in pool.iter().enumerate() {
        let d = d2(p, *q);
        if d < best_d {
            best_d = d;
            best = i;
        }
    }
    best
}

fn pair_up(a: &[At], b: &[At]) -> Vec<(usize, usize)> {
    let fewer = a.len() <= b.len();
    let (small, large) = if fewer { (a, b) } else { (b, a) };
    let mut used = vec![false; large.len()];
    let mut out = Vec::with_capacity(large.len());
    let oriented = |s: usize, l: usize| if fewer { (s, l) } else { (l, s) };
    for (i, p) in small.iter().enumerate() {
        let mut best = 0;
        let mut best_d = f64::INFINITY;
        for (j, q) in large.iter().enumerate() {
            if !used[j] {
                let d = d2(*p, *q);
                if d < best_d {
                    best_d = d;
                    best = j;
                }
            }
        }
        used[best] = true;
        out.push(oriented(i, best));
    }
    for (j, q) in large.iter().enumerate() {
        if !used[j] {
            out.push(oriented(nearest(*q, small), j));
        }
    }
    out
}

struct Pools {
    a: Vec<At>,
    b: Vec<At>,
    other_a: Vec<At>,
    other_b: Vec<At>,
}

fn match_pool(pools: Pools, centre: f64, flip: impl Fn(usize, usize) -> bool) -> Vec<Pair> {
    let Pools {
        a,
        b,
        other_a,
        other_b,
    } = pools;
    let pairs: Vec<(usize, usize, Source, Source)> = if !a.is_empty() && !b.is_empty() {
        pair_up(&a, &b)
            .into_iter()
            .map(|(i, j)| (i, j, Source::Same, Source::Same))
            .collect()
    } else if !b.is_empty() {
        b.iter()
            .enumerate()
            .map(|(j, p)| {
                if other_a.is_empty() {
                    (0, j, Source::Centre, Source::Same)
                } else {
                    (nearest(*p, &other_a), j, Source::Other, Source::Same)
                }
            })
            .collect()
    } else if !a.is_empty() {
        a.iter()
            .enumerate()
            .map(|(i, p)| {
                if other_b.is_empty() {
                    (i, 0, Source::Same, Source::Centre)
                } else {
                    (i, nearest(*p, &other_b), Source::Same, Source::Other)
                }
            })
            .collect()
    } else {
        return Vec::new();
    };
    let mut from_counts: HashMap<usize, usize> = HashMap::new();
    let mut to_counts: HashMap<usize, usize> = HashMap::new();
    for (i, j, from_source, to_source) in &pairs {
        if *from_source == Source::Same {
            *from_counts.entry(*i).or_default() += 1;
        }
        if *to_source == Source::Same {
            *to_counts.entry(*j).or_default() += 1;
        }
    }
    pairs
        .into_iter()
        .map(|(i, j, from_source, to_source)| {
            let from = match from_source {
                Source::Same => a[i],
                Source::Other => other_a[i],
                Source::Centre => [centre, centre],
            };
            let turn = ((from[1] - centre).atan2(from[0] - centre) + PI) / TAU;
            Pair {
                from: i,
                to: j,
                from_source,
                to_source,
                from_share: if from_source == Source::Same {
                    from_counts[&i]
                } else {
                    1
                },
                to_share: if to_source == Source::Same {
                    to_counts[&j]
                } else {
                    1
                },
                flip: from_source == Source::Same && to_source == Source::Same && flip(i, j),
                delay: STAGGER * turn,
            }
        })
        .collect()
}

pub fn match_prims(a: &Prims, b: &Prims) -> Matches {
    let centre = b.size / 2.;
    let k = into_size_of(a, b);
    let dots = match_pool(
        Pools {
            a: a.dots.iter().map(|d| scaled(dot_at(d), k)).collect(),
            b: b.dots.iter().map(dot_at).collect(),
            other_a: a.strokes.iter().map(|s| scaled(stroke_at(s), k)).collect(),
            other_b: b.strokes.iter().map(stroke_at).collect(),
        },
        centre,
        |_, _| false,
    );
    let strokes = match_pool(
        Pools {
            a: a.strokes.iter().map(|s| scaled(stroke_at(s), k)).collect(),
            b: b.strokes.iter().map(stroke_at).collect(),
            other_a: a.dots.iter().map(|d| scaled(dot_at(d), k)).collect(),
            other_b: b.dots.iter().map(dot_at).collect(),
        },
        centre,
        |i, j| {
            let (p, q) = (&scaled_stroke(a.strokes[i], k), &b.strokes[j]);
            let crossed =
                d2([p.x1, p.y1], [q.x2, q.y2]).sqrt() + d2([p.x2, p.y2], [q.x1, q.y1]).sqrt();
            let straight =
                d2([p.x1, p.y1], [q.x1, q.y1]).sqrt() + d2([p.x2, p.y2], [q.x2, q.y2]).sqrt();
            crossed < straight
        },
    );
    Matches { dots, strokes }
}

fn share(alpha: f64, count: usize) -> f64 {
    if count > 1 {
        1. - (1. - alpha).powf(1. / count as f64)
    } else {
        alpha
    }
}

fn take_dot(p: &Prims, i: usize, source: Source, neutral: Rgba) -> Option<Dot> {
    let centre = p.size / 2.;
    match source {
        Source::Same => (!p.dots.is_empty()).then(|| p.dots[i % p.dots.len()]),
        Source::Other => (!p.strokes.is_empty()).then(|| {
            let s = p.strokes[i % p.strokes.len()];
            let [x, y] = stroke_at(&s);
            Dot {
                x,
                y,
                z: s.z,
                r: s.w * 0.6,
                a: 0.,
                ink: s.ink,
            }
        }),
        Source::Centre => Some(Dot {
            x: centre,
            y: centre,
            z: 0.,
            r: 0.5,
            a: 0.,
            ink: neutral,
        }),
    }
}

fn take_stroke(p: &Prims, i: usize, source: Source, neutral: Rgba) -> Option<Stroke> {
    let centre = p.size / 2.;
    match source {
        Source::Same => (!p.strokes.is_empty()).then(|| p.strokes[i % p.strokes.len()]),
        Source::Other => (!p.dots.is_empty()).then(|| {
            let d = p.dots[i % p.dots.len()];
            Stroke {
                x1: d.x,
                y1: d.y,
                x2: d.x,
                y2: d.y,
                z: d.z,
                w: d.r * 1.2,
                a: 0.,
                ink: d.ink,
            }
        }),
        Source::Centre => Some(Stroke {
            x1: centre,
            y1: centre,
            x2: centre,
            y2: centre,
            z: 0.,
            w: 0.8,
            a: 0.,
            ink: neutral,
        }),
    }
}

fn lerp(a: f64, b: f64, e: f64) -> f64 {
    a + (b - a) * e
}

fn lerp_ink(a: Rgba, b: Rgba, e: f64) -> Rgba {
    let e = e as f32;
    Rgba {
        r: a.r + (b.r - a.r) * e,
        g: a.g + (b.g - a.g) * e,
        b: a.b + (b.b - a.b) * e,
        a: a.a + (b.a - a.a) * e,
    }
}

fn shared_alpha(a: f64, b: f64, pair: &Pair, e: f64) -> f64 {
    let from = share(a, pair.from_share);
    from + (share(b, pair.to_share) - from) * e
}

fn progress(f: f64, pair: &Pair) -> f64 {
    ease(clamp01((f - pair.delay) / (1. - STAGGER)))
}

pub fn lerp_into(a: &Prims, b: &Prims, matches: &Matches, f: f64, neutral: Rgba, out: &mut Prims) {
    out.size = b.size;
    let k = into_size_of(a, b);
    out.dots.clear();
    out.dots.extend(matches.dots.iter().filter_map(|pair| {
        let from = scaled_dot(take_dot(a, pair.from, pair.from_source, neutral)?, k);
        let to = take_dot(b, pair.to, pair.to_source, neutral)?;
        let e = progress(f, pair);
        Some(Dot {
            x: lerp(from.x, to.x, e),
            y: lerp(from.y, to.y, e),
            z: lerp(from.z, to.z, e),
            r: lerp(from.r, to.r, e),
            a: shared_alpha(from.a, to.a, pair, e),
            ink: lerp_ink(from.ink, to.ink, e),
        })
    }));
    out.strokes.clear();
    out.strokes
        .extend(matches.strokes.iter().filter_map(|pair| {
            let from = scaled_stroke(take_stroke(a, pair.from, pair.from_source, neutral)?, k);
            let mut to = take_stroke(b, pair.to, pair.to_source, neutral)?;
            if pair.flip {
                (to.x1, to.y1, to.x2, to.y2) = (to.x2, to.y2, to.x1, to.y1);
            }
            let e = progress(f, pair);
            Some(Stroke {
                x1: lerp(from.x1, to.x1, e),
                y1: lerp(from.y1, to.y1, e),
                x2: lerp(from.x2, to.x2, e),
                y2: lerp(from.y2, to.y2, e),
                z: lerp(from.z, to.z, e),
                w: lerp(from.w, to.w, e),
                a: shared_alpha(from.a, to.a, pair, e),
                ink: lerp_ink(from.ink, to.ink, e),
            })
        }));
    out.tris.clear();
    let e = ease(clamp01(f));
    if e < 1. {
        out.tris.extend(a.tris.iter().map(|tri| super::pen::Tri {
            p: [
                [tri.p[0][0] * k, tri.p[0][1] * k],
                [tri.p[1][0] * k, tri.p[1][1] * k],
                [tri.p[2][0] * k, tri.p[2][1] * k],
            ],
            z: tri.z,
            a: tri.a * (1. - e),
            ink: tri.ink,
        }));
    }
    if e > 0. {
        out.tris.extend(b.tris.iter().map(|tri| super::pen::Tri {
            p: tri.p,
            z: tri.z,
            a: tri.a * e,
            ink: tri.ink,
        }));
    }
}
