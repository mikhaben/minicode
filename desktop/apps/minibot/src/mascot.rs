use std::borrow::Cow;
use std::f64::consts::PI;
use std::sync::LazyLock;

use gpui::{
    AnyElement, AssetSource, ElementId, Hsla, IntoElement, ParentElement, Pixels, Rgba,
    SharedString, Styled, div, px, svg,
};
use minicode_theme::{MiniTokens, Rgb};
use minicode_ui::icon;
use minicode_ui::motion::{Rate, looping};

use crate::motion::{LOOK_PERIOD, look};

const ASSET_PREFIX: &str = "mascot/";
const LINE_WIDTH: f64 = 2.2;
const EYE_GAP: f64 = 9.5;
const EYE_WIDTH: f64 = 9.;
const EYE_HEIGHT: f64 = 20.;
const EYE_RADIUS: f64 = 4.5;
const POLAR_STEPS: usize = 120;
const TASK_ID: &str = "task";
const TASK_BODY: &str = r#"x="2" y="2.5" width="34" height="32" rx="14""#;
const TASK_EYE_XS: [f64; 2] = [12.2, 21.6];
const TASK_EYE_Y: f64 = 11.;
const TASK_EYE_WIDTH: f64 = 4.6;
const TASK_EYE_HEIGHT: f64 = 10.5;
const TASK_EYE_RADIUS: f64 = 2.3;

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub id: &'static str,
    pub name: &'static str,
    pub d: String,
    pub eyes: (f64, f64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EyeRect {
    pub x: f64,
    pub y: f64,
}

fn f2(value: f64) -> String {
    format!("{value:.2}")
}

fn round_poly(points: &[(f64, f64)], radius: f64) -> String {
    let count = points.len() as f64;
    let cx = points.iter().map(|point| point.0).sum::<f64>() / count;
    let cy = points.iter().map(|point| point.1).sum::<f64>() / count;
    let outward = |p: (f64, f64), q: (f64, f64)| {
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        let len = dx.hypot(dy);
        let (mut nx, mut ny) = (dy / len, -dx / len);
        if ((p.0 + q.0) / 2. - cx) * nx + ((p.1 + q.1) / 2. - cy) * ny < 0. {
            nx = -nx;
            ny = -ny;
        }
        (nx, ny)
    };
    let mut d = String::new();
    for (i, &p) in points.iter().enumerate() {
        let q = points[(i + 1) % points.len()];
        let r = points[(i + 2) % points.len()];
        let (nx, ny) = outward(p, q);
        let (mx, my) = outward(q, r);
        let a = (p.0 + radius * nx, p.1 + radius * ny);
        let b = (q.0 + radius * nx, q.1 + radius * ny);
        let c = (q.0 + radius * mx, q.1 + radius * my);
        let sweep = u8::from((b.0 - q.0) * (c.1 - q.1) - (b.1 - q.1) * (c.0 - q.0) > 0.);
        d.push_str(&format!(
            "{}{} {}L{} {}A{radius} {radius} 0 0 {sweep} {} {}",
            if i == 0 { "M" } else { "L" },
            f2(a.0),
            f2(a.1),
            f2(b.0),
            f2(b.1),
            f2(c.0),
            f2(c.1),
        ));
    }
    d + "Z"
}

fn polar(cx: f64, cy: f64, radius: impl Fn(f64) -> f64) -> String {
    let points: Vec<String> = (0..POLAR_STEPS)
        .map(|i| {
            let a = i as f64 / POLAR_STEPS as f64 * PI * 2.;
            format!(
                "{} {}",
                f2(cx + radius(a) * a.cos()),
                f2(cy + radius(a) * a.sin())
            )
        })
        .collect();
    format!("M{}Z", points.join("L"))
}

fn bean() -> String {
    let angle = -10. * PI / 180.;
    let (x, y) = (46. * angle.cos(), 46. * angle.sin());
    format!(
        "M{} {}A46 35 -10 1 0 {} {}A46 35 -10 1 0 {} {}Z",
        50. + x,
        52. + y,
        50. - x,
        52. - y,
        50. + x,
        52. + y
    )
}

pub static SHAPES: LazyLock<Vec<Shape>> = LazyLock::new(|| {
    let shape = |id, name, d: String, eyes| Shape { id, name, d, eyes };
    vec![
        shape("circle", "Circle", "M94 50A44 44 0 1 0 6 50A44 44 0 1 0 94 50Z".into(), (56., 44.)),
        shape(
            "squircle",
            "Squircle",
            "M39 7H61A32 32 0 0 1 93 39V61A32 32 0 0 1 61 93H39A32 32 0 0 1 7 61V39A32 32 0 0 1 39 7Z".into(),
            (55., 44.),
        ),
        shape(
            "triangle",
            "Triangle",
            round_poly(&[(24., 16.), (86., 48.), (30., 86.)], 10.),
            (50., 49.),
        ),
        shape("bean", "Bean", bean(), (57., 46.)),
        shape(
            "arch",
            "Arch",
            "M10 52 A40 40 0 0 1 90 52 V78 A12 12 0 0 1 78 90 H22 A12 12 0 0 1 10 78 Z".into(),
            (53., 54.),
        ),
        shape(
            "blob",
            "Blob",
            polar(50., 50., |a| 39. + 4. * (3. * a + 1.).sin() + 3. * (2. * a - 0.5).cos()),
            (55., 45.),
        ),
        shape("flower", "Flower", polar(50., 50., |a| 39. + 6. * (8. * a).cos()), (55., 46.)),
        shape(
            "star",
            "Star",
            polar(50., 52., |a| 36. + 9. * (5. * (a + PI / 2.)).cos()),
            (52., 50.),
        ),
        shape(
            "drop",
            "Drop",
            polar(47., 53., |a| 34. + 15. * 0_f64.max((a + PI / 4.).cos()).powi(3)),
            (50., 54.),
        ),
        shape(
            "pill",
            "Pill",
            polar(50., 50., |a| {
                1. / ((a.cos().abs() / 33.).powf(2.6) + (a.sin().abs() / 45.).powf(2.6))
                    .powf(1. / 2.6)
            }),
            (55., 42.),
        ),
    ]
});

pub fn shape(id: Option<&str>) -> &'static Shape {
    id.and_then(|id| SHAPES.iter().find(|shape| shape.id == id))
        .unwrap_or(&SHAPES[1])
}

