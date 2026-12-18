use std::collections::HashSet;

use minicode_display::svg_markup::{
    AttributeRefusal, SVG_ELEMENTS, decode_svg_entities, is_reference_attribute, same_attribute,
    svg_attribute_refusal, svg_element_drawn, svg_text_drawn_in,
};
use minicode_protocol::visuals::COLOR_TOKENS;

const TALLEST: f64 = 4.;
const WIDEST: f64 = 16.;
const STARTS_AT_SVG: &str = "a drawing starts at <svg and holds only elements and text: no \
                             <?xml …?> declaration, processing instruction, DOCTYPE or comment";

const ANIMATION_ELEMENTS: [&str; 6] = [
    "animate",
    "animateMotion",
    "animateTransform",
    "animateColor",
    "set",
    "mpath",
];

fn refused_element(name: &str) -> Option<String> {
    let local = name.rsplit(':').next().unwrap_or(name);
    if svg_element_drawn(name) {
        return None;
    }
    let why = if local.eq_ignore_ascii_case("script") {
        "scripts never run in a visual".to_owned()
    } else if local == "foreignObject" {
        "foreignObject embeds other markup; draw it with shapes and text".to_owned()
    } else if ANIMATION_ELEMENTS.contains(&local) {
        "a visual is static; animation is not drawn".to_owned()
    } else if local == "style" {
        "use presentation attributes or a style=\"…\" attribute instead".to_owned()
    } else if matches!(
        local,
        "image" | "feImage" | "a" | "iframe" | "video" | "audio"
    ) {
        "it references outside content; a visual draws only itself".to_owned()
    } else {
        format!(
            "the elements a drawing may use: {}",
            SVG_ELEMENTS.join(", ")
        )
    };
    Some(format!("element <{name}> is not allowed: {why}"))
}

struct Open<'a> {
    name: &'a str,
    id: Option<String>,
    holds_use: bool,
}

const REPEATING: [&str; 4] = ["pattern", "mask", "clipPath", "marker"];
const TEXT_HOLDERS: [&str; 2] = ["title", "desc"];

pub fn check_svg(svg: &str) -> Result<(), String> {
    let mut scanner = Scanner { text: svg, at: 0 };
    scanner.skip_whitespace();
    let mut stack: Vec<Open> = Vec::new();
    let mut roots = 0;
    let mut expanding: HashSet<String> = HashSet::new();
    let mut targets: Vec<String> = Vec::new();
    loop {
        let text = scanner.text_until_tag();
        if !text.trim().is_empty() {
            let Some(parent) = stack.last() else {
                return Err("text outside the <svg> element".to_owned());
            };
            if !svg_text_drawn_in(parent.name) && !TEXT_HOLDERS.contains(&parent.name) {
                return Err(format!(
                    "text directly inside <{}>: put it in <text>, as <text x=\"10\" \
                     y=\"20\">label</text>",
                    parent.name
                ));
            }
            decode_svg_entities(text)?;
        }
        if scanner.done() {
            break;
        }
        if scanner.starts("<!") || scanner.starts("<?") {
            return Err(STARTS_AT_SVG.to_owned());
        }
        if scanner.starts("</") {
            let name = scanner.closing_tag()?;
            match stack.pop() {
                Some(open) if open.name == name => {
                    if let (Some(id), true) = (open.id, open.holds_use) {
                        expanding.insert(id);
                    }
                    continue;
                }
                Some(open) => return Err(format!("</{name}> closes <{}>", open.name)),
                None => return Err(format!("</{name}> closes nothing")),
            }
        }
        let tag = scanner.opening_tag()?;
        if let Some(refused) = refused_element(tag.name) {
            return Err(refused);
        }
        for (index, (name, _)) in tag.attributes.iter().enumerate() {
            if let Some((again, _)) = tag.attributes[..index]
                .iter()
                .find(|(earlier, _)| same_attribute(earlier, name))
            {
                return Err(format!(
                    "attribute {name} on <{}> repeats {again}: give each attribute once",
                    tag.name
                ));
            }
        }
        let mut id = None;
        for (name, value) in &tag.attributes {
            let decoded = check_attribute(tag.name, name, value)?;
            if tag.name == "use" && is_reference_attribute(name) {
                targets.push(decoded.trim_start_matches('#').to_owned());
            }
            if same_attribute(name, "id") {
                id = Some(decoded);
            }
        }
        if stack.is_empty() {
            roots += 1;
            if roots > 1 || tag.name != "svg" {
                return Err("a drawing is exactly one <svg> element".to_owned());
            }
            check_root_size(&tag.attributes)?;
        }
        let is_use = tag.name == "use";
        if is_use {
            if let Some(repeating) = stack.iter().find(|open| REPEATING.contains(&open.name)) {
                return Err(format!(
                    "a <use> inside <{}> is not allowed: patterns, masks, clip paths and markers \
                     repeat their content, so draw shapes there",
                    repeating.name
                ));
            }
            for open in &mut stack {
                open.holds_use = true;
            }
            if let Some(id) = &id {
                expanding.insert(id.clone());
            }
        }
        if !tag.closed {
            stack.push(Open {
                name: tag.name,
                id,
                holds_use: is_use,
            });
        }
    }
    if let Some(open) = stack.last() {
        return Err(format!("<{}> is never closed", open.name));
    }
    if roots == 0 {
        return Err("a drawing is exactly one <svg> element".to_owned());
    }
    if let Some(target) = targets.iter().find(|target| expanding.contains(*target)) {
        return Err(format!(
            "<use> points at #{target}, which holds or is a <use>: a <use> expands one level, so \
             point it at shapes"
        ));
    }
    Ok(())
}

