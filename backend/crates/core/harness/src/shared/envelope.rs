pub const TAG: &str = "minicode";

pub fn envelope_attribute(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

pub fn envelope_body(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    for (at, c) in body.char_indices() {
        let rest = &body[at + c.len_utf8()..];
        match c {
            '<' if names_tag(rest) => out.push_str("&lt;"),
            '&' if escapes_tag(rest) => out.push_str("&amp;"),
            c => out.push(c),
        }
    }
    out
}

fn names_tag(rest: &str) -> bool {
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    starts_with_ignore_case(rest, TAG)
}

fn escapes_tag(mut rest: &str) -> bool {
    while starts_with_ignore_case(rest, "amp;") {
        rest = &rest["amp;".len()..];
    }
    starts_with_ignore_case(rest, "lt;") && names_tag(&rest["lt;".len()..])
}

fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len()
        && text.is_char_boundary(prefix.len())
        && text[..prefix.len()].eq_ignore_ascii_case(prefix)
}
