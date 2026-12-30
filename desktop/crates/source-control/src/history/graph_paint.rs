use gpui::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, fill, point, px, size};
use minicode_app_client::rules::git_rules::graph::{HistoryItemGraph, NodeStyle};

use super::lane_color;

const HALO_MIX: f32 = 0.25;

pub(super) fn paint_graph(
    graph: &HistoryItemGraph,
    bounds: Bounds<Pixels>,
    background: Hsla,
    window: &mut Window,
) {
    let origin = bounds.origin;
    for path in &graph.paths {
        stroke_path(
            &path.d,
            origin,
            path.stroke_width,
            lane_color(path.color),
            window,
        );
    }
    let node = &graph.node;
    let centre = origin + point(px(node.cx), px(node.cy));
    let color = lane_color(node.color);
    match node.style {
        NodeStyle::Ring { stroke_width } => {
            disc(centre, node.r, color, window);
            disc(centre, node.r - stroke_width, background, window);
        }
        NodeStyle::Haloed { halo } => {
            disc(
                centre,
                halo,
                background.blend(color.opacity(HALO_MIX)),
                window,
            );
            disc(centre, node.r, color, window);
        }
        NodeStyle::Plain => disc(centre, node.r, color, window),
    }
}

fn disc(centre: Point<Pixels>, r: f32, color: Hsla, window: &mut Window) {
    window.paint_quad(
        fill(
            Bounds::new(centre - point(px(r), px(r)), size(px(r * 2.), px(r * 2.))),
            color,
        )
        .corner_radii(px(r)),
    );
}

fn stroke_path(d: &str, origin: Point<Pixels>, width: f32, color: Hsla, window: &mut Window) {
    let mut builder = PathBuilder::stroke(px(width));
    let mut tokens = d.split_whitespace();
    let mut at = point(0f32, 0f32);
    let to = |p: Point<f32>| origin + point(px(p.x), px(p.y));
    let num = |tokens: &mut std::str::SplitWhitespace| -> f32 {
        tokens
            .next()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0.)
    };
    let pair = |tokens: &mut std::str::SplitWhitespace| point(num(tokens), num(tokens));
    while let Some(command) = tokens.next() {
        match command {
            "M" => {
                at = pair(&mut tokens);
                builder.move_to(to(at));
            }
            "V" => {
                at.y = num(&mut tokens);
                builder.line_to(to(at));
            }
            "C" => {
                let (first, second) = (pair(&mut tokens), pair(&mut tokens));
                at = pair(&mut tokens);
                builder.cubic_bezier_to(to(at), to(first), to(second));
            }
            _ => {}
        }
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}