fn check_root_size(attributes: &[(&str, &str)]) -> Result<(), String> {
    let attribute = |wanted: &str| {
        attributes
            .iter()
            .find(|(name, _)| *name == wanted)
            .map(|(_, value)| *value)
    };
    let Some(view_box) = attribute("viewBox") else {
        return Err("the <svg> element needs a viewBox, as viewBox=\"0 0 640 240\"".to_owned());
    };
    let (width, height) = view_box_size(view_box)?;
    check_shape(&format!("viewBox=\"{view_box}\""), width, height)?;
    let length = |name: &str| -> Result<Option<f64>, String> {
        let Some(value) = attribute(name) else {
            return Ok(None);
        };
        value
            .trim()
            .trim_end_matches("px")
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite() && *number > 0.)
            .map(Some)
            .ok_or_else(|| {
                format!(
                    "{name}=\"{value}\" on <svg> is a number above 0, as {name}=\"640\", or left \
                     out: the viewBox sizes the drawing"
                )
            })
    };
    if let (Some(width), Some(height)) = (length("width")?, length("height")?) {
        check_shape(
            &format!("width=\"{width}\" height=\"{height}\""),
            width,
            height,
        )?;
    }
    Ok(())
}

fn view_box_size(value: &str) -> Result<(f64, f64), String> {
    let parts: Vec<&str> = value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    let numbers: Vec<f64> = parts
        .iter()
        .filter_map(|part| part.parse::<f64>().ok().filter(|number| number.is_finite()))
        .collect();
    let (&[_, _, width, height], 4) = (numbers.as_slice(), parts.len()) else {
        return Err(format!(
            "viewBox=\"{value}\" is not four numbers: write min-x min-y width height, as \
             viewBox=\"0 0 640 240\""
        ));
    };
    if width <= 0. || height <= 0. {
        return Err(format!(
            "viewBox=\"{value}\" needs a width and height above 0"
        ));
    }
    Ok((width, height))
}

fn check_shape(what: &str, width: f64, height: f64) -> Result<(), String> {
    if height / width > TALLEST {
        return Err(format!(
            "{what} is too tall for the feed: svg_height_per_width={TALLEST}, asked for {}",
            ratio(height / width)
        ));
    }
    if width / height > WIDEST {
        return Err(format!(
            "{what} is too wide for the feed: svg_width_per_height={WIDEST}, asked for {}",
            ratio(width / height)
        ));
    }
    Ok(())
}

