pub const MAX_HTML_PREVIEW_BYTES: usize = 8 * 1024 * 1024;
pub const PREVIEW_SCHEME: &str = "minicodepreview";
pub const PREVIEW_URL: &str = "minicodepreview://localhost/document";
pub const DOCUMENT_PATH: &str = "/document";

pub const STATIC_HTML_CSP: &str = "sandbox; default-src 'none'; style-src 'unsafe-inline'; \
    img-src data:; font-src data:; media-src 'none'; script-src 'none'; object-src 'none'; \
    frame-src 'none'; child-src 'none'; connect-src 'none'; worker-src 'none'; \
    form-action 'none'; base-uri 'none'";

const STRIPPED_PAIRED_TAGS: [&str; 6] =
    ["script", "iframe", "object", "applet", "frameset", "frame"];

const STRIPPED_VOID_TAGS: [&str; 3] = ["embed", "base", "link"];

const URL_ATTRIBUTES: [&str; 9] = [
    "href",
    "src",
    "srcset",
    "action",
    "formaction",
    "poster",
    "data",
    "xlink:href",
    "background",
];

pub fn served(method: &str, path: &str) -> bool {
    method.eq_ignore_ascii_case("GET") && path == DOCUMENT_PATH
}

pub fn allows_navigation(url: &str) -> bool {
    url == PREVIEW_URL || url.starts_with(&format!("{PREVIEW_URL}#"))
}

pub fn sanitize_static_html(raw: &str, base_css: &str) -> Result<String, String> {
    if raw.len() > MAX_HTML_PREVIEW_BYTES {
        return Err(format!(
            "HTML file is too large to preview: html_preview_bytes={MAX_HTML_PREVIEW_BYTES}, asked for {}",
            raw.len()
        ));
    }
    let mut cleaned = raw.to_owned();
    for tag in STRIPPED_PAIRED_TAGS {
        cleaned = strip_paired_tag(&cleaned, tag);
    }
    cleaned = sanitize_tags_and_styles(&cleaned);
    let style_tag = format!("<style>{base_css}</style>");
    Ok(insert_head_style(&cleaned, &style_tag))
}

