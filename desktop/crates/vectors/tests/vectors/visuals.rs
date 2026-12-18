use gpui::{Hsla, Rgba};
use minicode_display::svg_markup::{
    SVG_ATTRIBUTES, SVG_ELEMENTS, SVG_TEXT_PARENTS, decode_svg_entities, svg_attribute_drawable,
    svg_attribute_refusal, svg_element_drawn, svg_text_drawn_in,
};
use minicode_theme::{
    Rgb, VisualGround, VisualHue, series_hues, share_text, short_number, value_text, visual_color,
};
use serde_json::{Value, json};

use super::pure_cases;

fn hex(color: Hsla) -> String {
    let Rgba { r, g, b, .. } = color.into();
    let byte = |channel: f32| (channel * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b))
}

fn solid(rgb: Rgb) -> Hsla {
    Rgba {
        r: f32::from(rgb.r) / 255.,
        g: f32::from(rgb.g) / 255.,
        b: f32::from(rgb.b) / 255.,
        a: 1.,
    }
    .into()
}

pub(super) fn visual_colors(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let accent = input["accent"]
            .as_str()
            .and_then(Rgb::parse)
            .ok_or_else(|| format!("input.accent is not #rrggbb: {}", input["accent"]))?;
        let ground = match input["ground"].as_str() {
            Some("dark") => VisualGround::Dark,
            Some("light") => VisualGround::Light,
            other => return Err(format!("input.ground is not dark or light: {other:?}")),
        };
        let name = input["name"].as_str().ok_or("input.name is not a string")?;
        Ok(VisualHue::named(name).map_or(Value::Null, |hue| {
            json!(hex(visual_color(hue, solid(accent), ground)))
        }))
    })
}

pub(super) fn visual_series(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let picked = input["picked"]
            .as_array()
            .ok_or("input.picked is not a list")?
            .iter()
            .map(|name| match name {
                Value::Null => Ok(None),
                Value::String(name) => VisualHue::named(name)
                    .map(Some)
                    .ok_or_else(|| format!("{name} is not a colour name")),
                other => Err(format!("{other} is neither null nor a name")),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(json!(
            series_hues(&picked)
                .into_iter()
                .map(VisualHue::name)
                .collect::<Vec<_>>()
        ))
    })
}

pub(super) fn visual_numbers(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let number = |field: &str| {
            input[field]
                .as_f64()
                .ok_or_else(|| format!("input.{field} is not a number: {}", input[field]))
        };
        let value = number("value")?;
        Ok(json!(match input["rule"].as_str() {
            Some("short") => short_number(value),
            Some("value") => value_text(value, input["unit"].as_str()),
            Some("share") => share_text(value, number("total")?),
            other =>
                return Err(format!(
                    "input.rule is not short, value or share: {other:?}"
                )),
        }))
    })
}

pub(super) fn visual_svg_markup(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        match input["list"].as_str() {
            Some("elements") => return Ok(json!(SVG_ELEMENTS)),
            Some("attributes") => return Ok(json!(SVG_ATTRIBUTES.as_slice())),
            Some("textParents") => return Ok(json!(SVG_TEXT_PARENTS)),
            Some(other) => return Err(format!("input.list names no list: {other}")),
            None => {}
        }
        if let Some(name) = input["drawable"].as_str() {
            return Ok(json!(svg_attribute_drawable(name)));
        }
        if let Some(parent) = input["textParent"].as_str() {
            return Ok(json!(svg_text_drawn_in(parent)));
        }
        if let Some(element) = input["element"].as_str() {
            return Ok(json!(svg_element_drawn(element)));
        }
        if let Some(text) = input["text"].as_str() {
            return Ok(decode_svg_entities(text).map_or(Value::Null, |decoded| json!(decoded)));
        }
        let name = input["attribute"]
            .as_str()
            .ok_or("input names no list, element, text or attribute")?;
        let value = input["value"]
            .as_str()
            .ok_or("input.value is not a string")?;
        Ok(json!(svg_attribute_refusal(name, value).is_none()))
    })
}