fn ratio(value: f64) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn check_attribute(element: &str, name: &str, raw: &str) -> Result<String, String> {
    let value = decode_svg_entities(raw)?;
    let refusal = match svg_attribute_refusal(name, &value) {
        Some(AttributeRefusal::Event) => Some(format!(
            "event attribute {name} on <{element}> is not allowed: nothing in a visual runs"
        )),
        Some(AttributeRefusal::Code) => Some(format!(
            "{name} on <{element}> holds code; a visual draws only itself"
        )),
        Some(AttributeRefusal::ExternalHref) => Some(format!(
            "external reference {name}=\"{value}\" on <{element}>: only #id references to this \
             drawing are allowed"
        )),
        Some(AttributeRefusal::ExternalUrl) => Some(format!(
            "external reference in {name} on <{element}>: only url(#id) to this drawing is \
             allowed"
        )),
        None => None,
    };
    if let Some(refusal) = refusal {
        return Err(refusal);
    }
    let mut rest = value.as_str();
    while let Some(at) = rest.find("var(") {
        let after = &rest[at + 4..];
        let exact = after
            .strip_prefix("--")
            .and_then(|token| token.split_once(')'))
            .filter(|(token, _)| COLOR_TOKENS.contains(token));
        if exact.is_none() {
            return Err(format!(
                "colour in {name} on <{element}> must be a literal colour or exactly \
                 var(--token), with no fallback or spaces, as var(--accent); a token is one of {}",
                COLOR_TOKENS.join(", ")
            ));
        }
        rest = after;
    }
    Ok(value)
}

struct Tag<'a> {
    name: &'a str,
    attributes: Vec<(&'a str, &'a str)>,
    closed: bool,
}

struct Scanner<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Scanner<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn done(&self) -> bool {
        self.at >= self.text.len()
    }

    fn starts(&self, prefix: &str) -> bool {
        self.rest().starts_with(prefix)
    }

    fn skip_whitespace(&mut self) {
        let rest = self.rest();
        self.at += rest.len() - rest.trim_start().len();
    }

    fn text_until_tag(&mut self) -> &'a str {
        let rest = self.rest();
        let end = rest.find('<').unwrap_or(rest.len());
        self.at += end;
        &rest[..end]
    }

    fn name(&mut self) -> Result<&'a str, String> {
        let rest = self.rest();
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_' | '.')))
            .unwrap_or(rest.len());
        if end == 0 {
            return Err("a tag without a name".to_owned());
        }
        self.at += end;
        Ok(&rest[..end])
    }

    fn closing_tag(&mut self) -> Result<&'a str, String> {
        self.at += 2;
        let name = self.name()?;
        self.skip_whitespace();
        if !self.starts(">") {
            return Err(format!("</{name} is never closed"));
        }
        self.at += 1;
        Ok(name)
    }

    fn opening_tag(&mut self) -> Result<Tag<'a>, String> {
        self.at += 1;
        let name = self.name()?;
        let mut attributes = Vec::new();
        loop {
            self.skip_whitespace();
            if self.starts("/>") {
                self.at += 2;
                return Ok(Tag {
                    name,
                    attributes,
                    closed: true,
                });
            }
            if self.starts(">") {
                self.at += 1;
                return Ok(Tag {
                    name,
                    attributes,
                    closed: false,
                });
            }
            if self.done() {
                return Err(format!("<{name} is never closed"));
            }
            let attribute = self.name()?;
            self.skip_whitespace();
            if !self.starts("=") {
                return Err(format!("attribute {attribute} on <{name}> has no value"));
            }
            self.at += 1;
            self.skip_whitespace();
            let quote = self
                .rest()
                .chars()
                .next()
                .filter(|c| *c == '"' || *c == '\'');
            let Some(quote) = quote else {
                return Err(format!(
                    "attribute {attribute} on <{name}> needs a quoted value"
                ));
            };
            self.at += 1;
            let rest = self.rest();
            let end = rest
                .find(quote)
                .ok_or_else(|| format!("attribute {attribute} on <{name}> is never closed"))?;
            let value = &rest[..end];
            if value.contains('<') {
                return Err(format!(
                    "attribute {attribute} on <{name}> holds a <; write &lt;"
                ));
            }
            self.at += end + 1;
            attributes.push((attribute, value));
        }
    }
}