pub fn extract_static_text(sanitized: &str) -> String {
    let without_styles = strip_paired_tag(sanitized, "style");
    let without_head = strip_paired_tag(&without_styles, "head");
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag_buf = String::new();
    for ch in without_head.chars() {
        if in_tag {
            if ch == '>' {
                in_tag = false;
                let tag = tag_buf
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(
                    tag.as_str(),
                    "p" | "div"
                        | "br"
                        | "li"
                        | "tr"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "section"
                        | "article"
                        | "header"
                        | "footer"
                        | "pre"
                        | "blockquote"
                        | "hr"
                ) && !out.ends_with('\n')
                {
                    out.push('\n');
                }
                tag_buf.clear();
            } else {
                tag_buf.push(ch);
            }
        } else if ch == '<' {
            in_tag = true;
            tag_buf.clear();
        } else {
            out.push(ch);
        }
    }
    let decoded = decode_basic_entities(&out);
    decoded
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn decode_basic_entities(text: &str) -> String {
    text.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn insert_head_style(body: &str, style_tag: &str) -> String {
    let lower = body.to_ascii_lowercase();
    let at = tag_end(&lower, "<head")
        .or_else(|| tag_end(&lower, "<html"))
        .or_else(|| {
            let start = lower.len() - lower.trim_start().len();
            lower[start..]
                .starts_with("<!doctype")
                .then(|| lower[start..].find('>').map(|end| start + end + 1))
                .flatten()
        })
        .unwrap_or(0);
    let mut out = String::with_capacity(body.len() + style_tag.len());
    out.push_str(&body[..at]);
    out.push_str(style_tag);
    out.push_str(&body[at..]);
    out
}

fn tag_end(lower: &str, name: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(found) = lower[from..].find(name) {
        let start = from + found;
        let next = start + name.len();
        match lower.as_bytes().get(next) {
            Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | b'\x0c') => {
                return lower[next..].find('>').map(|end| next + end + 1);
            }
            _ => from = next,
        }
    }
    None
}

fn strip_paired_tag(input: &str, tag: &str) -> String {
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
        if opening.trim_end_matches('>').trim_end().ends_with('/') {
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

fn sanitize_tags_and_styles(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tag_rest = &rest[start..];
        if tag_rest.starts_with("<!--") {
            if let Some(end) = tag_rest.find("-->") {
                rest = &tag_rest[end + 3..];
                continue;
            }
            return out;
        }
        if tag_rest.starts_with("</") || tag_rest.starts_with("<!") || tag_rest.starts_with("<?") {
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
        let tag = &tag_rest[..end];
        let tag_name = opening_tag_name(tag).to_ascii_lowercase();
        if STRIPPED_VOID_TAGS.contains(&tag_name.as_str()) {
            rest = &tag_rest[end..];
            continue;
        }
        if tag_name == "meta" && is_meta_refresh(tag) {
            rest = &tag_rest[end..];
            continue;
        }
        if tag_name == "style" {
            let cleaned_tag = clean_opening_tag(tag);
            out.push_str(&cleaned_tag);
            let after_open = &tag_rest[end..];
            if let Some(close_pos) = find_tag_start(after_open, "</style")
                && let Some(close_end) = find_tag_end(&after_open[close_pos..])
            {
                out.push_str(&sanitize_css(&after_open[..close_pos]));
                out.push_str(&after_open[close_pos..close_pos + close_end]);
                rest = &after_open[close_pos + close_end..];
            } else {
                out.push_str(&sanitize_css(after_open));
                return out;
            }
            continue;
        }
        out.push_str(&clean_opening_tag(tag));
        rest = &tag_rest[end..];
    }
    out.push_str(rest);
    out
}

fn opening_tag_name(tag: &str) -> &str {
    let inner = tag
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(tag);
    let inner = inner.trim_end().trim_end_matches('/');
    let end = inner
        .find(|ch: char| ch.is_ascii_whitespace() || ch == '/')
        .unwrap_or(inner.len());
    &inner[..end]
}

fn is_meta_refresh(tag: &str) -> bool {
    let lower = tag.to_ascii_lowercase();
    lower.contains("http-equiv")
        && (lower.contains("refresh") || lower.contains("content-security-policy"))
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
        .find(|ch: char| ch.is_ascii_whitespace() || ch == '/')
        .unwrap_or(inner.len());
    let name = &inner[..name_end];
    let mut out = String::with_capacity(tag.len());
    out.push('<');
    out.push_str(name);
    let bytes = inner.as_bytes();
    let mut index = name_end;
    while index < bytes.len() {
        while index < bytes.len() && (bytes[index].is_ascii_whitespace() || bytes[index] == b'/') {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let attr_start = index;
        while index < bytes.len()
            && !bytes[index].is_ascii_whitespace()
            && bytes[index] != b'='
            && bytes[index] != b'/'
        {
            index += 1;
        }
        let attr_name = &inner[attr_start..index];
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let mut attr_value = None;
        let mut quote_char: Option<u8> = None;
        let mut raw_value = "";
        if index < bytes.len() && bytes[index] == b'=' {
            index += 1;
            while index < bytes.len() && bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            if index < bytes.len() && (bytes[index] == b'"' || bytes[index] == b'\'') {
                let quote = bytes[index];
                quote_char = Some(quote);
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
        if lower_name.starts_with("on") || lower_name == "target" {
            continue;
        }
        if URL_ATTRIBUTES.contains(&lower_name.as_str()) {
            let keep = attr_value.is_some_and(|val| is_safe_html_url(&lower_name, val));
            if !keep {
                continue;
            }
        }
        if lower_name == "style"
            && let Some(val) = attr_value
        {
            let sanitized_css = sanitize_css(val);
            out.push(' ');
            out.push_str(attr_name);
            out.push('=');
            let q = quote_char.unwrap_or(b'"') as char;
            out.push(q);
            out.push_str(&sanitized_css);
            out.push(q);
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

fn is_safe_html_url(attr: &str, value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    if attr == "href" && trimmed.starts_with('#') {
        return true;
    }
    if attr == "src" {
        return is_safe_data_image(trimmed);
    }
    false
}

fn is_safe_data_image(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    [
        "data:image/png;base64,",
        "data:image/jpeg;base64,",
        "data:image/jpg;base64,",
        "data:image/gif;base64,",
        "data:image/webp;base64,",
        "data:image/bmp;base64,",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

fn sanitize_css(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while !rest.is_empty() {
        let lower = rest.to_ascii_lowercase();
        let next_import = lower.find("@import");
        let next_url = lower.find("url(");
        if let Some(imp) = next_import
            && next_url.is_none_or(|u| imp < u)
        {
            out.push_str(&rest[..imp]);
            let after = &rest[imp..];
            if let Some(semi) = after.find(';') {
                rest = &after[semi + 1..];
            } else {
                break;
            }
        } else if let Some(url_pos) = next_url {
            out.push_str(&rest[..url_pos]);
            let after = &rest[url_pos + 4..];
            let Some(close) = after.find(')') else {
                break;
            };
            let target = after[..close].trim().trim_matches(['"', '\'']).trim();
            if is_safe_data_image(target) {
                out.push_str(&rest[url_pos..url_pos + 4 + close + 1]);
            } else {
                out.push_str("none");
            }
            rest = &after[close + 1..];
        } else {
            out.push_str(rest);
            break;
        }
    }
    out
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
    fn static_html_policy_disables_scripts_network_frames_and_forms() {
        assert!(STATIC_HTML_CSP.starts_with("sandbox;"));
        assert!(!STATIC_HTML_CSP.contains("allow-scripts"));
        assert!(!STATIC_HTML_CSP.contains("allow-same-origin"));
        assert!(!STATIC_HTML_CSP.contains("allow-popups"));
        assert!(STATIC_HTML_CSP.contains("script-src 'none'"));
        assert!(STATIC_HTML_CSP.contains("connect-src 'none'"));
        assert!(STATIC_HTML_CSP.contains("frame-src 'none'"));
        assert!(STATIC_HTML_CSP.contains("form-action 'none'"));
        assert!(STATIC_HTML_CSP.contains("base-uri 'none'"));
        assert!(served("GET", "/document"));
        assert!(!served("POST", "/document"));
        assert!(!served("GET", "/other"));
        assert!(allows_navigation(PREVIEW_URL));
        assert!(allows_navigation(&format!("{PREVIEW_URL}#section")));
        assert!(!allows_navigation("https://example.invalid/"));
        assert!(!allows_navigation("file:///etc/hosts"));
        assert!(!allows_navigation("javascript:alert(1)"));
    }

    #[test]
    fn sanitizer_strips_scripts_frames_external_and_local_resources_and_handlers() {
        let raw = r##"<!doctype html><html><head>
<base href="https://evil.invalid/">
<link rel="stylesheet" href="https://evil.invalid/a.css">
<meta http-equiv="refresh" content="0;url=https://evil.invalid">
<style>@import url("https://evil.invalid/b.css"); body { background: url(file:///etc/passwd); color: red; }</style>
</head><body onload="alert(1)">
<h1 onclick="evil()">Title</h1>
<script>fetch("https://evil.invalid")</script>
<iframe src="https://evil.invalid"></iframe>
<object data="file:///etc/hosts"></object>
<embed src="local.swf"/>
<img src="https://evil.invalid/pixel.png" alt="net">
<img src="./local.png" alt="local">
<img src="data:image/png;base64,AAAA" alt="inline">
<img src="data:image/svg+xml;base64,AAAA" alt="svgdata">
<a href="https://evil.invalid" target="_blank">ext</a>
<a href="#sec">anchor</a>
<form action="https://evil.invalid"><button formaction="javascript:alert(1)">go</button></form>
</body></html>"##;
        let out = sanitize_static_html(raw, "html{color:white}").expect("sanitized");
        let lower = out.to_ascii_lowercase();
        for forbidden in [
            "<script",
            "<iframe",
            "<object",
            "<embed",
            "<base",
            "<link",
            "refresh",
            "@import",
            "evil.invalid",
            "/etc/passwd",
            "/etc/hosts",
            "./local.png",
            "onload",
            "onclick",
            "javascript:",
            "target=",
            "data:image/svg+xml",
        ] {
            assert!(!lower.contains(forbidden), "leaked {forbidden} in {out}");
        }
        assert!(out.contains("<h1>Title</h1>"), "{out}");
        assert!(out.contains("data:image/png;base64,AAAA"), "{out}");
        assert!(out.contains(r##"href="#sec""##), "{out}");
        assert!(out.contains("color: red"), "{out}");
    }

    #[test]
    fn sanitizer_enforces_byte_budget() {
        let huge = "a".repeat(MAX_HTML_PREVIEW_BYTES + 1);
        let error = sanitize_static_html(&huge, "").expect_err("oversized html fails");
        assert!(error.contains("html_preview_bytes="), "{error}");
    }

    #[test]
    fn sanitizer_blocks_slash_delimited_tags_attributes_and_network_hints() {
        let raw = r##"<!doctype html><html><head>
<link/rel="preconnect"/href="https://beacon.invalid">
<link/rel="dns-prefetch"/href="//beacon2.invalid">
</head><body>
<a/href="https://beacon3.invalid"/onclick="alert(1)">go</a>
<script/src="https://beacon4.invalid/x.js"></script>
<img/src="https://beacon5.invalid/p.png"/alt="ok">
<p/title="kept">hello</p>
</body></html>"##;
        let out = sanitize_static_html(raw, "").expect("sanitized");
        let lower = out.to_ascii_lowercase();
        for forbidden in [
            "<link",
            "preconnect",
            "dns-prefetch",
            "beacon.invalid",
            "beacon2.invalid",
            "beacon3.invalid",
            "beacon4.invalid",
            "beacon5.invalid",
            "<script",
            "onclick",
        ] {
            assert!(!lower.contains(forbidden), "leaked {forbidden} in {out}");
        }
        assert!(out.contains("hello"), "{out}");
    }
}
