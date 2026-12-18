pub const SVG_ELEMENTS: [&str; 23] = [
    "svg",
    "g",
    "defs",
    "title",
    "desc",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "text",
    "tspan",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "mask",
    "pattern",
    "marker",
    "symbol",
    "use",
];

pub const SVG_TEXT_PARENTS: [&str; 2] = ["text", "tspan"];

pub const SVG_ATTRIBUTES: [&str; 83] = [
    "id",
    "style",
    "transform",
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "fx",
    "fy",
    "fr",
    "width",
    "height",
    "d",
    "points",
    "viewBox",
    "preserveAspectRatio",
    "dx",
    "dy",
    "rotate",
    "textLength",
    "lengthAdjust",
    "offset",
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "stop-color",
    "stop-opacity",
    "patternUnits",
    "patternContentUnits",
    "patternTransform",
    "markerUnits",
    "markerWidth",
    "markerHeight",
    "refX",
    "refY",
    "orient",
    "maskUnits",
    "maskContentUnits",
    "clipPathUnits",
    "href",
    "xlink:href",
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "opacity",
    "color",
    "visibility",
    "display",
    "clip-path",
    "clip-rule",
    "mask",
    "marker-start",
    "marker-mid",
    "marker-end",
    "vector-effect",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "font-variant",
    "font-stretch",
    "letter-spacing",
    "word-spacing",
    "text-anchor",
    "text-decoration",
    "dominant-baseline",
    "alignment-baseline",
    "baseline-shift",
];

fn folded(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, ':' | '-'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub fn svg_attribute_drawable(name: &str) -> bool {
    let name = folded(name);
    SVG_ATTRIBUTES.iter().any(|known| folded(known) == name)
}

pub fn same_attribute(first: &str, second: &str) -> bool {
    folded(first) == folded(second)
}

pub fn svg_text_drawn_in(parent: &str) -> bool {
    SVG_TEXT_PARENTS.contains(&parent)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeRefusal {
    Event,
    Code,
    ExternalHref,
    ExternalUrl,
}

pub fn svg_element_drawn(name: &str) -> bool {
    SVG_ELEMENTS.contains(&name)
}

pub fn is_reference_attribute(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with("href")
}

pub fn svg_attribute_refusal(name: &str, value: &str) -> Option<AttributeRefusal> {
    if name.to_ascii_lowercase().starts_with("on") {
        return Some(AttributeRefusal::Event);
    }
    let lower = value.to_ascii_lowercase();
    if lower.contains("javascript:") || lower.contains("@import") || lower.contains("expression(") {
        return Some(AttributeRefusal::Code);
    }
    if is_reference_attribute(name) && !value.starts_with('#') {
        return Some(AttributeRefusal::ExternalHref);
    }
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("url(") {
        let inner = rest[at + 4..].trim_start().trim_start_matches(['"', '\'']);
        if !inner.starts_with('#') {
            return Some(AttributeRefusal::ExternalUrl);
        }
        rest = &rest[at + 4..];
    }
    None
}

pub fn decode_svg_entities(text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let Some(end) = after.find(';') else {
            return Err("a bare & in text; write &amp;".to_owned());
        };
        let entity = &after[..end];
        let decoded = match entity {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .filter(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| {
                    entity
                        .strip_prefix('#')
                        .filter(|dec| !dec.is_empty() && dec.bytes().all(|b| b.is_ascii_digit()))
                        .map(|dec| dec.parse().ok())
                })
                .flatten()
                .and_then(char::from_u32),
        };
        let Some(decoded) = decoded else {
            return Err(format!(
                "unknown entity &{entity}; only &lt; &gt; &amp; &quot; &apos; and &#N; are known"
            ));
        };
        out.push(decoded);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_same_document_references_and_no_code_or_events_are_drawn() {
        assert_eq!(svg_attribute_refusal("fill", "url(#g)"), None);
        assert_eq!(svg_attribute_refusal("xlinkHref", "#a"), None);
        assert_eq!(
            svg_attribute_refusal("x:href", "https://x/a.svg#b"),
            Some(AttributeRefusal::ExternalHref)
        );
        assert_eq!(
            svg_attribute_refusal("onLoad", "x()"),
            Some(AttributeRefusal::Event)
        );
        assert_eq!(
            svg_attribute_refusal("xlink:href", "https://x/p.png"),
            Some(AttributeRefusal::ExternalHref)
        );
        assert_eq!(
            svg_attribute_refusal("fill", "url( 'file:///etc/x' )"),
            Some(AttributeRefusal::ExternalUrl)
        );
        assert_eq!(
            svg_attribute_refusal("fill", "JavaScript:x"),
            Some(AttributeRefusal::Code)
        );
    }

    #[test]
    fn a_drawable_attribute_is_named_in_the_list_in_either_spelling() {
        assert!(svg_attribute_drawable("stroke-width"));
        assert!(svg_attribute_drawable("strokeWidth"));
        assert!(svg_attribute_drawable("xlinkHref"));
        assert!(!svg_attribute_drawable("ref"));
        assert!(!svg_attribute_drawable("key"));
        assert!(!svg_attribute_drawable("onPress"));
        assert!(same_attribute("ID", "id"));
        assert!(same_attribute("xlink-href", "xlink:href"));
        assert!(svg_text_drawn_in("tspan") && !svg_text_drawn_in("g"));
    }

    #[test]
    fn entities_decode_by_name_and_number_and_an_unknown_one_is_named() {
        assert_eq!(
            decode_svg_entities("a &lt; b &#x2192; &#38; &quot;").unwrap(),
            "a < b → & \""
        );
        assert!(
            decode_svg_entities("&nbsp;")
                .unwrap_err()
                .contains("&nbsp;")
        );
        assert!(decode_svg_entities("a & b").unwrap_err().contains("&amp;"));
    }
}
