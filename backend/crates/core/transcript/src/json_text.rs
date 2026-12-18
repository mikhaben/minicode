pub(crate) fn balanced_object(text: &str) -> Option<&str> {
    let (mut depth, mut in_string, mut escaping) = (0usize, false, false);
    for (index, byte) in text.bytes().enumerate() {
        if in_string {
            match byte {
                _ if escaping => escaping = false,
                b'\\' => escaping = true,
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(&text[..=index]);
                }
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn limit_section(value: &str, max: usize) -> String {
    match value.char_indices().nth(max) {
        None => value.to_owned(),
        Some((cut, _)) => format!("{}\n\n[truncated]", &value[..cut]),
    }
}
