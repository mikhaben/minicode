use gpui::{Bounds, Hsla, Path, Pixels, Point, Rgba, Window, fill, point, px, size};

use super::pen::{Prims, Stroke, Tri};

const ALPHA_LEVELS: f32 = 32.;
const INVISIBLE: f32 = 1. / 255.;

type InkKey = ([u32; 3], u32);

fn color_key(ink: Rgba, a: f64) -> InkKey {
    let level = (ink.a * a as f32 * ALPHA_LEVELS).round() as u32;
    ([ink.r.to_bits(), ink.g.to_bits(), ink.b.to_bits()], level)
}

fn ink_key(stroke: &Stroke) -> InkKey {
    color_key(stroke.ink, stroke.a)
}

fn tri_key(tri: &Tri) -> InkKey {
    color_key(tri.ink, tri.a)
}

fn key_ink((rgb, level): InkKey) -> Hsla {
    Hsla::from(Rgba {
        r: f32::from_bits(rgb[0]),
        g: f32::from_bits(rgb[1]),
        b: f32::from_bits(rgb[2]),
        a: level as f32 / ALPHA_LEVELS,
    })
}

fn quad(from: Point<Pixels>, to: Point<Pixels>, width: Pixels) -> [Point<Pixels>; 4] {
    let (dx, dy) = ((to.x - from.x).as_f32(), (to.y - from.y).as_f32());
    let length = dx.hypot(dy);
    let (ux, uy) = if length > f32::EPSILON {
        (dx / length, dy / length)
    } else {
        (1., 0.)
    };
    let half = width.as_f32() / 2.;
    let along = point(px(ux * half), px(uy * half));
    let across = point(px(-uy * half), px(ux * half));
    let (start, end) = (from - along, to + along);
    [start + across, end + across, end - across, start - across]
}

pub(super) fn square(bounds: Bounds<Pixels>, side: f64) -> Bounds<Pixels> {
    let side = px(side as f32);
    Bounds::centered_at(bounds.center(), size(side, side))
}

pub fn paint(prims: &Prims, order: &mut Vec<usize>, bounds: Bounds<Pixels>, window: &mut Window) {
    let side = bounds.size.width.min(bounds.size.height);
    let unit = side / prims.size as f32;
    let origin = bounds.center() - point(side / 2., side / 2.);
    let at = |x: f64, y: f64| origin + point(unit * x as f32, unit * y as f32);
    let full = (point(0., 1.), point(0., 1.), point(0., 1.));
    let fringe = px(1. / window.scale_factor());
    let tris = &prims.tris;
    if !tris.is_empty() {
        order.clear();
        let mut sorted = true;
        let mut prev_key: Option<InkKey> = None;
        for (i, tri) in tris.iter().enumerate() {
            let key = tri_key(tri);
            if key.1 > 0 {
                if let Some(prev) = prev_key {
                    sorted &= prev <= key;
                }
                prev_key = Some(key);
                order.push(i);
            }
        }
        if !sorted {
            order.sort_unstable_by_key(|&i| tri_key(&tris[i]));
        }
        let mut run = order.as_slice();
        while let Some(&first) = run.first() {
            let key = tri_key(&tris[first]);
            let len = run
                .iter()
                .take_while(|&&i| tri_key(&tris[i]) == key)
                .count();
            let mut path: Option<Path<Pixels>> = None;
            for &i in &run[..len] {
                let tri = &tris[i];
                let p0 = at(tri.p[0][0], tri.p[0][1]);
                let p1 = at(tri.p[1][0], tri.p[1][1]);
                let p2 = at(tri.p[2][0], tri.p[2][1]);
                let path = path.get_or_insert_with(|| {
                    let mut path = Path::new(p0);
                    path.vertices.reserve(len * 3);
                    path
                });
                path.push_triangle((p0, p1, p2), full);
            }
            if let Some(mut path) = path {
                path.bounds = path.bounds.dilate(fringe);
                window.paint_path(path, key_ink(key));
            }
            run = &run[len..];
        }
    }
    let strokes = &prims.strokes;
    if !strokes.is_empty() {
        order.clear();
        let mut sorted = true;
        let mut prev_key: Option<InkKey> = None;
        for (i, stroke) in strokes.iter().enumerate() {
            let key = ink_key(stroke);
            if key.1 > 0 {
                if let Some(prev) = prev_key {
                    sorted &= prev <= key;
                }
                prev_key = Some(key);
                order.push(i);
            }
        }
        if !sorted {
            order.sort_unstable_by_key(|&i| ink_key(&strokes[i]));
        }
        let mut run = order.as_slice();
        while let Some(&first) = run.first() {
            let key = ink_key(&strokes[first]);
            let len = run
                .iter()
                .take_while(|&&i| ink_key(&strokes[i]) == key)
                .count();
            let mut path: Option<Path<Pixels>> = None;
            for &i in &run[..len] {
                let stroke = &strokes[i];
                let corners = quad(
                    at(stroke.x1, stroke.y1),
                    at(stroke.x2, stroke.y2),
                    unit * stroke.w as f32,
                );
                let path = path.get_or_insert_with(|| {
                    let mut path = Path::new(corners[0]);
                    path.vertices.reserve(len * 6);
                    path
                });
                path.push_triangle((corners[0], corners[1], corners[2]), full);
                path.push_triangle((corners[0], corners[2], corners[3]), full);
            }
            if let Some(mut path) = path {
                path.bounds = path.bounds.dilate(fringe);
                window.paint_path(path, key_ink(key));
            }
            run = &run[len..];
        }
    }
    let dots = &prims.dots;
    if !dots.is_empty() {
        order.clear();
        let mut sorted = true;
        let mut prev_z: Option<f64> = None;
        for (i, dot) in dots.iter().enumerate() {
            if dot.ink.a * dot.a as f32 >= INVISIBLE {
                if let Some(prev) = prev_z {
                    sorted &= prev <= dot.z;
                }
                prev_z = Some(dot.z);
                order.push(i);
            }
        }
        if !order.is_empty() {
            if !sorted {
                order.sort_unstable_by(|&a, &b| dots[a].z.total_cmp(&dots[b].z));
            }
            window.paint_layer(bounds, |window| {
                for &i in order.iter() {
                    let dot = &dots[i];
                    let radius = unit * dot.r as f32;
                    let corner = at(dot.x, dot.y) - point(radius, radius);
                    let ink = Hsla::from(Rgba {
                        a: dot.ink.a * dot.a as f32,
                        ..dot.ink
                    });
                    window.paint_quad(
                        fill(Bounds::new(corner, size(radius * 2., radius * 2.)), ink)
                            .corner_radii(radius),
                    );
                }
            });
        }
    }
}
