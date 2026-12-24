pub const MAX_SVG_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_SVG_RASTER_EDGE: f32 = 2048.;

const STRIPPED_ELEMENTS: [&str; 2] = ["script", "foreignobject"];

pub fn sanitize_svg(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() > MAX_SVG_BYTES {
        return Err(format!(
            "SVG is too large to preview: svg_preview_bytes={MAX_SVG_BYTES}, asked for {}",
            bytes.len()
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "SVG is not valid UTF-8".to_owned())?;
    let lower = text.to_ascii_lowercase();
    if lower.contains("<!entity") {
        return Err("SVG XML entity declarations are not allowed in preview".to_owned());
    }
    let without_doctype = strip_doctype(text);
    let without_elements = strip_blocked_elements(&without_doctype);
    let cleaned = sanitize_attributes(&without_elements);
    Ok(cleaned.into_bytes())
}

fn strip_doctype(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = find_ascii_ci(rest, "<!doctype") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 9..];
        if let Some(end) = find_doctype_end(after) {
            rest = &after[end..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn find_doctype_end(input: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    for (index, byte) in input.bytes().enumerate() {
        if let Some(active) = quote {
            if byte == active {
                quote = None;
            }
            continue;
        }
        match byte {
            b'"' | b'\'' => quote = Some(byte),
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            b'>' if depth == 0 => return Some(index + 1),
            _ => {}
        }
    }
    None
}

fn strip_blocked_elements(input: &str) -> String {
    let mut current = input.to_owned();
    for tag in STRIPPED_ELEMENTS {
        current = strip_element(&current, tag);
    }
    current
}

fn strip_element(input: &str, tag: &str) -> String {
    let open_prefix = format!("<{tag}");
    let close_prefix = format!("</{tag}");
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = find_tag_start(rest, &open_prefix) {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let Some(open_end) = find_tag_end(after) else {
            return out;
        };
        let opening = &after[..open_end];
        let self_closing = opening.trim_end_matches('>').trim_end().ends_with('/');
        if self_closing {
            rest = &after[open_end..];
            continue;
        }
        let body = &after[open_end..];
        if let Some(close_pos) = find_tag_start(body, &close_prefix)
            && let Some(close_end) = find_tag_end(&body[close_pos..])
        {
            rest = &body[close_pos + close_end..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn sanitize_attributes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tag_rest = &rest[start..];
        if tag_rest.starts_with("<!--") {
            if let Some(end) = tag_rest.find("-->") {
                out.push_str(&tag_rest[..end + 3]);
                rest = &tag_rest[end + 3..];
                continue;
            }
            out.push_str(tag_rest);
            return out;
        }
        if tag_rest.starts_with("<![CDATA[") {
            if let Some(end) = tag_rest.find("]]>") {
                out.push_str(&tag_rest[..end + 3]);
                rest = &tag_rest[end + 3..];
                continue;
            }
            out.push_str(tag_rest);
            return out;
        }
        if tag_rest.starts_with("</") || tag_rest.starts_with("<?") || tag_rest.starts_with("<!") {
            let Some(end) = find_tag_end(tag_rest) else {
                out.push_str(tag_rest);
                return out;
            };
            out.push_str(&tag_rest[..end]);
            rest = &tag_rest[end..];
            continue;
        }
        let Some(end) = find_tag_end(tag_rest) else {
            out.push_str(tag_rest);
            return out;
        };
        out.push_str(&clean_opening_tag(&tag_rest[..end]));
        rest = &tag_rest[end..];
    }
    out.push_str(rest);
    out
}

fn clean_opening_tag(tag: &str) -> String {
    let inner = tag
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(tag);
    let self_closing = inner.trim_end().ends_with('/');
    let inner = if self_closing {
        inner.trim_end().strip_suffix('/').unwrap_or(inner)
    } else {
        inner
    };
    let name_end = inner
        .find(|ch: char| ch.is_ascii_whitespace())
        .unwrap_or(inner.len());
    let name = &inner[..name_end];
    let mut out = String::with_capacity(tag.len());
    out.push('<');
    out.push_str(name);
    let bytes = inner.as_bytes();
    let mut index = name_end;
    while index < bytes.len() {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let attr_start = index;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() && bytes[index] != b'=' {
            index += 1;
        }
        let attr_name = &inner[attr_start..index];
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let mut attr_value = None;
        let mut raw_value = "";
        if index < bytes.len() && bytes[index] == b'=' {
            index += 1;
            while index < bytes.len() && bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            if index < bytes.len() && (bytes[index] == b'"' || bytes[index] == b'\'') {
                let quote = bytes[index];
                let val_start = index;
                index += 1;
                let content_start = index;
                while index < bytes.len() && bytes[index] != quote {
                    index += 1;
                }
                let content_end = index;
                if index < bytes.len() {
                    index += 1;
                }
                attr_value = Some(&inner[content_start..content_end]);
                raw_value = &inner[val_start..index];
            } else {
                let val_start = index;
                while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
                    index += 1;
                }
                attr_value = Some(&inner[val_start..index]);
                raw_value = &inner[val_start..index];
            }
        }
        let lower_name = attr_name.to_ascii_lowercase();
        if lower_name.starts_with("on") {
            continue;
        }
        if matches!(lower_name.as_str(), "href" | "xlink:href" | "src")
            && let Some(value) = attr_value
            && !is_safe_svg_ref(value)
        {
            continue;
        }
        out.push(' ');
        out.push_str(attr_name);
        if !raw_value.is_empty() {
            out.push('=');
            out.push_str(raw_value);
        }
    }
    if self_closing {
        out.push('/');
    }
    out.push('>');
    out
}

fn is_safe_svg_ref(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.is_empty() || trimmed.starts_with('#')
}

fn find_ascii_ci(haystack: &str, needle_lower: &str) -> Option<usize> {
    haystack.to_ascii_lowercase().find(needle_lower)
}

fn find_tag_start(haystack: &str, prefix_lower: &str) -> Option<usize> {
    let lower = haystack.to_ascii_lowercase();
    let mut offset = 0;
    while let Some(found) = lower[offset..].find(prefix_lower) {
        let start = offset + found;
        let next = start + prefix_lower.len();
        if matches!(
            lower.as_bytes().get(next),
            None | Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
        ) {
            return Some(start);
        }
        offset = next;
    }
    None
}

fn find_tag_end(input: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (index, byte) in input.bytes().enumerate() {
        if let Some(active) = quote {
            if byte == active {
                quote = None;
            }
            continue;
        }
        match byte {
            b'"' | b'\'' => quote = Some(byte),
            b'>' => return Some(index + 1),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_sanitizer_strips_scripts_foreign_objects_handlers_and_external_hrefs() {
        let raw = br##"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://evil.invalid/dtd">
<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)" width="24" height="24">
  <defs><linearGradient id="g"><stop offset="0%" stop-color="red"/></linearGradient></defs>
  <script>alert("xss")</script>
  <foreignObject width="10" height="10"><body>hi</body></foreignObject>
  <rect width="24" height="24" fill="url(#g)" onclick="evil()"/>
  <use href="#g"/>
  <image href="https://evil.invalid/pixel.png" width="10" height="10"/>
  <a xlink:href="javascript:alert(1)"><circle cx="12" cy="12" r="4"/></a>
</svg>"##;
        let cleaned = String::from_utf8(sanitize_svg(raw).expect("sanitized")).expect("utf8");
        assert!(
            !cleaned.to_ascii_lowercase().contains("<script"),
            "{cleaned}"
        );
        assert!(
            !cleaned.to_ascii_lowercase().contains("foreignobject"),
            "{cleaned}"
        );
        assert!(!cleaned.contains("onload"), "{cleaned}");
        assert!(!cleaned.contains("onclick"), "{cleaned}");
        assert!(!cleaned.contains("evil.invalid"), "{cleaned}");
        assert!(!cleaned.contains("javascript:"), "{cleaned}");
        assert!(cleaned.contains(r##"href="#g""##), "{cleaned}");
        assert!(cleaned.contains(r##"fill="url(#g)""##), "{cleaned}");
    }

    #[test]
    fn svg_sanitizer_rejects_entity_declarations_and_oversized_inputs() {
        let entity = br#"<!DOCTYPE svg [<!ENTITY xxe "boom">]><svg>&xxe;</svg>"#;
        assert!(sanitize_svg(entity).is_err());
        let oversized = vec![b' '; MAX_SVG_BYTES + 1];
        let error = sanitize_svg(&oversized).expect_err("oversized svg fails");
        assert!(error.contains("svg_preview_bytes="), "{error}");
    }
}