pub fn eye_rects(shape: &Shape) -> [EyeRect; 2] {
    let (x, y) = shape.eyes;
    [x - EYE_GAP, x + EYE_GAP].map(|x| EyeRect {
        x: x - EYE_WIDTH / 2.,
        y: y - EYE_HEIGHT / 2.,
    })
}

fn document(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">{body}</svg>"#)
}

fn shape_svg(shape: &Shape, layer: &str) -> Option<String> {
    let d = &shape.d;
    Some(document(&match layer {
        "body" => format!(r#"<path d="{d}"/>"#),
        "line" => format!(r#"<path d="{d}" fill="none" stroke="currentColor" stroke-width="{LINE_WIDTH}"/>"#),
        "eyes" => eye_rects(shape)
            .iter()
            .map(|eye| {
                format!(
                    r#"<rect x="{}" y="{}" width="{EYE_WIDTH}" height="{EYE_HEIGHT}" rx="{EYE_RADIUS}"/>"#,
                    eye.x, eye.y
                )
            })
            .collect(),
        _ => return None,
    }))
}

fn task_svg(layer: &str) -> Option<String> {
    let body = match layer {
        "body" => format!("<rect {TASK_BODY}/>"),
        "line" => format!(
            r#"<rect {TASK_BODY} fill="none" stroke="currentColor" stroke-width="{LINE_WIDTH}"/>"#
        ),
        "eyes" => TASK_EYE_XS
            .iter()
            .map(|x| {
                format!(
                    r#"<rect x="{x}" y="{TASK_EYE_Y}" width="{TASK_EYE_WIDTH}" height="{TASK_EYE_HEIGHT}" rx="{TASK_EYE_RADIUS}"/>"#
                )
            })
            .collect(),
        _ => return None,
    };
    Some(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40">{body}</svg>"#
    ))
}

fn asset(path: &str) -> Option<String> {
    let (id, layer) = path.strip_prefix(ASSET_PREFIX)?.split_once('/')?;
    let layer = layer.strip_suffix(".svg")?;
    if id == TASK_ID {
        return task_svg(layer);
    }
    shape_svg(SHAPES.iter().find(|shape| shape.id == id)?, layer)
}

pub struct MiniAssets;

impl AssetSource for MiniAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if path.starts_with(ASSET_PREFIX) {
            return Ok(asset(path).map(|svg| Cow::Owned(svg.into_bytes())));
        }
        Ok(icon::load_asset(path)?)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(icon::list_assets(path))
    }
}

pub fn profile_color(text: Option<&str>, t: &MiniTokens) -> Hsla {
    text.and_then(Rgb::parse).map_or(t.accent, |rgb| {
        Rgba {
            r: f32::from(rgb.r) / 255.,
            g: f32::from(rgb.g) / 255.,
            b: f32::from(rgb.b) / 255.,
            a: 1.,
        }
        .into()
    })
}

pub fn task_face(tone: usize, size: Pixels, t: &MiniTokens) -> gpui::Div {
    let color = [t.tone1, t.tone2, t.tone3, t.tone4][tone % 4];
    layers(TASK_ID, size, [color, t.face_line, t.bg], Pixels::ZERO)
}

pub fn face(shape: &Shape, color: Hsla, size: Pixels, t: &MiniTokens) -> gpui::Div {
    face_looking(shape, color, size, t, Pixels::ZERO)
}

pub fn live_face(
    id: impl Into<ElementId>,
    shape: &'static Shape,
    color: Hsla,
    size: Pixels,
    t: &MiniTokens,
    active: bool,
) -> AnyElement {
    if !active {
        return face(shape, color, size, t).into_any_element();
    }
    let t = t.clone();
    looping(id, LOOK_PERIOD, Rate::Smooth, move |pose| {
        let eyes = px(look(pose, t.ease, f32::from(size)));
        face_looking(shape, color, size, &t, eyes)
    })
    .into_any_element()
}

fn face_looking(
    shape: &Shape,
    color: Hsla,
    size: Pixels,
    t: &MiniTokens,
    eyes: Pixels,
) -> gpui::Div {
    layers(shape.id, size, [color, t.face_line, t.face_eye], eyes)
}

fn layers(id: &str, size: Pixels, [body, line, eye]: [Hsla; 3], eyes: Pixels) -> gpui::Div {
    let layer = |name: &str, color: Hsla| {
        svg()
            .path(SharedString::from(format!("{ASSET_PREFIX}{id}/{name}.svg")))
            .absolute()
            .top_0()
            .left_0()
            .size(size)
            .text_color(color)
    };
    div()
        .relative()
        .flex_none()
        .size(size)
        .child(layer("body", body))
        .child(layer("line", line))
        .child(layer("eyes", eye).left(eyes))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn reference() -> Value {
        let text = include_str!("../tests/fixtures/shapes.json");
        serde_json::from_str(text).expect("shapes fixture")
    }

    #[test]
    fn the_agent_mascots_draw_from_these_shapes_and_the_face_colours() {
        let ids: Vec<&str> = SHAPES.iter().map(|shape| shape.id).collect();
        assert_eq!(ids, minicode_minibot_logic::rules::agent_reports::SHAPE_IDS);
        assert_eq!(
            minicode_theme::FACE_COLORS.len(),
            minicode_minibot_logic::rules::agent_reports::FACE_COLOR_COUNT
        );
    }

    #[test]
    fn every_outline_and_eye_matches_the_typescript_shapes() {
        let reference = reference();
        let shapes = reference["shapes"].as_array().expect("shapes");
        assert_eq!(shapes.len(), SHAPES.len());
        for (expected, shape) in shapes.iter().zip(SHAPES.iter()) {
            assert_eq!(expected["id"], shape.id);
            assert_eq!(expected["name"], shape.name);
            assert_eq!(expected["d"], shape.d.as_str(), "{}", shape.id);
            let eyes: Vec<(f64, f64)> = eye_rects(shape).iter().map(|eye| (eye.x, eye.y)).collect();
            let expected_eyes: Vec<(f64, f64)> = expected["eyes"]
                .as_array()
                .expect("eyes")
                .iter()
                .map(|eye| (eye["x"].as_f64().expect("x"), eye["y"].as_f64().expect("y")))
                .collect();
            assert_eq!(eyes, expected_eyes, "{}", shape.id);
        }
    }

    #[test]
    fn an_unknown_or_missing_shape_draws_the_squircle() {
        assert_eq!(shape(Some("hexagon")).id, "squircle");
        assert_eq!(shape(None).id, "squircle");
        assert_eq!(shape(Some("star")).id, "star");
    }

    #[test]
    fn the_assets_serve_each_layer_and_refuse_anything_else() {
        let body = asset("mascot/circle/body.svg").expect("body");
        assert!(body.contains(r#"<path d="M94 50A44"#), "{body}");
        let line = asset("mascot/circle/line.svg").expect("line");
        assert!(line.contains(r#"stroke-width="2.2""#), "{line}");
        let eyes = asset("mascot/circle/eyes.svg").expect("eyes");
        assert_eq!(eyes.matches("<rect").count(), 2, "{eyes}");
        assert_eq!(asset("mascot/circle/mouth.svg"), None);
        assert_eq!(asset("mascot/hexagon/body.svg"), None);
    }

    #[test]
    fn a_profile_colour_is_read_and_a_bad_one_falls_back_to_the_accent() {
        let t = minicode_theme::minibot_tokens(minicode_theme::MiniMode::Night);
        let face = Rgba::from(t.face);
        let byte = |channel: f32| (channel * 255.).round() as u8;
        let hex = format!(
            "#{:02X}{:02X}{:02X}",
            byte(face.r),
            byte(face.g),
            byte(face.b)
        );
        let read = Rgba::from(profile_color(Some(&hex), &t));
        assert_eq!(
            (byte(read.r), byte(read.g), byte(read.b)),
            (byte(face.r), byte(face.g), byte(face.b))
        );
        assert_eq!(profile_color(Some("mint"), &t), t.accent);
        assert_eq!(profile_color(None, &t), t.accent);
    }
}
